use std::future::Future;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use slug_workspace_v2::NormalizedAbsolutePath;
#[cfg(target_os = "linux")]
use slug_workspace_v2::PathObservationDemand;

#[cfg(target_os = "linux")]
use crate::runtime::path_observation::rooted::RootedReadBatchScratch;
#[cfg(target_os = "linux")]
use crate::runtime::repository_io::physical_roots::PhysicalObservationOutput;
#[cfg(target_os = "linux")]
use crate::runtime::repository_physical_root::{
    RootedObservationReadLoan, RootedObservationReadPhase,
};

#[cfg(all(test, target_os = "linux"))]
#[path = "copy_counts.rs"]
mod copy_counts;

#[cfg(all(test, target_os = "linux"))]
use super::buffer_provenance::SourceBufferKind;
#[cfg(all(test, target_os = "linux"))]
use super::buffer_provenance::SourceBufferOrigin;
use super::buffer_provenance::SourceBufferSite;
#[cfg(all(test, target_os = "linux"))]
use super::buffer_provenance::SourceBufferSnapshot;
#[cfg(all(test, target_os = "linux"))]
use super::buffer_provenance::SourceBufferState;
use super::buffer_provenance::SourceBufferUnit;
use super::timeout_provenance::SourceTimeoutDeadline;
use super::timeout_provenance::SourceTimeoutOrigin;
use super::timeout_provenance::SourceTimeoutPhase;
use super::timeout_provenance::SourceTimeoutReturn;
use super::timeout_provenance::SourceTimeoutSite;
#[cfg(all(test, target_os = "linux"))]
use super::timeout_provenance::SourceTimeoutSnapshot;
#[cfg(all(test, target_os = "linux"))]
use super::timeout_provenance::SourceTimeoutState;

#[path = "decoder_reservation.rs"]
mod decoder_reservation;
pub(in crate::runtime) use decoder_reservation::SourceDecoderReservation;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use decoder_reservation::SourceXzDecoder;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use decoder_reservation::XZ_DECODER_MEMORY_LIMIT;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "command_scope.rs"]
mod command_scope;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use command_scope::SourceWorkBudget;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::runtime) enum SourceCounter {
    RegistryAttempts,
    RegistryBytes,
    SourceAttempts,
    TransferBytes,
    DecodedBytes,
    WrittenBytes,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl SourceCounter {
    const ALL: [Self; Self::WrittenBytes as usize + 1] = [
        Self::RegistryAttempts,
        Self::RegistryBytes,
        Self::SourceAttempts,
        Self::TransferBytes,
        Self::DecodedBytes,
        Self::WrittenBytes,
    ];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::runtime) struct SourceServiceLimits {
    /// Fixed operational policy for this scoped diagnostic owner.
    pub(in crate::runtime) allow_network: bool,
    pub(in crate::runtime) registry_object_bytes: u64,
    pub(in crate::runtime) registry_attempts: u64,
    pub(in crate::runtime) registry_admitted_bytes: u64,
    pub(in crate::runtime) source_attempts: u64,
    pub(in crate::runtime) transferred_bytes: u64,
    pub(in crate::runtime) decoded_bytes: u64,
    pub(in crate::runtime) written_bytes: u64,
    pub(in crate::runtime) live_buffer_bytes: usize,
    /// Codec allocation bank, independent of retained/streaming I/O buffers.
    pub(in crate::runtime) live_decoder_bytes: usize,
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) blocking_threads: Option<usize>,
}
impl Default for SourceServiceLimits {
    fn default() -> Self {
        Self {
            allow_network: true,
            registry_object_bytes: 1 << 20,
            registry_attempts: 128,
            registry_admitted_bytes: 128 << 20,
            source_attempts: 64,
            transferred_bytes: 2 << 30,
            decoded_bytes: 2 << 30,
            written_bytes: 2 << 30,
            live_buffer_bytes: 16 << 20,
            live_decoder_bytes: Self::MAX_LIVE_DECODER_BYTES,
            #[cfg(all(test, target_os = "linux"))]
            blocking_threads: None,
        }
    }
}
impl SourceServiceLimits {
    pub(in crate::runtime) const MAX_LIVE_DECODER_BYTES: usize = 136 << 20;

    pub(super) const MAX_REGISTRY_ATTEMPTS: u64 = 256;

    #[cfg(all(test, target_os = "linux"))]
    pub(super) const MAX_SOURCE_ATTEMPTS: u64 = 512;
    #[cfg(not(all(test, target_os = "linux")))]
    pub(super) const MAX_SOURCE_ATTEMPTS: u64 = 64;

    // The explicit actual-root diagnostic admits one existing 32 MiB payload
    // plus charged recorder/scratch. Production keeps the original 16 MiB cap.
    #[cfg(all(test, target_os = "linux"))]
    pub(super) const MAX_LIVE_BUFFER_BYTES: usize = 40 << 20;
    #[cfg(not(all(test, target_os = "linux")))]
    pub(super) const MAX_LIVE_BUFFER_BYTES: usize = 16 << 20;

    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn actual_root() -> Self {
        Self {
            registry_attempts: Self::MAX_REGISTRY_ATTEMPTS,
            live_buffer_bytes: Self::MAX_LIVE_BUFFER_BYTES,
            blocking_threads: Some(2),
            ..Self::default()
        }
    }

    fn valid(self) -> bool {
        #[cfg(all(test, target_os = "linux"))]
        if self.blocking_threads.is_some_and(|n| !(1..=2).contains(&n)) {
            return false;
        }
        let max = Self::default();
        [
            (self.registry_object_bytes, max.registry_object_bytes),
            (self.registry_attempts, Self::MAX_REGISTRY_ATTEMPTS),
            (self.registry_admitted_bytes, max.registry_admitted_bytes),
            (self.source_attempts, Self::MAX_SOURCE_ATTEMPTS),
            (self.transferred_bytes, max.transferred_bytes),
            (self.decoded_bytes, max.decoded_bytes),
            (self.written_bytes, max.written_bytes),
        ]
        .into_iter()
        .all(|(v, m)| v > 0 && v <= m)
            && self.live_buffer_bytes > 0
            && self.live_buffer_bytes <= Self::MAX_LIVE_BUFFER_BYTES
            && self.live_decoder_bytes > 0
            && self.live_decoder_bytes <= Self::MAX_LIVE_DECODER_BYTES
    }
    fn maximum(self, counter: SourceCounter) -> u64 {
        match counter {
            SourceCounter::RegistryAttempts => self.registry_attempts,
            SourceCounter::RegistryBytes => self.registry_admitted_bytes,
            SourceCounter::SourceAttempts => self.source_attempts,
            SourceCounter::TransferBytes => self.transferred_bytes,
            SourceCounter::DecodedBytes => self.decoded_bytes,
            SourceCounter::WrittenBytes => self.written_bytes,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::runtime) enum SourceServiceError {
    InvalidLimits,
    ForeignScope,
    AcquisitionClosed,
    NetworkDisabled,
    Cancelled,
    WorkDeadline,
    CleanupDeadline,
    BootstrapActionPlanLimit {
        actions: usize,
        maximum: usize,
    },
    Limit(SourceCounter),
    Overflow(SourceCounter),
    BufferLimit,
    DecoderLimit,
    Allocation,
    RetainedBytes {
        used: u64,
        requested: u64,
        limit: u64,
    },
    UnsupportedSourceOwner,
}
impl std::fmt::Display for SourceServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "source service refused: {self:?}")
    }
}
impl std::error::Error for SourceServiceError {}

#[derive(Clone, Copy, Debug, Default)]
pub(in crate::runtime) struct SourceServiceCounters {
    pub(in crate::runtime) registry_attempts: u64,
    pub(in crate::runtime) registry_admitted_bytes: u64,
    pub(in crate::runtime) source_attempts: u64,
    pub(in crate::runtime) transferred_bytes: u64,
    pub(in crate::runtime) decoded_bytes: u64,
    pub(in crate::runtime) written_bytes: u64,
    pub(in crate::runtime) live_buffer_bytes: usize,
    pub(in crate::runtime) peak_buffer_bytes: usize,
    pub(in crate::runtime) live_decoder_bytes: usize,
    pub(in crate::runtime) peak_decoder_bytes: usize,
}
impl SourceServiceCounters {
    fn slot(&mut self, counter: SourceCounter) -> &mut u64 {
        match counter {
            SourceCounter::RegistryAttempts => &mut self.registry_attempts,
            SourceCounter::RegistryBytes => &mut self.registry_admitted_bytes,
            SourceCounter::SourceAttempts => &mut self.source_attempts,
            SourceCounter::TransferBytes => &mut self.transferred_bytes,
            SourceCounter::DecodedBytes => &mut self.decoded_bytes,
            SourceCounter::WrittenBytes => &mut self.written_bytes,
        }
    }
}
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::runtime) enum RetainedSourceReservationSite {
    Buffer(SourceBufferSite),
    GzipDecoder,
}

#[derive(Default)]
struct ScopeState {
    #[cfg(all(test, target_os = "linux"))]
    copy_counts: copy_counts::CopyCounts,
    counters: SourceServiceCounters,
    first: Option<SourceServiceError>,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    retained_reservation_site: Option<(
        RetainedSourceReservationSite,
        &'static std::panic::Location<'static>,
    )>,
    closed: bool,
    #[cfg(all(test, target_os = "linux"))]
    timeout: SourceTimeoutState,
    #[cfg(all(test, target_os = "linux"))]
    buffer: SourceBufferState,
    #[cfg(all(test, target_os = "linux"))]
    census: Option<super::source_charge_census::CensusState>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic", target_os = "linux"))]
    source_preview: Option<(
        Arc<slug_bzlmod_v2::RepositorySourceSnapshotRequest>,
        &'static [&'static str],
    )>,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[derive(Clone, Copy)]
pub(in crate::runtime) enum InstalledCommandClock {
    Cquery,
    BootstrapBuild,
    BootstrapGraph,
    BootstrapConfiguredGraph,
    #[cfg(feature = "installed-cquery-diagnostic")]
    ProtectedBuildQualification,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl InstalledCommandClock {
    pub(in crate::runtime) fn uses_terminal_clock(self) -> bool {
        match self {
            Self::Cquery | Self::BootstrapGraph | Self::BootstrapConfiguredGraph => false,
            Self::BootstrapBuild => true,
            #[cfg(feature = "installed-cquery-diagnostic")]
            Self::ProtectedBuildQualification => true,
        }
    }
}

#[derive(Clone, Copy)]
enum SourceCommandClock {
    Default,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    Installed(InstalledCommandClock),
}

impl SourceCommandClock {
    const CLEANUP: Duration = Duration::from_secs(3);
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    const BOOTSTRAP_CONFIGURATION_SECONDS: u64 = 1_200;

    fn work(self) -> Duration {
        match self {
            Self::Default => Duration::from_secs(27),
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::Installed(InstalledCommandClock::Cquery) => {
                #[cfg(feature = "installed-cquery-diagnostic")]
                let seconds = 1_200;
                #[cfg(not(feature = "installed-cquery-diagnostic"))]
                let seconds = 54;
                Duration::from_secs(seconds)
            }
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::Installed(
                InstalledCommandClock::BootstrapBuild
                | InstalledCommandClock::BootstrapConfiguredGraph,
            ) => {
                // Both observe the CLI and panic-abort helper configurations.
                Duration::from_secs(2 * Self::BOOTSTRAP_CONFIGURATION_SECONDS)
            }
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::Installed(InstalledCommandClock::BootstrapGraph) => {
                Duration::from_secs(Self::BOOTSTRAP_CONFIGURATION_SECONDS)
            }
            #[cfg(all(
                feature = "installed-cquery-diagnostic",
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::Installed(InstalledCommandClock::ProtectedBuildQualification) => {
                Duration::from_secs(1_200)
            }
        }
    }
}

#[cfg(any(
    test,
    all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )
))]
fn terminal_work_for_actions(actions: NonZeroUsize, maximum_actions: usize) -> Duration {
    // Reserve time for chain preflight and publication alongside the work
    // allowance for each declared action. The whole chain shares one deadline.
    let planned = actions.get().min(maximum_actions);
    Duration::from_secs(planned.saturating_add(300).max(1_200) as u64)
}

#[cfg(test)]
#[test]
fn terminal_work_scales_with_plan_size_under_a_fixed_ceiling() {
    for (actions, protected, bootstrap) in [
        (1, 1_200, 1_200),
        (900, 1_200, 1_200),
        (901, 1_201, 1_201),
        (1_379, 1_679, 1_679),
        (1_500, 1_800, 1_800),
        (1_697, 1_800, 1_997),
        (crate::runtime::MAX_BOOTSTRAP_ACTIONS, 1_800, 4_396),
    ] {
        let actions = NonZeroUsize::new(actions).unwrap();
        assert_eq!(
            terminal_work_for_actions(actions, 1_500),
            Duration::from_secs(protected),
        );
        assert_eq!(
            terminal_work_for_actions(actions, crate::runtime::MAX_BOOTSTRAP_ACTIONS),
            Duration::from_secs(bootstrap),
        );
    }
}

/// The single admitted Build terminal keeps using its certified sources.
/// Capturing lexical authority is explicit when work moves to another thread.
#[derive(Clone)]
pub(in crate::runtime) struct TerminalSourcePermit {
    scope: Arc<SourceServiceScope>,
    work_deadline: Instant,
    cleanup_deadline: Instant,
}

tokio::task_local! {
    static TERMINAL_SOURCE_PERMIT: TerminalSourcePermit;
}

impl TerminalSourcePermit {
    pub(in crate::runtime) fn belongs_to(&self, scope: &SourceServiceScope) -> bool {
        std::ptr::eq(Arc::as_ptr(&self.scope), scope)
    }

    pub(in crate::runtime) async fn run<F: Future>(&self, future: F) -> F::Output {
        TERMINAL_SOURCE_PERMIT.scope(self.clone(), future).await
    }

    pub(in crate::runtime) fn run_sync<R>(&self, f: impl FnOnce() -> R) -> R {
        TERMINAL_SOURCE_PERMIT.sync_scope(self.clone(), f)
    }

    pub(in crate::runtime) fn work_deadline(&self) -> Instant {
        self.work_deadline
    }

    pub(in crate::runtime) fn cleanup_deadline(&self) -> Instant {
        self.cleanup_deadline
    }
}

pub(in crate::runtime) struct SourceServiceScope {
    workspace: NormalizedAbsolutePath,
    work_deadline: Instant,
    cleanup_deadline: Instant,
    limits: SourceServiceLimits,
    cancelled: tokio::sync::watch::Sender<bool>,
    state: Mutex<ScopeState>,
    terminal_admitted: AtomicBool,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    dns: super::dns::ScopedDnsJobs,
    #[cfg(all(test, target_os = "linux"))]
    registry_association: std::sync::OnceLock<std::sync::Weak<super::RegistryRequestAssociation>>,
    #[cfg(all(test, target_os = "linux"))]
    known_shas_root: Option<NormalizedAbsolutePath>,
    #[cfg(all(test, target_os = "linux"))]
    offline_archives: [Option<Arc<super::OfflineArchiveBacking>>; 5],
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    command: Option<command_scope::CommandScope>,
}

#[cfg(all(test, target_os = "linux"))]
pub(in crate::runtime) struct SourceChargeCensusReport(Arc<SourceServiceScope>);

#[cfg(all(test, target_os = "linux"))]
impl Drop for SourceChargeCensusReport {
    fn drop(&mut self) {
        self.0.report_source_charge_summary_for_test();
    }
}

impl std::fmt::Debug for SourceServiceScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceServiceScope")
            .field("workspace", &"<redacted>")
            .field("work_deadline", &self.work_deadline)
            .field("cleanup_deadline", &self.cleanup_deadline)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}
impl SourceServiceScope {
    /// Private helper bookkeeping only. The parent retains the original command
    /// scope and prepays helper storage; this scope grants no source acquisition
    /// or semantic admission and cannot reset the parent's invocation counters.
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(in crate::runtime) fn for_repository_helper(
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
    ) -> Result<Arc<Self>, SourceServiceError> {
        Self::new(
            workspace,
            work_deadline,
            cleanup_deadline,
            SourceServiceLimits::default(),
        )
    }

    pub(super) fn new(
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
    ) -> Result<Arc<Self>, SourceServiceError> {
        Self::new_with_clock(
            workspace,
            work_deadline,
            cleanup_deadline,
            limits,
            SourceCommandClock::Default,
        )
    }

    fn new_with_clock(
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
        clock: SourceCommandClock,
    ) -> Result<Arc<Self>, SourceServiceError> {
        Self::validate(work_deadline, cleanup_deadline, limits, clock)?;
        Ok(Arc::new(Self {
            workspace,
            work_deadline,
            cleanup_deadline,
            limits,
            cancelled: tokio::sync::watch::channel(false).0,
            state: Mutex::new(ScopeState::default()),
            terminal_admitted: AtomicBool::new(false),
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            dns: super::dns::ScopedDnsJobs::default(),
            #[cfg(all(test, target_os = "linux"))]
            registry_association: std::sync::OnceLock::new(),
            #[cfg(all(test, target_os = "linux"))]
            known_shas_root: None,
            #[cfg(all(test, target_os = "linux"))]
            offline_archives: [None, None, None, None, None],
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            command: None,
        }))
    }
    fn validate(
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
        clock: SourceCommandClock,
    ) -> Result<(), SourceServiceError> {
        let now = Instant::now();
        if !limits.valid()
            || work_deadline <= now
            || work_deadline > now + clock.work()
            || cleanup_deadline < work_deadline
            || cleanup_deadline
                > work_deadline
                    .checked_add(SourceCommandClock::CLEANUP)
                    .ok_or(SourceServiceError::InvalidLimits)?
        {
            return Err(SourceServiceError::InvalidLimits);
        }
        Ok(())
    }
    #[cfg(test)]
    pub(in crate::runtime) fn new_for_test(
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
    ) -> Result<Arc<Self>, SourceServiceError> {
        Self::new(workspace, work_deadline, cleanup_deadline, limits)
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn new_for_test_with_known_shas_allowance(
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
        selected_rules_rust_root: NormalizedAbsolutePath,
    ) -> Result<Arc<Self>, SourceServiceError> {
        Self::new_for_test_with_offline_archive(
            workspace,
            work_deadline,
            cleanup_deadline,
            limits,
            Some(selected_rules_rust_root),
            None,
            false,
        )
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn new_for_test_with_source_charge_census(
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
        known_shas_root: Option<NormalizedAbsolutePath>,
    ) -> Result<Arc<Self>, SourceServiceError> {
        Self::new_for_test_with_offline_archive(
            workspace,
            work_deadline,
            cleanup_deadline,
            limits,
            known_shas_root,
            None,
            true,
        )
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn new_for_test_with_offline_archive(
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
        known_shas_root: Option<NormalizedAbsolutePath>,
        offline_archive: Option<Arc<super::OfflineArchiveBacking>>,
        source_charge_census: bool,
    ) -> Result<Arc<Self>, SourceServiceError> {
        Self::new_for_test_with_offline_archives(
            workspace,
            work_deadline,
            cleanup_deadline,
            limits,
            known_shas_root,
            [offline_archive, None, None, None, None],
            source_charge_census,
        )
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn new_for_test_with_offline_archives(
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
        known_shas_root: Option<NormalizedAbsolutePath>,
        offline_archives: [Option<Arc<super::OfflineArchiveBacking>>; 5],
        source_charge_census: bool,
    ) -> Result<Arc<Self>, SourceServiceError> {
        if !super::offline_archive::cohort_has_unique_urls(&offline_archives) {
            return Err(SourceServiceError::InvalidLimits);
        }
        let mut scope = Self::new(workspace, work_deadline, cleanup_deadline, limits)?;
        // Construction owns the sole Arc; no setter survives publication.
        let owned = Arc::get_mut(&mut scope).expect("new source scope is uniquely owned");
        owned.known_shas_root = known_shas_root;
        owned.offline_archives = offline_archives;
        if source_charge_census {
            owned.enable_source_charge_census_for_test();
        }
        Ok(scope)
    }
    #[cfg(all(test, target_os = "linux"))]
    fn enable_source_charge_census_for_test(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        assert!(state.census.is_none());
        state.census = Some(Default::default());
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn source_charge_census_for_test(
        scope: &mut Arc<Self>,
    ) -> SourceChargeCensusReport {
        Arc::get_mut(scope)
            .expect("enable the source charge census before sharing the scope")
            .enable_source_charge_census_for_test();
        SourceChargeCensusReport(scope.clone())
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn offline_archive_path_for_test(
        &self,
        original_url: &str,
        integrity: &[u8; 32],
    ) -> Option<&NormalizedAbsolutePath> {
        super::offline_archive::cohort_path(&self.offline_archives, original_url, integrity)
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn known_shas_allowance_for_test(
        &self,
    ) -> Option<(&NormalizedAbsolutePath, usize)> {
        self.known_shas_root
            .as_ref()
            .map(|root| (root, super::regular_file::KNOWN_SHAS_OBJECT_BYTES))
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn known_shas_object_bytes_for_test(
        &self,
        demand: &slug_workspace_v2::PathObservationDemand,
    ) -> Option<usize> {
        use slug_workspace_v2::PathObservationNamespace;
        use slug_workspace_v2::PathObservationOperation;
        let (root, maximum) = self.known_shas_allowance_for_test()?;
        (demand.namespace() == PathObservationNamespace::Host
            && demand.operation() == PathObservationOperation::FileBytes
            && demand
                .path()
                .as_path()
                .strip_prefix(root.as_path())
                .is_ok_and(|relative| {
                    relative == std::path::Path::new("rust/private/known_shas.bzl")
                }))
        .then_some(maximum)
    }
    pub(in crate::runtime) fn workspace(&self) -> &NormalizedAbsolutePath {
        &self.workspace
    }

    /// The caller has selected the exact protected Build terminal and drained
    /// acquisition jobs. Keep the scope identity and all existing counters.
    pub(in crate::runtime) fn admit_terminal(
        self: &Arc<Self>,
        _actions: NonZeroUsize,
    ) -> Result<TerminalSourcePermit, SourceServiceError> {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        {
            let maximum_actions = match self.command.as_ref().map(|command| command.clock) {
                Some(SourceCommandClock::Installed(InstalledCommandClock::BootstrapBuild)) => {
                    let maximum = crate::runtime::MAX_BOOTSTRAP_ACTIONS;
                    if _actions.get() > maximum {
                        return Err(SourceServiceError::BootstrapActionPlanLimit {
                            actions: _actions.get(),
                            maximum,
                        });
                    }
                    maximum
                }
                #[cfg(feature = "installed-cquery-diagnostic")]
                Some(SourceCommandClock::Installed(
                    InstalledCommandClock::ProtectedBuildQualification,
                )) => 1_500,
                _ => return Err(SourceServiceError::UnsupportedSourceOwner),
            };
            self.admit_terminal_with_work(terminal_work_for_actions(_actions, maximum_actions))
        }
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        Err(SourceServiceError::UnsupportedSourceOwner)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn admit_terminal_with_work(
        self: &Arc<Self>,
        work: Duration,
    ) -> Result<TerminalSourcePermit, SourceServiceError> {
        if !self.command.as_ref().is_some_and(|command| {
            matches!(command.clock, SourceCommandClock::Installed(profile) if profile.uses_terminal_clock())
        }) {
            return Err(SourceServiceError::UnsupportedSourceOwner);
        }
        let mut state = self.state();
        let now = Instant::now();
        self.check_acquisition_locked(&mut state)?;
        let work_deadline = now
            .checked_add(work)
            .ok_or(SourceServiceError::InvalidLimits)?;
        let cleanup_deadline = work_deadline
            .checked_add(SourceCommandClock::CLEANUP)
            .ok_or(SourceServiceError::InvalidLimits)?;
        self.terminal_admitted.store(true, Ordering::Release);
        Ok(TerminalSourcePermit {
            scope: Arc::clone(self),
            work_deadline,
            cleanup_deadline,
        })
    }

    fn with_terminal_permit<T>(&self, f: impl FnOnce(&TerminalSourcePermit) -> T) -> Option<T> {
        if !self.terminal_admitted.load(Ordering::Acquire) {
            return None;
        }
        TERMINAL_SOURCE_PERMIT
            .try_with(|permit| permit.belongs_to(self).then(|| f(permit)))
            .ok()
            .flatten()
    }

    pub(in crate::runtime) fn terminal_permit(&self) -> Option<TerminalSourcePermit> {
        self.with_terminal_permit(Clone::clone)
    }

    pub(in crate::runtime) fn work_deadline(&self) -> Instant {
        self.with_terminal_permit(TerminalSourcePermit::work_deadline)
            .unwrap_or(self.work_deadline)
    }
    pub(in crate::runtime) fn cleanup_deadline(&self) -> Instant {
        self.with_terminal_permit(TerminalSourcePermit::cleanup_deadline)
            .unwrap_or(self.cleanup_deadline)
    }
    pub(in crate::runtime) fn cleanup_deadline_checked(
        &self,
    ) -> Result<Instant, SourceServiceError> {
        if self.terminal_admitted.load(Ordering::Acquire) {
            return self
                .with_terminal_permit(TerminalSourcePermit::cleanup_deadline)
                .ok_or(SourceServiceError::AcquisitionClosed);
        }
        Ok(self.cleanup_deadline)
    }
    pub(in crate::runtime) fn limits(&self) -> SourceServiceLimits {
        self.limits
    }
    fn state(&self) -> std::sync::MutexGuard<'_, ScopeState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg_attr(all(test, target_os = "linux"), track_caller)]
    fn check_acquisition_locked(&self, state: &mut ScopeState) -> Result<(), SourceServiceError> {
        if self.terminal_admitted.load(Ordering::Acquire) {
            // A retired acquisition caller cannot poison the selected terminal.
            return Err(state.first.unwrap_or(SourceServiceError::AcquisitionClosed));
        }
        self.check_locked(state, false)
    }

    #[cfg_attr(all(test, target_os = "linux"), track_caller)]
    pub(in crate::runtime) fn check_acquisition(&self) -> Result<(), SourceServiceError> {
        self.check_acquisition_locked(&mut self.state())
    }
    #[cfg_attr(all(test, target_os = "linux"), track_caller)]
    fn check_locked(
        &self,
        state: &mut ScopeState,
        allow_closed: bool,
    ) -> Result<(), SourceServiceError> {
        self.check_locked_at(
            state,
            allow_closed,
            SourceTimeoutSite::GenericScope,
            SourceTimeoutPhase::ScopeCheck,
        )
    }
    #[cfg_attr(all(test, target_os = "linux"), track_caller)]
    fn check_locked_at(
        &self,
        state: &mut ScopeState,
        allow_closed: bool,
        site: SourceTimeoutSite,
        phase: SourceTimeoutPhase,
    ) -> Result<(), SourceServiceError> {
        if let Some(error) = state.first {
            #[cfg(all(test, target_os = "linux"))]
            if error == SourceServiceError::WorkDeadline {
                state.timeout.sticky();
            }
            return Err(error);
        }
        let deadline = if self.terminal_admitted.load(Ordering::Acquire) {
            if allow_closed {
                return Err(SourceServiceError::AcquisitionClosed);
            }
            self.with_terminal_permit(TerminalSourcePermit::work_deadline)
                .ok_or(SourceServiceError::AcquisitionClosed)?
        } else {
            self.work_deadline
        };
        let error = if *self.cancelled.borrow() {
            Some(SourceServiceError::Cancelled)
        } else if Instant::now() >= deadline {
            Some(SourceServiceError::WorkDeadline)
        } else if state.closed && !allow_closed {
            Some(SourceServiceError::AcquisitionClosed)
        } else {
            None
        };
        if let Some(error) = error {
            let origin = SourceTimeoutOrigin::common(site, phase);
            #[cfg(all(test, target_os = "linux"))]
            let origin = {
                let mut origin = origin;
                if error == SourceServiceError::WorkDeadline
                    && state.timeout.is_armed()
                    && site == SourceTimeoutSite::GenericScope
                    && phase == SourceTimeoutPhase::ScopeCheck
                {
                    let caller = std::panic::Location::caller();
                    origin.caller = Some(super::timeout_provenance::SourceTimeoutCaller::project(
                        caller.file(),
                        caller.line(),
                    ));
                }
                origin
            };
            let error = Self::poison_locked(state, error, origin);
            self.cancelled.send_replace(true);
            Err(error)
        } else {
            Ok(())
        }
    }
    #[cfg_attr(all(test, target_os = "linux"), track_caller)]
    pub(in crate::runtime) fn check(&self) -> Result<(), SourceServiceError> {
        self.check_locked(&mut self.state(), false)
    }
    /// Read the recorded failure without checking the clock or changing scope state.
    pub(in crate::runtime) fn first_error(&self) -> Option<SourceServiceError> {
        self.state().first
    }
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(in crate::runtime) fn retained_reservation_site(
        &self,
        terminal: &SourceServiceError,
    ) -> Option<(
        RetainedSourceReservationSite,
        &'static std::panic::Location<'static>,
    )> {
        let state = self.state();
        if state.first.as_ref() != Some(terminal) {
            return None;
        }
        state.retained_reservation_site
    }

    pub(in crate::runtime) fn check_network(&self) -> Result<(), SourceServiceError> {
        self.check_acquisition()?;
        if self.limits.allow_network {
            Ok(())
        } else {
            Err(self.poison(SourceServiceError::NetworkDisabled))
        }
    }
    pub(in crate::runtime) fn poison(&self, error: SourceServiceError) -> SourceServiceError {
        self.poison_at(error, SourceTimeoutOrigin::unattributed())
    }
    fn poison_locked(
        state: &mut ScopeState,
        error: SourceServiceError,
        _origin: SourceTimeoutOrigin,
    ) -> SourceServiceError {
        if let Some(first) = state.first {
            #[cfg(all(test, target_os = "linux"))]
            if first == SourceServiceError::WorkDeadline {
                state.timeout.sticky();
            }
            return first;
        }
        state.first = Some(error);
        #[cfg(all(test, target_os = "linux"))]
        if error == SourceServiceError::WorkDeadline {
            state.timeout.created(_origin);
        }
        error
    }
    fn poison_at(
        &self,
        error: SourceServiceError,
        origin: SourceTimeoutOrigin,
    ) -> SourceServiceError {
        self.poison_at_inner(error, origin, false)
    }

    fn poison_at_inner(
        &self,
        error: SourceServiceError,
        origin: SourceTimeoutOrigin,
        current_wait: bool,
    ) -> SourceServiceError {
        self.poison_with_claim(error, origin, current_wait).0
    }

    fn poison_with_claim(
        &self,
        error: SourceServiceError,
        origin: SourceTimeoutOrigin,
        current_wait: bool,
    ) -> (SourceServiceError, bool) {
        let claim = {
            let mut state = self.state();
            if current_wait
                && self.terminal_admitted.load(Ordering::Acquire)
                && self.with_terminal_permit(|_| ()).is_none()
            {
                return (
                    state.first.unwrap_or(SourceServiceError::AcquisitionClosed),
                    false,
                );
            }
            let created = state.first.is_none();
            let first = Self::poison_locked(&mut state, error, origin);
            #[cfg(all(test, target_os = "linux"))]
            if created && error == SourceServiceError::BufferLimit {
                let origin = SourceBufferOrigin::unknown(
                    state.counters.live_buffer_bytes,
                    self.limits.live_buffer_bytes,
                );
                state.buffer.created(origin);
            }
            (first, created)
        };
        self.cancelled.send_replace(true);
        claim
    }
    pub(in crate::runtime) fn poison_buffer_limit_at(
        &self,
        _site: SourceBufferSite,
        _requested: usize,
        _bound: usize,
        _unit: SourceBufferUnit,
    ) -> SourceServiceError {
        let first = {
            let mut state = self.state();
            #[cfg(all(test, target_os = "linux"))]
            let created = state.first.is_none();
            let first = Self::poison_locked(
                &mut state,
                SourceServiceError::BufferLimit,
                SourceTimeoutOrigin::unattributed(),
            );
            #[cfg(all(test, target_os = "linux"))]
            if created {
                let origin = SourceBufferOrigin {
                    site: _site,
                    kind: SourceBufferKind::ExplicitBound,
                    unit: _unit,
                    requested: Some(_requested),
                    bound: Some(_bound),
                    live_bytes: state.counters.live_buffer_bytes,
                    bank_ceiling_bytes: self.limits.live_buffer_bytes,
                };
                state.buffer.created(origin);
            }
            first
        };
        self.cancelled.send_replace(true);
        first
    }
    /// Read the current request's stop signal without changing source state.
    pub(in crate::runtime) fn is_cancelled(&self) -> bool {
        if *self.cancelled.borrow() {
            return true;
        }
        if self.terminal_admitted.load(Ordering::Acquire) {
            return self
                .with_terminal_permit(TerminalSourcePermit::work_deadline)
                .is_none_or(|deadline| Instant::now() >= deadline);
        }
        Instant::now() >= self.work_deadline
    }

    pub(in crate::runtime) fn cancel(&self) {
        self.poison(SourceServiceError::Cancelled);
        self.cancelled.send_replace(true);
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn arm_copy_counts_for_test(&self) {
        self.state().copy_counts.armed = true;
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn copy_counts_for_test(&self) -> copy_counts::CopyCounts {
        self.state().copy_counts
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn copy_created_for_test(&self, length: usize, capacity: usize) {
        self.state()
            .copy_counts
            .created(length as u64, capacity as u64);
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn copy_returned_for_test(&self) {
        self.state().copy_counts.returned();
    }
    pub(in crate::runtime) fn snapshot(&self) -> SourceServiceCounters {
        self.state().counters
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn dns_jobs(&self) -> &super::dns::ScopedDnsJobs {
        &self.dns
    }

    /// Close blocking resolver admission for this original Source scope and
    /// wait for any detached lookup and its unclaimed reply to retire.
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(in crate::runtime) async fn close_dns_jobs(
        &self,
    ) -> std::io::Result<super::ScopedDnsDrain<'_>> {
        self.dns.close().await
    }

    #[cfg(all(
        test,
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(in crate::runtime) fn set_dns_gate_for_test(
        &self,
        host: &str,
        gate: Arc<dyn Fn() + Send + Sync>,
    ) {
        self.dns.set_gate_for_test(host, gate);
    }

    #[cfg(all(
        test,
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(in crate::runtime) fn dns_state_for_test(&self) -> (usize, bool) {
        self.dns.state_for_test()
    }

    #[cfg(test)]
    pub(in crate::runtime::dice) fn first_error_for_test(&self) -> Option<SourceServiceError> {
        self.first_error()
    }
    // Retain only bytes already being read by this snapshot's final scan.
    // Never hold the scope lock across workspace progress or a callback.
    #[cfg(all(test, feature = "installed-cquery-diagnostic", target_os = "linux"))]
    pub(in crate::runtime) fn with_source_preview<T>(
        &self,
        request: &Arc<slug_bzlmod_v2::RepositorySourceSnapshotRequest>,
        paths: &'static [&'static str],
        progress: impl FnOnce() -> T,
    ) -> Option<T> {
        struct Reset<'a>(&'a SourceServiceScope);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.state().source_preview = None;
            }
        }
        {
            let mut state = self.state();
            if state.source_preview.is_some() || !(1..=3).contains(&paths.len()) {
                return None;
            }
            state.source_preview = Some((request.clone(), paths));
        }
        let _reset = Reset(self);
        Some(progress())
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic", target_os = "linux"))]
    pub(in crate::runtime) fn source_preview(
        &self,
        request: &Arc<slug_bzlmod_v2::RepositorySourceSnapshotRequest>,
    ) -> Option<&'static [&'static str]> {
        let state = self.state();
        let (expected, paths) = state.source_preview.as_ref()?;
        Arc::ptr_eq(expected, request).then_some(*paths)
    }

    pub(in crate::runtime) fn charge(
        &self,
        counter: SourceCounter,
        amount: u64,
    ) -> Result<(), SourceServiceError> {
        #[cfg(all(
            feature = "installed-cquery-diagnostic",
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if counter == SourceCounter::DecodedBytes {
            return self.decoded_at(Some(amount), "unattributed", "decode", 0, amount);
        }
        #[cfg(all(test, target_os = "linux"))]
        if counter == SourceCounter::SourceAttempts {
            let (result, record) = self.charge_source_with_record_for_test(
                amount,
                super::SourceChargeDomain::Unassociated,
            );
            if let Some(record) = record {
                self.report_source_charge_for_test(
                    record,
                    super::SourceChargePhase::Unassociated,
                    super::SourceChargeIdentity::Anonymous,
                );
            }
            return result;
        }
        let mut state = self.state();
        self.charge_locked(&mut state, counter, amount)
    }

    #[inline]
    pub(in crate::runtime) fn charge_decoded_at(
        &self,
        amount: u64,
        lane: &'static str,
        operation: &'static str,
        payload: u64,
        read: u64,
    ) -> Result<(), SourceServiceError> {
        #[cfg(all(
            feature = "installed-cquery-diagnostic",
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        return self.decoded_at(Some(amount), lane, operation, payload, read);
        #[cfg(not(all(
            feature = "installed-cquery-diagnostic",
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        {
            let _ = (lane, operation, payload, read);
            self.charge(SourceCounter::DecodedBytes, amount)
        }
    }

    pub(in crate::runtime) fn refuse_decoded_object_at(
        &self,
        lane: &'static str,
        operation: &'static str,
        payload: u64,
    ) -> SourceServiceError {
        #[cfg(all(
            feature = "installed-cquery-diagnostic",
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        return self
            .decoded_at(None, lane, operation, payload, 0)
            .unwrap_err();
        #[cfg(not(all(
            feature = "installed-cquery-diagnostic",
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        {
            let _ = (lane, operation, payload);
            self.poison(SourceServiceError::Limit(SourceCounter::DecodedBytes))
        }
    }

    #[cfg(all(
        feature = "installed-cquery-diagnostic",
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn decoded_at(
        &self,
        amount: Option<u64>,
        lane: &'static str,
        operation: &'static str,
        payload: u64,
        read: u64,
    ) -> Result<(), SourceServiceError> {
        let counter = SourceCounter::DecodedBytes;
        let limit_error = SourceServiceError::Limit(counter);
        let mut state = self.state();
        if amount.is_none()
            && self.terminal_admitted.load(Ordering::Acquire)
            && self.with_terminal_permit(|_| ()).is_none()
        {
            return Err(state.first.unwrap_or(SourceServiceError::AcquisitionClosed));
        }
        let first = state.first.is_none();
        let result = match amount {
            Some(amount) => self.charge_locked(&mut state, counter, amount),
            None => Err(Self::poison_locked(
                &mut state,
                limit_error,
                SourceTimeoutOrigin::unattributed(),
            )),
        };
        let counters = state.counters;
        drop(state);
        if amount.is_none() {
            self.cancelled.send_replace(true);
        }
        if first
            && result == Err(limit_error)
            && let Some(command) = &self.command
            && matches!(command.clock, SourceCommandClock::Installed(_))
        {
            use std::io::Write;

            let stage = command.retired_stages;
            let stage_limit = self.limits.maximum(counter);
            let command_remaining = command.work.remaining(counter);
            let ms = self
                .work_deadline()
                .saturating_duration_since(Instant::now())
                .as_millis();
            let requested = amount.unwrap_or(0);
            let reason = if amount.is_some() {
                "cumulative"
            } else {
                "object"
            };
            let used = counters.decoded_bytes;
            let attempts = counters.source_attempts;
            // Best-effort notice after releasing the scope lock. Sticky
            // refusals cannot issue this message again.
            let _ = writeln!(
                std::io::stderr().lock(),
                "SLUG_SOURCE_DECODE_REFUSAL lane={lane} op={operation} reason={reason} stage={stage} used={used} requested={requested} stage_limit={stage_limit} stage_start_remaining={command_remaining} attempts={attempts} payload={payload} read={read} work_ms_left={ms}"
            );
        }
        result
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn charge_source_with_origin_record_for_test(
        &self,
        amount: u64,
        domain: super::SourceChargeDomain,
    ) -> (
        Result<(), SourceServiceError>,
        bool,
        Option<super::SourceChargeRecord>,
    ) {
        let mut state = self.state();
        let unpoisoned = state.first.is_none();
        let before = state.counters.source_attempts;
        let result = self.charge_locked(&mut state, SourceCounter::SourceAttempts, amount);
        let created =
            unpoisoned && result == Err(SourceServiceError::Limit(SourceCounter::SourceAttempts));
        let after = state.counters.source_attempts;
        let record = state
            .census
            .as_mut()
            .and_then(|c| c.record(amount, domain, before, after, result, created));
        (result, created, record)
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn charge_source_with_record_for_test(
        &self,
        amount: u64,
        domain: super::SourceChargeDomain,
    ) -> (
        Result<(), SourceServiceError>,
        Option<super::SourceChargeRecord>,
    ) {
        let (result, _, record) = self.charge_source_with_origin_record_for_test(amount, domain);
        (result, record)
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn charge_source_attempt_with_origin(
        &self,
    ) -> (Result<(), SourceServiceError>, bool) {
        let (result, created, record) = self
            .charge_source_with_origin_record_for_test(1, super::SourceChargeDomain::Unassociated);
        if let Some(record) = record {
            self.report_source_charge_for_test(
                record,
                super::SourceChargePhase::Unassociated,
                super::SourceChargeIdentity::Anonymous,
            );
        }
        (result, created)
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn report_source_charge_for_test(
        &self,
        record: super::SourceChargeRecord,
        phase: super::SourceChargePhase,
        identity: super::SourceChargeIdentity<'_>,
    ) {
        use std::io::Write;

        use super::source_charge_census::Row;
        use super::source_charge_census::encoded_len;
        if self.state().census.is_none() {
            return;
        }
        let row = Row::new(record, phase, identity);
        let Ok(bytes) = encoded_len(&row) else {
            if let Some(census) = self.state().census.as_mut() {
                census.encoding_failed(true);
            }
            return;
        };
        {
            let mut state = self.state();
            let Some(census) = state.census.as_mut() else {
                return;
            };
            if !census.reserve(&row, bytes) {
                return;
            }
        }
        // Only the existing stdout framing lock is held while borrowed bytes stream.
        let success = std::io::stdout()
            .lock()
            .write_fmt(format_args!("{row}"))
            .is_ok();
        if let Some(census) = self.state().census.as_mut() {
            census.finish(&row, bytes, success);
        }
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn report_source_charge_summary_for_test(&self) {
        use std::io::Write;
        let summary = {
            let state = self.state();
            let Some(census) = state.census.as_ref() else {
                return;
            };
            census
                .summary(self.limits.source_attempts, state.counters.source_attempts)
                .including_summary()
        };
        // A missing/partial summary is invalid evidence; never alter source errors.
        let success = summary.is_ok_and(|summary| {
            std::io::stdout()
                .lock()
                .write_fmt(format_args!("{summary}"))
                .is_ok()
        });
        if !success {
            if let Some(census) = self.state().census.as_mut() {
                census.encoding_failed(false);
            }
        }
    }
    fn counter_limit(&self, counter: SourceCounter) -> u64 {
        let stage_limit = self.limits.maximum(counter);
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if let Some(command) = &self.command {
            return stage_limit.min(command.work.remaining(counter));
        }
        stage_limit
    }

    fn charge_locked(
        &self,
        state: &mut ScopeState,
        counter: SourceCounter,
        amount: u64,
    ) -> Result<(), SourceServiceError> {
        match counter {
            SourceCounter::SourceAttempts | SourceCounter::DecodedBytes => {
                self.check_locked(state, false)?;
            }
            _ => self.check_acquisition_locked(state)?,
        }
        let old = *state.counters.slot(counter);
        let Some(next) = old.checked_add(amount) else {
            let e = SourceServiceError::Overflow(counter);
            state.first = Some(e);
            self.cancelled.send_replace(true);
            return Err(e);
        };
        if next > self.counter_limit(counter) {
            let e = SourceServiceError::Limit(counter);
            state.first = Some(e);
            self.cancelled.send_replace(true);
            return Err(e);
        }
        *state.counters.slot(counter) = next;
        Ok(())
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn arm_registry_association_for_test(
        self: &Arc<Self>,
    ) -> Result<Arc<super::RegistryRequestAssociation>, SourceServiceError> {
        self.arm_registry_association_with_hook(|| {})
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn arm_registry_association_with_hook(
        self: &Arc<Self>,
        before_attachment: impl FnOnce(),
    ) -> Result<Arc<super::RegistryRequestAssociation>, SourceServiceError> {
        {
            let mut state = self.state();
            self.check_acquisition_locked(&mut state)?;
            if state.counters.registry_attempts != 0 || self.registry_association.get().is_some() {
                return Err(SourceServiceError::ForeignScope);
            }
        }
        // Allocate/reserve outside the state lock. Revalidate before publication.
        let association = super::RegistryRequestAssociation::new(self)?;
        before_attachment(); // Deterministic private test boundary, never under a lock.
        let mut state = self.state();
        self.check_acquisition_locked(&mut state)?;
        if state.counters.registry_attempts != 0 || self.registry_association.get().is_some() {
            drop(state);
            return Err(SourceServiceError::ForeignScope);
        }
        let attached = self.registry_association.set(Arc::downgrade(&association));
        if attached.is_ok() {
            state.timeout.arm();
            state.buffer.arm();
        }
        drop(state);
        attached.map_err(|_| SourceServiceError::ForeignScope)?;
        Ok(association)
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn disarm_timeout_for_test(
        &self,
        recorder: *const super::RegistryRequestAssociation,
    ) {
        let mut state = self.state();
        if self
            .registry_association
            .get()
            .is_some_and(|weak| weak.as_ptr() == recorder)
        {
            state.timeout.clear();
            state.buffer.clear();
        }
        // No recorder upgrade or association lock; guard drops before credit Drop.
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn registry_observation_for_test(
        &self,
    ) -> (
        SourceServiceCounters,
        SourceTimeoutSnapshot,
        SourceBufferSnapshot,
    ) {
        let state = self.state();
        (
            state.counters,
            state
                .timeout
                .snapshot(state.first == Some(SourceServiceError::WorkDeadline)),
            state
                .buffer
                .snapshot(state.first == Some(SourceServiceError::BufferLimit)),
        )
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn charge_registry_request_for_test(
        &self,
        request: super::registry_association::RegistryRequestRef<'_>,
    ) -> Result<(), SourceServiceError> {
        let Some(association) = self
            .registry_association
            .get()
            .and_then(std::sync::Weak::upgrade)
        else {
            return self.charge(SourceCounter::RegistryAttempts, 1);
        };
        association.charge(request, || {
            let mut state = self.state();
            let before = state.counters.registry_attempts;
            let had_poison = state.first.is_some();
            let result = self.charge_locked(&mut state, SourceCounter::RegistryAttempts, 1);
            let created_limit = !had_poison
                && state.first == Some(SourceServiceError::Limit(SourceCounter::RegistryAttempts));
            super::registry_association::RegistryChargeObservation {
                before,
                after: state.counters.registry_attempts,
                created_limit,
                result,
            }
            // State guard drops before the possibly last association Arc/credit.
        })
    }
    pub(in crate::runtime) fn remaining(
        &self,
        counter: SourceCounter,
    ) -> Result<u64, SourceServiceError> {
        let mut state = self.state();
        self.check_locked(&mut state, false)?;
        Ok(self.counter_limit(counter) - *state.counters.slot(counter))
    }
    #[cfg_attr(
        all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"),
        track_caller
    )]
    pub(in crate::runtime) fn reserve_buffer(
        self: &Arc<Self>,
        bytes: usize,
    ) -> Result<SourceBufferReservation, SourceServiceError> {
        self.reserve_buffer_at(bytes, SourceBufferSite::Unattributed)
    }
    #[cfg_attr(
        all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"),
        track_caller
    )]
    pub(in crate::runtime) fn reserve_buffer_at(
        self: &Arc<Self>,
        bytes: usize,
        site: SourceBufferSite,
    ) -> Result<SourceBufferReservation, SourceServiceError> {
        self.reserve_buffer_inner(bytes, 0, site)
    }

    #[cfg(target_os = "linux")]
    pub(in crate::runtime) const fn rooted_read_reservation_delta_bytes() -> usize {
        std::mem::size_of::<RootedReadBuffer<'static>>()
            - std::mem::size_of::<SourceBufferReservation>()
    }

    #[cfg(target_os = "linux")]
    #[track_caller]
    pub(in crate::runtime) fn reserve_rooted_batch_buffer<'output, 'loan>(
        self: &Arc<Self>,
        bytes: usize,
        _demands: &[PathObservationDemand],
        output: Option<PhysicalObservationOutput<'output>>,
        read: Option<(&'loan RootedObservationReadPhase<'_>, RootedReadBatchScratch)>,
    ) -> Result<
        (RootedReadBuffer<'loan>, Option<PhysicalObservationOutput<'output>>),
        SourceServiceError,
    > {
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let covered = output
            .as_ref()
            .map_or(0, |output| output.covered_bytes(self, _demands));
        #[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64")))]
        let covered = 0usize;
        let (covered, loan) = match read {
            Some((phase, scratch)) if covered != 0 && phase.matches(self) => {
                // The producer builds the final map directly and allocates
                // only the payload-credit slots its operations can use.
                let covered = covered.saturating_add(scratch.unallocated());
                (covered, phase.lend(self, scratch.actual()))
            }
            _ => (covered, None),
        };
        let credit = self.reserve_rooted_read_inner(
            bytes,
            covered,
            SourceBufferSite::RootedObservationBatch,
            loan,
        )?;
        Ok((credit, output))
    }

    #[cfg(target_os = "linux")]
    #[track_caller]
    pub(in crate::runtime) fn reserve_rooted_observation_io<'loan>(
        self: &Arc<Self>,
        bytes: usize,
        read: Option<&'loan RootedObservationReadPhase<'_>>,
    ) -> Result<RootedReadBuffer<'loan>, SourceServiceError> {
        self.reserve_rooted_read_inner(
            bytes,
            0,
            SourceBufferSite::RootedObservationIo,
            read.and_then(|phase| phase.lend(self, bytes)),
        )
    }

    #[cfg(target_os = "linux")]
    #[track_caller]
    fn reserve_rooted_read_inner<'loan>(
        self: &Arc<Self>,
        bytes: usize,
        output_coverage: usize,
        site: SourceBufferSite,
        loan: Option<RootedObservationReadLoan<'loan>>,
    ) -> Result<RootedReadBuffer<'loan>, SourceServiceError> {
        let covered = output_coverage.saturating_add(loan.as_ref().map_or(0, |loan| loan.bytes()));
        let credit = self.reserve_buffer_inner(bytes, covered, site)?;
        Ok(RootedReadBuffer {
            _source: credit,
            _loan: loan,
        })
    }

    #[cfg_attr(
        all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"),
        track_caller
    )]
    fn reserve_buffer_inner(
        self: &Arc<Self>,
        bytes: usize,
        _covered: usize,
        _site: SourceBufferSite,
    ) -> Result<SourceBufferReservation, SourceServiceError> {
        let mut state = self.state();
        self.check_locked(&mut state, false)?;
        let Some(next) = state.counters.live_buffer_bytes.checked_add(bytes) else {
            state.first = Some(SourceServiceError::BufferLimit);
            #[cfg(all(test, target_os = "linux"))]
            self.record_buffer_reservation(
                &mut state,
                _site,
                bytes,
                SourceBufferKind::ReservationOverflow,
            );
            self.cancelled.send_replace(true);
            return Err(SourceServiceError::BufferLimit);
        };
        if next > self.limits.live_buffer_bytes {
            state.first = Some(SourceServiceError::BufferLimit);
            #[cfg(all(test, target_os = "linux"))]
            self.record_buffer_reservation(
                &mut state,
                _site,
                bytes,
                SourceBufferKind::ReservationCeiling,
            );
            self.cancelled.send_replace(true);
            return Err(SourceServiceError::BufferLimit);
        }
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        // Preserve the full independent Source live-buffer debit above. Only
        // the command-bank quote can use prepayment or omit absent storage.
        let command_credit = match bytes
            .checked_sub(_covered)
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<SourceBufferReservation>()))
            .ok_or(SourceServiceError::Allocation)
            .and_then(|bytes| self.reserve_command_bytes(bytes))
        {
            Ok(credit) => credit,
            Err(error) => {
                // check_locked established that this reservation owns the first refusal.
                if matches!(error, SourceServiceError::RetainedBytes { .. })
                    && self.reports_qualification_graph()
                {
                    state.retained_reservation_site = Some((
                        RetainedSourceReservationSite::Buffer(_site),
                        std::panic::Location::caller(),
                    ));
                }
                let first =
                    Self::poison_locked(&mut state, error, SourceTimeoutOrigin::unattributed());
                drop(state);
                self.cancelled.send_replace(true);
                return Err(first);
            }
        };
        state.counters.live_buffer_bytes = next;
        state.counters.peak_buffer_bytes = state.counters.peak_buffer_bytes.max(next);
        Ok(SourceBufferReservation {
            scope: Arc::clone(self),
            bytes,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            _command_credit: command_credit,
        })
    }
    /// Optional I/O optimization. Capacity refusal leaves the work scope live.
    #[cfg(target_os = "linux")]
    pub(in crate::runtime) fn try_reserve_buffer(
        self: &Arc<Self>,
        bytes: usize,
    ) -> Result<SourceBufferReservation, SourceServiceError> {
        let mut state = self.state();
        self.check_locked(&mut state, false)?;
        let next = state
            .counters
            .live_buffer_bytes
            .checked_add(bytes)
            .filter(|&next| next <= self.limits.live_buffer_bytes)
            .ok_or(SourceServiceError::BufferLimit)?;
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let command_credit = self
            .command_resources()
            .map(|resources| {
                let bytes = bytes
                    .checked_add(std::mem::size_of::<SourceBufferReservation>())
                    .ok_or(SourceServiceError::Allocation)?;
                resources
                    .reserve_optional(bytes, 0, 0)
                    .map_err(SourceServiceError::from_retained_reservation)
            })
            .transpose()?;
        state.counters.live_buffer_bytes = next;
        state.counters.peak_buffer_bytes = state.counters.peak_buffer_bytes.max(next);
        Ok(SourceBufferReservation {
            scope: Arc::clone(self),
            bytes,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            _command_credit: command_credit,
        })
    }

    #[cfg(all(test, target_os = "linux"))]
    fn record_buffer_reservation(
        &self,
        state: &mut ScopeState,
        site: SourceBufferSite,
        requested: usize,
        kind: SourceBufferKind,
    ) {
        state.buffer.created(SourceBufferOrigin {
            site,
            kind,
            unit: SourceBufferUnit::Bytes,
            requested: Some(requested),
            bound: Some(self.limits.live_buffer_bytes),
            live_bytes: state.counters.live_buffer_bytes,
            bank_ceiling_bytes: self.limits.live_buffer_bytes,
        });
    }
    pub(in crate::runtime) async fn during<T, F>(
        &self,
        step: Duration,
        future: F,
    ) -> Result<T, SourceServiceError>
    where
        F: Future<Output = Result<T, SourceServiceError>>,
    {
        self.during_at(SourceTimeoutSite::GenericWait, step, future)
            .await
    }
    pub(in crate::runtime) async fn during_at<T, F>(
        &self,
        site: SourceTimeoutSite,
        step: Duration,
        future: F,
    ) -> Result<T, SourceServiceError>
    where
        F: Future<Output = Result<T, SourceServiceError>>,
    {
        let mut cancel = self.cancelled.subscribe();
        self.check_locked_at(
            &mut self.state(),
            false,
            site,
            SourceTimeoutPhase::DuringEntryCheck,
        )?;
        let chosen = SourceTimeoutDeadline::select(self.work_deadline(), Instant::now(), step);
        let deadline = chosen.deadline;
        let result = tokio::select! { biased;
            _=cancel.changed()=>return Err(self.poison(SourceServiceError::Cancelled)),
            _=tokio::time::sleep_until(deadline.into())=>return Err(self.poison_at_inner(
                SourceServiceError::WorkDeadline,
                chosen.origin(site, SourceTimeoutPhase::Timer, SourceTimeoutReturn::Deadline),
                true)),
            value=future=>value,
        };
        if Instant::now() >= deadline {
            let disposition = if result.is_err() {
                SourceTimeoutReturn::CompletedPrimary
            } else {
                SourceTimeoutReturn::Deadline
            };
            let expired = self.poison_at_inner(
                SourceServiceError::WorkDeadline,
                chosen.origin(site, SourceTimeoutPhase::Postcheck, disposition),
                true,
            );
            return match result {
                Err(primary) => Err(primary),
                Ok(_) => Err(expired),
            };
        }
        let value = result.map_err(|error| {
            self.poison_at_inner(error, SourceTimeoutOrigin::unattributed(), true)
        })?;
        #[cfg(all(test, target_os = "linux"))]
        super::timeout_provenance::before_final_check_for_test();
        self.check_locked_at(
            &mut self.state(),
            false,
            site,
            SourceTimeoutPhase::DuringFinalCheck,
        )?;
        Ok(value)
    }
    pub(in crate::runtime) async fn during_cleanup<T, F>(
        &self,
        future: F,
    ) -> Result<T, SourceServiceError>
    where
        F: Future<Output = Result<T, SourceServiceError>>,
    {
        let deadline = self.cleanup_deadline_checked()?;
        let expired = || {
            self.poison_at_inner(
                SourceServiceError::CleanupDeadline,
                SourceTimeoutOrigin::unattributed(),
                true,
            )
        };
        if Instant::now() >= deadline {
            return Err(expired());
        }
        let result = tokio::select! {biased;
            _=tokio::time::sleep_until(deadline.into())=>Err(expired()),
            value=future=>value,
        };
        if Instant::now() >= deadline {
            let expired = expired();
            // A synchronous Future::poll may cross the deadline before the
            // timer can be polled again. It cannot manufacture joined success.
            // Keep a completed primary refusal if cleanup also expired.
            return match result {
                Err(primary) => Err(primary),
                Ok(_) => Err(expired),
            };
        }
        self.cleanup_deadline_checked()?;
        result
    }
    pub(super) fn close_acquisition(&self) -> Result<(), SourceServiceError> {
        let mut state = self.state();
        self.check_acquisition_locked(&mut state)?;
        state.closed = true;
        Ok(())
    }
    pub(super) fn check_closed_export(&self) -> Result<(), SourceServiceError> {
        let mut state = self.state();
        self.check_locked(&mut state, true)?;
        if !state.closed {
            return Err(SourceServiceError::AcquisitionClosed);
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub(in crate::runtime) struct RootedReadBuffer<'a> {
    _source: SourceBufferReservation,
    _loan: Option<RootedObservationReadLoan<'a>>,
}

pub(in crate::runtime) struct SourceBufferReservation {
    scope: Arc<SourceServiceScope>,
    bytes: usize,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    _command_credit: Option<crate::runtime::repository_physical_root::ResourceCredit>,
}
impl SourceBufferReservation {
    pub(in crate::runtime) fn same_scope(&self, scope: &Arc<SourceServiceScope>) -> bool {
        Arc::ptr_eq(&self.scope, scope)
    }
}

#[cfg(all(test, target_os = "linux"))]
impl SourceBufferReservation {
    pub(super) fn registry_observation(
        &self,
    ) -> (
        SourceServiceCounters,
        SourceTimeoutSnapshot,
        SourceBufferSnapshot,
    ) {
        self.scope.registry_observation_for_test()
    }
    pub(super) fn disarm_timeout(&self, recorder: *const super::RegistryRequestAssociation) {
        self.scope.disarm_timeout_for_test(recorder);
    }
}
impl Drop for SourceBufferReservation {
    fn drop(&mut self) {
        let mut state = self.scope.state();
        state.counters.live_buffer_bytes -= self.bytes;
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "source_attempt_origin_tests.rs"]
mod source_attempt_origin_tests;

#[cfg(all(test, target_os = "linux"))]
pub(super) fn census_layout_for_test() -> (usize, usize, usize, usize) {
    // Test-only mirrors of the immediately preceding field lists, not runtime owners.
    #[allow(dead_code)]
    struct PriorState {
        counters: SourceServiceCounters,
        first: Option<SourceServiceError>,
        closed: bool,
        timeout: SourceTimeoutState,
        buffer: SourceBufferState,
    }
    #[allow(dead_code)]
    struct PriorScope {
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
        cancelled: tokio::sync::watch::Sender<bool>,
        state: Mutex<PriorState>,
        registry_association:
            std::sync::OnceLock<std::sync::Weak<super::RegistryRequestAssociation>>,
        known_shas_root: Option<NormalizedAbsolutePath>,
    }
    (
        std::mem::size_of::<PriorState>(),
        std::mem::size_of::<ScopeState>(),
        std::mem::size_of::<PriorScope>(),
        std::mem::size_of::<SourceServiceScope>(),
    )
}
