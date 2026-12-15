//! Inactive consuming native process driver. No DICE transaction, callback,
//! printer, immutable-result constructor or GCC recipe enters this owner.
//! One owned thread exists BEFORE native launch and outlives async cancellation.
use std::ffi::CStr;
use std::ffi::CString;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::fd::AsRawFd;
use std::os::fd::BorrowedFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceRequest;
use slug_bzlmod_v2::RepositoryWorkspaceReservation;
use slug_bzlmod_v2::SelectedScratchProcessCall;
use slug_bzlmod_v2::SelectedToolRole;
use wire::Frame;
use wire::Kind;
use wire::RunMode;
use wire::RunPlan;

use super::super::repository_process_wire as wire;
use super::mount_lease::selected_runtime_volume::OpenResult;
use super::mount_lease::selected_runtime_volume::PathUse;
use super::mount_lease::selected_runtime_volume::SealedPath;
use super::progress::command::RepositoryProcessJob;
#[cfg(test)]
use super::progress::command::RepositoryWorkspaceResultDeliveryProbe;
use super::*;
#[cfg(all(test, feature = "native-probe-observer"))]
use crate::runtime::probe_observer::Observer;
#[cfg(all(test, feature = "native-probe-observer"))]
use crate::runtime::probe_observer::workspace_progress::Stage;
#[path = "repository_process_owner/capture.rs"]
mod capture;
#[path = "repository_process_owner/custody.rs"]
mod custody;
pub use custody::InstalledStageCustody;
#[path = "repository_process_owner/installation.rs"]
mod installation;
#[path = "repository_process_owner/lifecycle.rs"]
mod lifecycle;
#[path = "repository_process_owner/selected_broker.rs"]
mod selected_broker;
#[path = "repository_process_owner/spawn.rs"]
mod spawn;
pub(super) use capture::ReapedBinding;
pub(super) use capture::ReapedCapture;
pub(in crate::runtime) use installation::InstalledProcessPlatform;

/// Only the closed bootstrap/first/continuation owners in command glue implement
/// this private trait. No consumer can substitute an immutable process result.
pub(super) trait ProcessLaunch: Send + 'static {
    type Output: Send + 'static;
    fn mode(&self) -> RunMode;
    fn workspace(&self) -> &slug_workspace_v2::NormalizedAbsolutePath;
    fn display_root(&self) -> &slug_workspace_v2::NormalizedAbsolutePath;
    fn request(&self) -> Option<&RepositoryWorkspaceRequest>;
    fn covered_request_owner(&self) -> Option<Arc<CoveredWorkspaceRequest>>;
    fn root_identity(&self) -> Option<RootIdentity>;
    fn scope(&self) -> &Arc<SourceServiceScope>;
    fn resources(&self) -> &Arc<RepositoryRootResources>;
    fn retirement_observer(
        &self,
    ) -> Option<super::progress::command::RepositoryWorkspaceRetirementObserver> {
        None
    }
    fn take_admitted_job(&mut self) -> Option<RepositoryProcessJob> {
        None
    }
    #[cfg(test)]
    fn process_probe(&self) -> Option<super::progress::command::RepositoryWorkspaceProcessProbe> {
        None
    }
    fn bind_attempt(&mut self, _nonce: &[u8; 16]) -> Result<(), PhysicalRootError> {
        Ok(())
    }
    fn views(&self) -> &[wire::ViewEntry] {
        &[]
    }
    fn selected_overlays(&self) -> &[CString] {
        &[]
    }
    fn selected_interpreters(&self) -> &[CString] {
        &[]
    }
    fn selected_process(&self) -> Option<&SelectedScratchProcessCall> {
        None
    }
    fn selected_read(
        &self,
        _path: &CStr,
        _purpose: PathUse,
        _active: &dyn Fn() -> bool,
    ) -> Result<(OpenResult<SealedPath<'_>>, Option<SelectedToolRole>), PhysicalRootError> {
        Err(PhysicalRootError::Mode)
    }
    fn transfer_view(
        &mut self,
        _slot: usize,
        _socket: BorrowedFd<'_>,
        _nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        Err(PhysicalRootError::Mode)
    }
    fn verify_view_successor(
        &mut self,
        _slot: usize,
        _attached: File,
        _token: File,
        _words: [u64; 8],
    ) -> Result<(), PhysicalRootError> {
        Err(PhysicalRootError::Mode)
    }
    fn namespace(&self) -> Result<Option<BorrowedFd<'_>>, PhysicalRootError>;
    fn transfer(
        &mut self,
        socket: BorrowedFd<'_>,
        nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError>;
    fn verify_successor(
        &mut self,
        attached: File,
        token: File,
        userns: File,
        words: [u64; 8],
        quota: Option<[u64; 8]>,
    ) -> Result<(), PhysicalRootError>;
    fn verify_archive_read_group(&mut self, _parent: File) -> Result<(), PhysicalRootError> {
        Err(PhysicalRootError::Mode)
    }
    fn verify_selected_base(
        &mut self,
        _attached: File,
        _token: File,
        _userns: File,
        _words: [u64; 8],
    ) -> Result<(), PhysicalRootError> {
        Err(PhysicalRootError::Mode)
    }
    fn verify_archive_layer(
        &mut self,
        _kind: Kind,
        _attached: File,
        _token: File,
        _userns: File,
        _words: [u64; 8],
    ) -> Result<(), PhysicalRootError> {
        Err(PhysicalRootError::Mode)
    }
    fn finish_reaped(
        self,
        capture: ReapedCapture,
        _active: &dyn Fn() -> bool,
    ) -> Result<Self::Output, PhysicalRootError>;
}

const THREAD_STACK: usize = 256 * 1024;
const FIXED_CONTROL_BYTES: usize = 512 * 1024;
const POST_REAP_CONTROL_BYTES: usize = THREAD_STACK + FIXED_CONTROL_BYTES;
const PRIOR_PROC_HEAP_BYTES: usize = super::mount_lease::helper::PRIOR_PROC_MOUNT_HEAP_BYTES;
// Keep the full previous non-proc residual, including worker/oneshot control,
// fixed helper scaffolding, and short paths. The mirror tables/pins, mode
// wire, argv, spawn action peak, and stream capture have independent charges.
const METADATA_CONTROL_RESIDUAL_BYTES: usize = FIXED_CONTROL_BYTES - PRIOR_PROC_HEAP_BYTES;
const _: () = assert!(METADATA_CONTROL_RESIDUAL_BYTES >= 128 * 1024);
// The child obtains a separate exact proc slab debit before allocation.
const SPARSE_METADATA_CONTROL_BYTES: usize = THREAD_STACK + METADATA_CONTROL_RESIDUAL_BYTES;

fn control_bytes(mode: RunMode) -> usize {
    POST_REAP_CONTROL_BYTES + mode.plan_retained_bytes()
}

const METADATA_COLLECTION_BYTES: usize =
    POST_REAP_CONTROL_BYTES + spawn::MIRROR_COLLECTION_BYTES;

fn closed_plan_inputs(
    launch: &impl ProcessLaunch,
    mode: RunMode,
) -> Option<([&[u8]; 3], &[wire::ViewEntry])> {
    if !mode.closed_plan()
        || launch.request().is_some()
        || launch.selected_process().is_some()
        || !launch.selected_overlays().is_empty()
        || !launch.selected_interpreters().is_empty()
    {
        return None;
    }
    let views = launch.views();
    let valid_views = if mode == RunMode::PackArchiveReadGroup {
        (2..=wire::MAX_ARCHIVE_READ_GROUP_MEMBERS).contains(&views.len())
    } else {
        views.is_empty()
    };
    if !valid_views {
        return None;
    }
    let display = launch.display_root().as_path().as_os_str().as_bytes();
    let workspace = launch.workspace().as_path().as_os_str().as_bytes();
    let paths = [display, workspace, display];
    if views.is_empty() {
        mode.metadata_plan_allowance(display, workspace)?;
    } else {
        wire::closed_plan_wire_len(paths, &[], views)?;
    }
    Some((paths, views))
}

fn launch_control_bytes(launch: &impl ProcessLaunch, mode: RunMode, launcher: &Path) -> usize {
    if closed_plan_inputs(launch, mode).is_some() {
        // Closed plans fund actual rows after Host mirror collection. Archive
        // packing retains the fixed control and proc allowance throughout.
        return if mode.metadata_plan() && spawn::SPARSE_METADATA_SUPPORTED {
            SPARSE_METADATA_CONTROL_BYTES
        } else {
            METADATA_COLLECTION_BYTES
        };
    }
    ordinary_plan_allowance(launch, mode, launcher)
        .map(|bytes| POST_REAP_CONTROL_BYTES + bytes)
        .unwrap_or_else(|| control_bytes(mode))
}

fn grow_metadata_credit(
    resources: &Arc<RepositoryRootResources>,
    credit: &mut resources::ResourceCredit,
    additional: usize,
) -> Result<(), PhysicalRootError> {
    if additional != 0 {
        // Mandatory admission preserves packed-encoder reclaim. The Driver
        // keeps the same retained, descriptor and backing custody.
        credit
            .bytes
            .try_absorb(resources.reserve(additional, 0, 0)?.bytes)
            .map_err(|_| PhysicalRootError::Resource)?;
    }
    Ok(())
}

fn fund_metadata_plan(
    resources: &Arc<RepositoryRootResources>,
    credit: &mut resources::ResourceCredit,
    plan: usize,
    control_bytes: usize,
) -> Result<(), PhysicalRootError> {
    let retained = add(control_bytes, plan)?;
    let additional = retained.saturating_sub(credit.bytes.charged_bytes());
    grow_metadata_credit(resources, credit, additional)?;
    // The staging table has retired. Final mirror and pin Vecs and their
    // strings are included in this bound and move into the launch intact.
    credit.shrink_retained_to(retained)
}
// Control, stdio, image pins, directory cursor, PID1 and up to three
// transient received rights are positively covered. Spawn can use the
// stdin slot for descriptor cycles. Both inherited image copies fit here.
// Inherited mirror copies are admitted from the validated spawn plan.
// At terminal EOF the four host endpoints and two pidfds fit in the fixed
// allowance after the spawn and received-rights temporaries have retired.
const CONTROL_FDS: usize = 48 + 2;
#[cfg(test)]
pub(super) fn control_descriptors_for_test() -> usize {
    CONTROL_FDS
}
#[cfg(test)]
pub(super) fn capture_backing_for_test() -> u64 {
    capture::payload_backing_bytes().unwrap()
}
const TOTAL_TIME: Duration = Duration::from_secs(30);
const CLEANUP_TIME: Duration = Duration::from_secs(3);

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn failure(message: &'static str) -> PhysicalRootError {
    invalid(message).into()
}

#[cfg(any(test, feature = "repository-workspace-test-support"))]
pub(super) fn bwrap_path() -> &'static Path {
    let system = Path::new(installation::SYSTEM_BWRAP);
    if system.is_file() {
        system
    } else {
        Path::new("/home/linuxbrew/.linuxbrew/Cellar/bubblewrap/0.11.2/bin/bwrap")
    }
}

/// Paths are chosen by Slug's trusted installation, never by an Execute argv.
/// Current executable startup must be protected against external writers.
pub(super) struct ProcessPlatform {
    images: ProcessImages,
    #[cfg(test)]
    observer: Option<Arc<AtomicUsize>>,
    #[cfg(test)]
    hold_before_hello: bool,
    #[cfg(test)]
    hold_after_view_transfer: bool,
}
enum ProcessImages {
    Installed(InstalledProcessPlatform),
    #[cfg(any(test, feature = "repository-workspace-test-support"))]
    Fixture {
        bwrap: PathBuf,
        helper: PathBuf,
    },
}

impl ProcessPlatform {
    fn new(images: ProcessImages) -> Self {
        Self {
            images,
            #[cfg(test)]
            observer: None,
            #[cfg(test)]
            hold_before_hello: false,
            #[cfg(test)]
            hold_after_view_transfer: false,
        }
    }
    fn custody(&self) -> Option<&custody::StageAuthority> {
        match &self.images {
            ProcessImages::Installed(images) => images.custody(),
            #[cfg(any(test, feature = "repository-workspace-test-support"))]
            ProcessImages::Fixture { .. } => None,
        }
    }

    fn launcher_path(&self) -> &Path {
        match &self.images {
            ProcessImages::Installed(_) => Path::new(installation::SYSTEM_BWRAP),
            #[cfg(any(test, feature = "repository-workspace-test-support"))]
            ProcessImages::Fixture { bwrap, .. } => bwrap,
        }
    }
    /// Observation/gate only: no execution plan, payload bytes or policy is
    /// changed. Native tests can cancel an actually armed owner deterministically.
    #[cfg(test)]
    pub(super) fn observe_for_test(
        mut self,
        stage: Arc<AtomicUsize>,
        hold_before_hello: bool,
    ) -> Self {
        self.observer = Some(stage);
        self.hold_before_hello = hold_before_hello;
        self
    }
    /// Hold only after a real RO token has crossed SCM, before final ACK.
    #[cfg(test)]
    pub(super) fn observe_view_transfer_for_test(mut self, stage: Arc<AtomicUsize>) -> Self {
        self.observer = Some(stage);
        self.hold_after_view_transfer = true;
        self
    }
    #[cfg(any(test, feature = "repository-workspace-test-support"))]
    pub(super) fn compiled_cli(helper: PathBuf) -> Self {
        Self::new(ProcessImages::Fixture {
            bwrap: bwrap_path().into(),
            helper,
        })
    }
}

fn environment<'a>(
    execute: &'a slug_bzlmod_v2::RepositoryWorkspaceExecute,
    mut visit: impl FnMut(&'a str, &'a str) -> Result<(), PhysicalRootError>,
) -> Result<(), PhysicalRootError> {
    use slug_bzlmod_v2::RepositoryWorkspaceEnvironmentValue;
    for entry in execute.environment().iter() {
        if let Some(value) = execute.effective_value(entry.name()) {
            visit(entry.name(), value)?;
        }
    }
    for (name, value) in execute.overrides().iter() {
        if execute.environment().get(name).is_none() {
            if let RepositoryWorkspaceEnvironmentValue::Override(value) = value {
                visit(name, value)?;
            }
        }
    }
    Ok(())
}

enum Payload<'a> {
    General(&'a slug_bzlmod_v2::RepositoryWorkspaceExecute),
    Selected(&'a SelectedScratchProcessCall),
}

impl<'a> Payload<'a> {
    fn cwd(&self) -> &str {
        match self {
            Self::General(e) => e.working_directory().path_str(),
            Self::Selected(e) => e.cwd(),
        }
    }

    fn timeout_seconds(&self) -> Result<u64, PhysicalRootError> {
        match self {
            Self::General(e) => {
                u64::try_from(e.timeout_seconds()).map_err(|_| PhysicalRootError::Mode)
            }
            Self::Selected(e) => Ok(e.timeout_seconds()),
        }
    }

    fn args(
        &self,
        mut visit: impl FnMut(&'a str) -> Result<(), PhysicalRootError>,
    ) -> Result<(), PhysicalRootError> {
        match self {
            Self::General(e) => e.argv().iter().try_for_each(|arg| visit(arg.text())),
            Self::Selected(e) => e
                .arguments()
                .iter()
                .try_for_each(|arg| visit(arg.spelling())),
        }
    }

    fn environment(
        &self,
        mut visit: impl FnMut(&'a str, &'a str) -> Result<(), PhysicalRootError>,
    ) -> Result<(), PhysicalRootError> {
        match self {
            Self::General(e) => environment(e, visit),
            Self::Selected(e) => {
                let inherited = e.inherited_environment();
                for entry in inherited.iter() {
                    if !e
                        .environment()
                        .iter()
                        .any(|change| change.name() == entry.name())
                    {
                        visit(entry.name(), entry.value())?;
                    }
                }
                for change in e.environment() {
                    if let Some(value) = change.value() {
                        visit(change.name(), value)?;
                    }
                }
                Ok(())
            }
        }
    }
}

#[derive(Default)]
struct PayloadShape<'a> {
    args: usize,
    env: usize,
    argv0: Option<&'a [u8]>,
    path: Option<&'a [u8]>,
}

impl PlanForecast {
    fn payload<'a>(
        &mut self,
        payload: &Payload<'a>,
    ) -> Result<PayloadShape<'a>, PhysicalRootError> {
        let mut shape = PayloadShape::default();
        let next = |count: usize| {
            count
                .checked_add(1)
                .filter(|&n| n <= wire::MAX_ITEMS)
                .ok_or(PhysicalRootError::Resource)
        };
        payload.args(|arg| {
            shape.args = next(shape.args)?;
            shape.argv0.get_or_insert(arg.as_bytes());
            self.item(arg.len())
        })?;
        payload.environment(|name, value| {
            shape.env = next(shape.env)?;
            if name == "PATH" {
                shape.path.get_or_insert(value.as_bytes());
            }
            self.item(
                name.len()
                    .checked_add(1)
                    .and_then(|n| n.checked_add(value.len()))
                    .ok_or(PhysicalRootError::Resource)?,
            )
        })?;
        Ok(shape)
    }

    fn views(&mut self, views: &[wire::ViewEntry]) -> Result<(), PhysicalRootError> {
        if views.len() > wire::MAX_VIEWS {
            return Err(PhysicalRootError::Resource);
        }
        for view in views {
            self.item(view.display.as_bytes().len())?;
            self.raw(32)?;
        }
        Ok(())
    }
}

fn ordinary_plan_allowance(
    launch: &impl ProcessLaunch,
    mode: RunMode,
    launcher: &Path,
) -> Option<usize> {
    // Selected and layered helpers have their own setup work and admission.
    if !matches!(mode, RunMode::FirstExecute | RunMode::ContinueExecute) {
        return None;
    }
    let RepositoryWorkspaceOperation::Execute(execute) = launch.request()?.operation() else {
        return None;
    };
    let payload = Payload::General(execute);
    let mut forecast = PlanForecast::new(mode.encoded_plan_limit());
    for path in [
        launch.display_root().as_path().as_os_str().as_bytes(),
        launch.workspace().as_path().as_os_str().as_bytes(),
        payload.cwd().as_bytes(),
    ] {
        forecast.item(path.len()).ok()?;
    }
    let shape = forecast.payload(&payload).ok()?;
    let views = launch.views();
    forecast.views(views).ok()?;
    // Quote the complete HostMirror envelope without reading or pinning the
    // mutable Host before process admission.
    forecast
        .raw(wire::MAX_MIRROR_TEXT + wire::MAX_MIRRORS * (4 + wire::MIRROR_BIND_BYTES))
        .ok()?;
    let candidates = wire::ExecutableCandidates::forecast(shape.argv0?, shape.path).ok()?;
    plan_allowance(
        forecast.bytes,
        shape.args,
        shape.env,
        views.len(),
        candidates.retained_bytes(),
        launcher.as_os_str().as_bytes().len(),
    )
}

fn plan_allowance(
    encoded: usize,
    args: usize,
    env: usize,
    views: usize,
    candidates: usize,
    launcher: usize,
) -> Option<usize> {
    // Each owned plan has its CString storage and exact row allocations.
    let argc = args + env;
    let owned = encoded
        + argc * size_of::<CString>()
        + views * size_of::<wire::ViewEntry>()
        + wire::MAX_MIRRORS * size_of::<wire::MirrorEntry>();
    let validation = env * size_of::<&[u8]>();
    let exec_pointers = (argc + 2) * size_of::<*const libc::c_char>();
    // Fixed bwrap prefix, three arguments per mirror, a pointer table,
    // and the current mirror path. Payload PATH expansion is independent.
    let spawn =
        launcher.checked_add(wire::MAX_MIRROR_TEXT + 16 * 1024 + wire::MAX_MIRRORS * 256)?;
    // Ordinary setup retains at most two mountinfo tables and their paths
    // through proc mask verification. Setup follows HELLO acknowledgement,
    // once parent spawn scratch has retired and before helper exec.
    const SETUP_HEAP: usize = 2 * 1024 * 1024;
    let peak = [
        owned + encoded + validation,
        owned + wire::MAX_PLAN + spawn,
        2 * owned + encoded + validation + spawn,
        2 * owned + SETUP_HEAP,
        2 * owned + candidates + exec_pointers,
    ]
    .into_iter()
    .max()?;
    Some(
        peak.max(capture::payload_readback_allowance().ok()?)
            .min(wire::PLAN_RETAINED_BYTES),
    )
}

fn source_work_millis(
    scope: &SourceServiceScope,
    now: impl FnOnce() -> Instant,
) -> Result<u64, PhysicalRootError> {
    scope.check()?;
    let remaining = scope
        .work_deadline()
        .saturating_duration_since(now())
        .as_millis();
    // The wire requires at least one complete millisecond. Refuse on the
    // original scope when no positive timeout fits, without rounding up.
    if remaining == 0 {
        return Err(scope.poison(SourceServiceError::WorkDeadline).into());
    }
    u64::try_from(remaining).map_err(|_| PhysicalRootError::Resource)
}

fn plan<L: ProcessLaunch>(
    launch: &L,
    mode: RunMode,
    mirrors: Vec<wire::MirrorEntry>,
    nonce: [u8; 16],
) -> Result<RunPlan, PhysicalRootError> {
    let display = launch.display_root().as_path().as_os_str().as_bytes();
    let workspace = launch.workspace().as_path().as_os_str().as_bytes();
    let execute = match (launch.request(), launch.selected_process()) {
        (Some(request), None) => match request.operation() {
            RepositoryWorkspaceOperation::Execute(e) => Some(Payload::General(e)),
            _ => return Err(PhysicalRootError::Mode),
        },
        (None, Some(selected)) if mode.selected_execution() => Some(Payload::Selected(selected)),
        (None, None) => None,
        _ => return Err(PhysicalRootError::Mode),
    };
    if mode.has_payload() != execute.is_some() {
        return Err(PhysicalRootError::Mode);
    }
    if mode.metadata_plan()
        && !(launch.views().is_empty()
            && launch.selected_overlays().is_empty()
            && launch.selected_interpreters().is_empty())
    {
        return Err(PhysicalRootError::Mode);
    }
    let cwd = execute.as_ref().map_or(display, |e| e.cwd().as_bytes());
    // Forecast against the exact mode's wire limit before copying any fields.
    let mut forecast = PlanForecast::new(mode.encoded_plan_limit());
    forecast.item(display.len())?;
    forecast.item(workspace.len())?;
    forecast.item(cwd.len())?;
    let shape = if let Some(execute) = &execute {
        forecast.payload(execute)?
    } else {
        PayloadShape::default()
    };
    for row in &mirrors {
        forecast.item(row.name.as_bytes().len())?;
        match &row.source {
            wire::MirrorSource::Bind { .. } => forecast.raw(wire::MIRROR_BIND_BYTES)?,
            wire::MirrorSource::Symlink(target) => {
                forecast.raw(1)?;
                forecast.item(target.as_bytes().len())?;
            }
        }
    }
    forecast.views(launch.views())?;
    if mode.selected_workspace() {
        forecast.raw(8)?;
        for path in launch
            .selected_overlays()
            .iter()
            .chain(launch.selected_interpreters())
        {
            forecast.item(path.as_bytes().len())?;
        }
    }
    // The wire timeout is a projection of the request and the original scope.
    let remaining = source_work_millis(launch.scope(), Instant::now)?;
    let requested = if let Some(e) = &execute {
        e.timeout_seconds()?
            .checked_mul(1000)
            .ok_or(PhysicalRootError::Resource)?
    } else {
        wire::MAX_TIMEOUT_MILLIS
    };
    let timeout_millis = requested.min(wire::MAX_TIMEOUT_MILLIS).min(remaining);
    let cstring = |s: &[u8]| {
        if mode.closed_plan() {
            wire::exact_cstring(s).map_err(PhysicalRootError::from)
        } else {
            CString::new(s).map_err(|_| failure("invalid execution string"))
        }
    };
    let mut argv = Vec::new();
    let mut env = Vec::new();
    if let Some(e) = &execute {
        argv.try_reserve_exact(shape.args)
            .map_err(|_| PhysicalRootError::Resource)?;
        e.args(|arg| {
            argv.push(cstring(arg.as_bytes())?);
            Ok(())
        })?;
        env.try_reserve_exact(shape.env)
            .map_err(|_| PhysicalRootError::Resource)?;
        e.environment(|name, value| {
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(name.len() + 2 + value.len())
                .map_err(|_| PhysicalRootError::Resource)?;
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(b'=');
            bytes.extend_from_slice(value.as_bytes());
            bytes.push(0);
            env.push(
                CString::from_vec_with_nul(bytes)
                    .map_err(|_| failure("invalid execution environment"))?,
            );
            Ok(())
        })?;
    }
    let mut views = Vec::new();
    views
        .try_reserve_exact(launch.views().len())
        .map_err(|_| PhysicalRootError::Resource)?;
    if mode.closed_plan() && views.capacity() != launch.views().len() {
        return Err(PhysicalRootError::Resource);
    }
    for view in launch.views() {
        views.push(wire::ViewEntry {
            display: cstring(view.display.as_bytes())?,
            instance: view.instance,
            device: view.device,
            inode: view.inode,
            mount: view.mount,
        });
    }
    let plan = RunPlan {
        mode,
        display: cstring(display)?,
        workspace: cstring(workspace)?,
        cwd: cstring(cwd)?,
        argv,
        env,
        mirrors,
        views,
        selected_overlays: launch.selected_overlays().to_vec(),
        selected_interpreters: launch.selected_interpreters().to_vec(),
        nonce,
        index: launch.request().map_or(0, |r| r.index() as u64),
        timeout_millis,
    };
    plan.validate()?;
    Ok(plan)
}
fn nonce() -> io::Result<[u8; 16]> {
    let mut value = [0; 16];
    let mut offset = 0;
    while offset < value.len() {
        let n = unsafe {
            libc::getrandom(value[offset..].as_mut_ptr().cast(), value.len() - offset, 0)
        };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            return Err(invalid("empty native nonce"));
        }
        offset += n as usize;
    }
    Ok(value)
}

struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

struct ProcessWorker<L: ProcessLaunch> {
    mode: RunMode,
    platform: ProcessPlatform,
    stop: Arc<AtomicBool>,
    deadline: Instant,
    credit: resources::ResourceCredit,
    send: tokio::sync::oneshot::Sender<Result<L::Output, PhysicalRootError>>,
    #[cfg(all(test, feature = "native-probe-observer"))]
    probe: Option<Arc<Observer>>,
    #[cfg(test)]
    result_delivery: Option<RepositoryWorkspaceResultDeliveryProbe>,
    // LAST, including when the OS refuses to start this thread. Drop the
    // launch and control credits before retiring admission.
    admitted: (L, Option<RepositoryProcessJob>),
}

impl<L: ProcessLaunch> ProcessWorker<L> {
    fn run(self) {
        let (launch, job) = self.admitted;
        #[cfg(test)]
        let cleanup_deadline = launch.scope().cleanup_deadline();
        let result = drive(
            launch,
            self.mode,
            self.platform,
            self.stop,
            self.deadline,
            self.credit,
            #[cfg(all(test, feature = "native-probe-observer"))]
            self.probe.as_deref(),
        );
        #[cfg(test)]
        let finished = result.is_ok();
        let delivery = self.send.send(result);
        #[cfg(test)]
        let delivered = delivery.is_ok();
        // A refused receiver drops the complete output before the job retires.
        drop(delivery);
        #[cfg(test)]
        if finished
            && delivered
            && let Some(probe) = self.result_delivery
        {
            probe.delivered.store(true, Ordering::Release);
            while probe.release_on_drop.strong_count() != 0 && Instant::now() < cleanup_deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        drop(job);
    }
}

/// No native child exists if worker creation fails. A dropped future only sets
/// cancellation; the existing worker retains every command/root/credit owner.
pub(super) async fn run<L: ProcessLaunch>(
    mut launch: L,
    platform: ProcessPlatform,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<L::Output, PhysicalRootError> {
    check(launch.scope(), active)?;
    match &platform.images {
        ProcessImages::Installed(images) => images.verify_resources(launch.resources())?,
        #[cfg(any(test, feature = "repository-workspace-test-support"))]
        ProcessImages::Fixture { .. } => {}
    }
    #[cfg(test)]
    let (platform, result_delivery) = match launch.process_probe() {
        Some(probe) => (
            platform.observe_for_test(probe.stage, probe.hold_before_hello),
            probe
                .result_delivery
                .filter(|_| launch.mode().is_finalize()),
        ),
        None => (platform, None),
    };
    let job = match launch.take_admitted_job() {
        Some(job) => Some(job),
        None => launch
            .retirement_observer()
            .map(|observer| observer.begin_process_job())
            .transpose()?,
    };
    // A later admission failure drops the launch before the job, too.
    let admitted = (launch, job);
    let mode = admitted.0.mode();
    let retained = launch_control_bytes(&admitted.0, mode, platform.launcher_path());
    let credit = admitted
        .0
        .resources()
        .reserve_process_temporary(retained, CONTROL_FDS, mode)
        .map_err(|error| {
            error.at_workspace_allocation(
                admitted.0.scope(),
                WorkspaceAllocationPhase::ProcessTemporary(mode),
            )
        })?;
    let stop = Arc::new(AtomicBool::new(false));
    let cancel = Cancel(stop.clone());
    let (send, mut receive) = tokio::sync::oneshot::channel();
    let scope = admitted.0.scope().clone();
    let deadline = Instant::now() + TOTAL_TIME;
    let worker = ProcessWorker {
        mode,
        platform,
        stop,
        deadline,
        credit,
        send,
        #[cfg(all(test, feature = "native-probe-observer"))]
        probe: crate::runtime::probe_observer::capture(),
        #[cfg(test)]
        result_delivery,
        admitted,
    };
    std::thread::Builder::new()
        .name("slug-repository-owner".into())
        .stack_size(THREAD_STACK)
        .spawn(move || worker.run())
        .map_err(PhysicalRootError::Io)?;
    loop {
        tokio::select! {
            result=&mut receive=>{
                let output=result.map_err(|_|failure("repository worker failed"))?;
                check(&scope,active)?;
                drop(cancel);
                return output;
            }
            _=tokio::time::sleep(Duration::from_millis(10))=>{
                if !active(){cancel.0.store(true,Ordering::Release);return Err(PhysicalRootError::Inactive);}
                if let Err(error)=scope.check(){cancel.0.store(true,Ordering::Release);return Err(error.into());}
                if Instant::now()>=deadline{cancel.0.store(true,Ordering::Release);return Err(io::Error::new(io::ErrorKind::TimedOut,"repository process runtime limit").into());}
            }
        }
    }
}

struct Driver<L: ProcessLaunch> {
    launch: Option<L>,
    child: Option<spawn::Spawned>,
    life: Option<lifecycle::Lifecycle>,
    captures: Option<capture::Captures>,
    plan: Option<RunPlan>,
    credit: resources::ResourceCredit,
    selected_broker: Option<selected_broker::SelectedBroker>,
    helper_mirrors: Option<resources::ResourceCredit>,
    proc_slab: Option<(wire::ProcMountQuote, resources::ResourceCredit)>,
    monitor_mirrors: Option<resources::ResourceCredit>,
}
impl<L: ProcessLaunch> Drop for Driver<L> {
    fn drop(&mut self) {
        if let Some(life) = &mut self.life {
            // Cleanup timeouts are infrastructure failures, never permission to
            // abandon native authority. The ALREADY EXISTING worker keeps the
            // entire driver (command, pins, endpoints, pidfd and ALL credits)
            // armed and retries until actual death/reap is established. This
            // also protects panic unwinding; no cleanup thread/runtime is born.
            let child = self.child.as_ref().unwrap();
            while !life.cleanup(
                child.control.as_fd(),
                child.status.as_fd(),
                self.plan.as_ref().unwrap(),
                child.selected_image.as_ref(),
            ) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Hello,
    ProcMountQuote,
    Ready,
    Successor,
    AfterQuota,
    Views(usize),
    Running,
    Done,
}
fn zero(words: &[u64]) -> bool {
    words.iter().all(|v| *v == 0)
}

enum ControlRead {
    Frame(Frame, Vec<File>),
    Pending,
    Closed,
}

fn receive_control(fd: BorrowedFd<'_>, phase: Phase) -> Result<ControlRead, PhysicalRootError> {
    // The receive must distinguish a pending frame from closure itself. A
    // helper can close between peeking at the socket and receiving from it.
    match wire::receive(fd) {
        Ok((frame, rights)) => Ok(ControlRead::Frame(frame, rights)),
        Err(error) => match error.kind() {
            io::ErrorKind::WouldBlock => Ok(ControlRead::Pending),
            io::ErrorKind::UnexpectedEof if phase == Phase::Done => Ok(ControlRead::Closed),
            io::ErrorKind::UnexpectedEof => Err(failure("helper closed before completion")),
            _ => Err(error.into()),
        },
    }
}

fn eof(fd: BorrowedFd<'_>) -> io::Result<bool> {
    let mut byte = 0u8;
    loop {
        let n = unsafe {
            libc::recv(
                fd.as_raw_fd(),
                (&mut byte as *mut u8).cast(),
                1,
                libc::MSG_PEEK | libc::MSG_DONTWAIT,
            )
        };
        if n >= 0 {
            return Ok(n == 0);
        }
        let e = io::Error::last_os_error();
        match e.kind() {
            io::ErrorKind::Interrupted => continue,
            io::ErrorKind::WouldBlock => return Ok(false),
            _ => return Err(e),
        }
    }
}
fn drive<L: ProcessLaunch>(
    launch: L,
    mode: RunMode,
    platform: ProcessPlatform,
    stop: Arc<AtomicBool>,
    deadline: Instant,
    credit: resources::ResourceCredit,
    #[cfg(all(test, feature = "native-probe-observer"))] probe: Option<&Observer>,
) -> Result<L::Output, PhysicalRootError> {
    #[cfg(all(test, feature = "native-probe-observer"))]
    let closed_stream_stage = match mode {
        RunMode::InitializeArchive | RunMode::InitializeCompactSourceArchive => {
            Some(Stage::BootstrapClosedStreamPoll)
        }
        mode if mode.has_payload() => Some(Stage::ExecuteClosedStreamPoll),
        _ => None,
    };
    let mut driver = Driver {
        launch: Some(launch),
        child: None,
        life: None,
        captures: None,
        plan: None,
        credit,
        selected_broker: None,
        helper_mirrors: None,
        proc_slab: None,
        monitor_mirrors: None,
    };
    let attempt_nonce = nonce()?;
    driver
        .launch
        .as_mut()
        .unwrap()
        .bind_attempt(&attempt_nonce)?;
    let owner = driver.launch.as_ref().unwrap();
    if owner.mode() != mode {
        return Err(PhysicalRootError::Mode);
    }
    // Binding the command and its views to the nonce preserves their paid shape.
    if launch_control_bytes(owner, mode, platform.launcher_path())
        > driver.credit.bytes.charged_bytes()
    {
        return Err(PhysicalRootError::Resource);
    }
    let captures = capture::Captures::new(owner.resources(), mode).map_err(|error| {
        error.at_workspace_allocation(
            owner.scope(),
            WorkspaceAllocationPhase::ProcessCapture(mode),
        )
    })?;
    driver.captures = Some(captures);
    #[cfg(all(test, feature = "native-probe-observer"))]
    let mirror_interval =
        probe.and_then(|probe| probe.workspace_progress_interval(Stage::HostMirror));
    let closed_plan = closed_plan_inputs(owner, mode);
    let sparse = closed_plan.is_some() && mode.metadata_plan() && spawn::SPARSE_METADATA_SUPPORTED;
    let (mirror, rows) = spawn::HostMirror::collect(
        owner.resources(),
        &stop,
        owner.scope(),
        mode,
        sparse.then_some(&mut driver.credit),
    )
    .map_err(|error| {
        if sparse {
            error.at_workspace_allocation(owner.scope(), WorkspaceAllocationPhase::ProcessHostMirror(mode))
        } else {
            error
        }
    })?;
    #[cfg(all(test, feature = "native-probe-observer"))]
    if let Some(interval) = mirror_interval {
        interval.finish();
    }
    let mut control_bytes = POST_REAP_CONTROL_BYTES;
    let mut quote_proc = false;
    let mut metadata_after_hello = None;
    if let Some((paths, views)) = closed_plan {
        if stop.load(Ordering::Acquire) {
            return Err(PhysicalRootError::Inactive);
        }
        owner.scope().check()?;
        let allowance = if sparse {
            match spawn::closed_metadata_plan_bytes(
                paths,
                &rows,
                mirror.pin_capacity(),
                platform.launcher_path(),
            ) {
                Some(allowance) => {
                    control_bytes = SPARSE_METADATA_CONTROL_BYTES;
                    quote_proc = true;
                    metadata_after_hello = Some(add(control_bytes, allowance.after_hello)?);
                    allowance.launch
                }
                None => mode.plan_retained_bytes(),
            }
        } else {
            wire::actual_closed_plan_allowance(paths, &rows, views)
                .ok_or(PhysicalRootError::Resource)?
        };
        fund_metadata_plan(owner.resources(), &mut driver.credit, allowance, control_bytes).map_err(
            |error| {
                error.at_workspace_allocation(
                    owner.scope(),
                    WorkspaceAllocationPhase::ProcessMetadataPlan(mode),
                )
            },
        )?;
    }
    driver.plan = Some(plan(owner, mode, rows, attempt_nonce)?);
    if stop.load(Ordering::Acquire) {
        return Err(PhysicalRootError::Inactive);
    }
    owner.scope().check()?;
    let plan = driver.plan.as_ref().unwrap();
    // Both the helper and its monitor may inherit every bind pin. Keep both
    // allowances in the driver until their respective close proofs.
    let count = plan.mirror_bind_count();
    let mut inherited = owner.resources().reserve(0, 2 * count, 0)?;
    driver.helper_mirrors = Some(inherited.split_descriptor_credit(count)?);
    driver.monitor_mirrors = Some(inherited);
    let child = spawn::launch(
        &platform,
        plan,
        &mirror,
        owner.namespace()?,
        owner.resources(),
    )
    .map_err(|error| {
        error.at_workspace_allocation(owner.scope(), WorkspaceAllocationPhase::ProcessSpawnActions(mode))
    })?;
    driver.life = Some(lifecycle::Lifecycle::new(child.pid));
    driver.child = Some(child);
    // Successful spawn installed the pinned files in the child. Only the
    // inherited copies remain open once the parent's pins are dropped.
    drop(mirror);
    #[cfg(test)]
    {
        if let Some(stage) = &platform.observer {
            stage.store(1, Ordering::Release);
        }
        // The private HELLO is never received/ACKed in this gate. Bootstrap
        // therefore cannot create its selected root before test cancellation.
        while platform.hold_before_hello {
            if stop.load(Ordering::Acquire) {
                return Err(PhysicalRootError::Inactive);
            }
            driver.launch.as_ref().unwrap().scope().check()?;
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let start = Instant::now();
    let mut phase = Phase::Hello;
    let mut quota = None;
    let mut completion = None;
    let mut custody = None;
    let mut control_closed = false;
    // A readiness FD only wakes the same proof loop. Retire it before the
    // driver releases its control credit, including cancellation and errors.
    let mut monitor_wait = None;
    let mut monitor_wait_attempted = false;
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(PhysicalRootError::Inactive);
        }
        driver.launch.as_ref().unwrap().scope().check()?;
        if start.elapsed() >= TOTAL_TIME {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "repository process runtime limit",
            )
            .into());
        }
        let child = driver.child.as_ref().unwrap();
        let captures = driver.captures.as_mut().unwrap();
        captures.drain(child.stdout.as_fd(), false)?;
        captures.drain(child.stderr.as_fd(), true)?;
        #[cfg(test)]
        if captures.stream_len(false) != 0 {
            if let Some(stage) = &platform.observer {
                stage.store(3, Ordering::Release);
            }
        }
        if !control_closed {
            for _ in 0..16 {
                let (frame, mut rights) = match receive_control(child.control.as_fd(), phase)? {
                    ControlRead::Frame(frame, rights) => (frame, rights),
                    ControlRead::Pending => break,
                    ControlRead::Closed => {
                        control_closed = true;
                        break;
                    }
                };
                if !frame.matches(driver.plan.as_ref().unwrap()) {
                    return Err(failure("foreign helper frame"));
                }
                let owner = driver.launch.as_mut().unwrap();
                let life = driver.life.as_mut().unwrap();
                match frame.kind {
                    Kind::Hello if phase == Phase::Hello => {
                        let plan = driver.plan.as_ref().unwrap();
                        life.accept_hello(plan, frame, rights, child.selected_image.as_ref())?;
                        if let Some(retained) = metadata_after_hello.take() {
                            // Parent argv and its mirror pins have retired.
                            // Both plans and inherited descriptors stay paid.
                            driver.credit.shrink_retained_to(retained)?;
                        }
                        if mode.selected_execution()
                            && let Some(observer) = platform.custody()
                        {
                            custody = Some(
                                observer.arm(
                                    plan,
                                    frame,
                                    child
                                        .selected_image
                                        .as_ref()
                                        .ok_or_else(|| failure("missing selected helper image"))?,
                                    life.pid1()?,
                                    custody::Wait::new(owner.scope(), &stop, deadline),
                                )?,
                            );
                        }
                        let mut ack = Frame::new(Kind::HelloAck, frame.nonce, frame.index);
                        ack.words = plan.hello_ack_words(quote_proc, custody.is_some())?;
                        wire::send(child.control.as_fd(), &ack, &[])?;
                        phase = if quote_proc {
                            Phase::ProcMountQuote
                        } else {
                            Phase::Ready
                        };
                    }
                    Kind::ProcMountQuote if phase == Phase::ProcMountQuote && rights.is_empty() => {
                        let quote = wire::ProcMountQuote::from_words(frame.words)?;
                        if stop.load(Ordering::Acquire) {
                            return Err(PhysicalRootError::Inactive);
                        }
                        owner.scope().check()?;
                        let credit = owner
                            .resources()
                            .reserve(quote.slab_bytes(), 0, 0)
                            .map_err(|error| {
                                error.at_workspace_allocation(
                                    owner.scope(),
                                    WorkspaceAllocationPhase::ProcessProcMountTable(mode),
                                )
                            })?;
                        driver.proc_slab = Some((quote, credit));
                        let grant = Frame {
                            kind: Kind::ProcMountGrant,
                            ..frame
                        };
                        wire::send(child.control.as_fd(), &grant, &[])?;
                        phase = Phase::Ready;
                    }
                    Kind::Ready
                        if phase == Phase::Ready
                            && rights.is_empty()
                            && frame.words
                                == driver
                                    .proc_slab
                                    .as_ref()
                                    .map_or([0; 8], |(quote, _)| quote.words()) =>
                    {
                        // host_view releases both before sending READY. The
                        // Driver retains them through reaping on any refusal.
                        drop(driver.proc_slab.take());
                        drop(driver.helper_mirrors.take());
                        if !owner.mode().is_initialize() {
                            life.sent_authority()?;
                            owner.transfer(child.control.as_fd(), &frame.nonce)?;
                        }
                        phase = if owner.mode().selected_workspace() && !owner.views().is_empty() {
                            owner.transfer_view(0, child.control.as_fd(), &frame.nonce)?;
                            view_transfer_gate(&platform, &stop, owner.scope())?;
                            Phase::Views(0)
                        } else {
                            Phase::Successor
                        };
                    }
                    Kind::Quota
                        if phase == Phase::Successor
                            && owner.mode().expects_quota()
                            && rights.is_empty() =>
                    {
                        quota = Some(frame.words);
                        phase = Phase::AfterQuota;
                    }
                    Kind::SelectedBaseSuccessor
                        if phase == Phase::Successor
                            && owner.mode().returns_selected_base()
                            && rights.len() == 3 =>
                    {
                        let [attached, token, userns]: [File; 3] = rights
                            .try_into()
                            .map_err(|_| failure("invalid selected base rights"))?;
                        owner.verify_selected_base(attached, token, userns, frame.words)?;
                    }
                    Kind::ArchiveLower | Kind::ArchiveUpper
                        if phase == Phase::Successor
                            && owner.mode().archive_overlay()
                            && rights.len() == 3 =>
                    {
                        let [attached, token, userns]: [File; 3] = rights
                            .try_into()
                            .map_err(|_| failure("invalid archive layer rights"))?;
                        owner.verify_archive_layer(
                            frame.kind,
                            attached,
                            token,
                            userns,
                            frame.words,
                        )?;
                    }
                    Kind::Successor
                        if owner.mode() == RunMode::PackArchiveReadGroup
                            && phase == Phase::Successor
                            && rights.len() == 1
                            && zero(&frame.words) =>
                    {
                        owner.verify_archive_read_group(rights.pop().unwrap())?;
                        wire::send(
                            child.control.as_fd(),
                            &Frame::new(Kind::Ack, frame.nonce, frame.index),
                            &[],
                        )?;
                        phase = Phase::Running;
                    }
                    Kind::Successor
                        if rights.len() == 3
                            && owner.mode() != RunMode::PackArchiveReadGroup
                            && ((phase == Phase::AfterQuota && owner.mode().expects_quota())
                                || (phase == Phase::Successor
                                    && !owner.mode().expects_quota())) =>
                    {
                        let array: [File; 3] = rights
                            .try_into()
                            .map_err(|_| failure("invalid successor rights"))?;
                        let [attached, token, userns] = array;
                        owner.verify_successor(
                            attached,
                            token,
                            userns,
                            frame.words,
                            quota.take(),
                        )?;
                        if owner.views().is_empty() || owner.mode().selected_workspace() {
                            wire::send(
                                child.control.as_fd(),
                                &Frame::new(Kind::Ack, frame.nonce, frame.index),
                                &[],
                            )?;
                            driver.selected_broker = selected_broker::SelectedBroker::start(
                                owner,
                                child.control.as_fd(),
                                &frame,
                            )?;
                            phase = Phase::Running;
                        } else {
                            owner.transfer_view(0, child.control.as_fd(), &frame.nonce)?;
                            view_transfer_gate(&platform, &stop, owner.scope())?;
                            phase = Phase::Views(0);
                        }
                    }
                    Kind::ViewSuccessor
                        if matches!(phase, Phase::Views(_)) && rights.len() == 2 =>
                    {
                        let Phase::Views(slot) = phase else {
                            unreachable!()
                        };
                        if frame.words[0] != slot as u64 || slot >= owner.views().len() {
                            return Err(failure("foreign readonly view slot"));
                        }
                        let [attached, token]: [File; 2] = rights
                            .try_into()
                            .map_err(|_| failure("invalid view successor rights"))?;
                        owner.verify_view_successor(slot, attached, token, frame.words)?;
                        let next = slot + 1;
                        if next == owner.views().len() && owner.mode().selected_workspace() {
                            // The root must be recursively cloned with every
                            // admitted view attached before ACK can be sent.
                            phase = Phase::Successor;
                        } else if next == owner.views().len() {
                            wire::send(
                                child.control.as_fd(),
                                &Frame::new(Kind::Ack, frame.nonce, frame.index),
                                &[],
                            )?;
                            phase = Phase::Running;
                        } else {
                            owner.transfer_view(next, child.control.as_fd(), &frame.nonce)?;
                            view_transfer_gate(&platform, &stop, owner.scope())?;
                            phase = Phase::Views(next);
                        }
                    }
                    Kind::Done | Kind::SelectedDone
                        if phase == Phase::Running && rights.is_empty() =>
                    {
                        // Running follows the exact Hello/Ack on this private
                        // channel. A selected trace still requires the broker
                        // grants and complete namespace/stream retirement.
                        let grants = driver
                            .selected_broker
                            .as_ref()
                            .map(|broker| broker.check_done(owner.selected_interpreters().len()))
                            .transpose()?;
                        completion = Some(ProcessCompletion::receive(owner.mode(), frame, grants)?);
                        life.note_done();
                        phase = Phase::Done;
                    }
                    Kind::ExecError | Kind::SetupError => {
                        return Err(io::Error::other(format!(
                            "repository helper stage {} errno {}",
                            frame.words[0], frame.words[1]
                        ))
                        .into());
                    }
                    _ => return Err(failure("unexpected helper phase or rights")),
                }
            }
        }
        if let Some(broker) = &mut driver.selected_broker {
            broker.service(driver.launch.as_ref().unwrap(), &stop)?;
        }
        let captures = driver.captures.as_ref().unwrap();
        if let Some(proof) = driver
            .life
            .as_mut()
            .unwrap()
            .proof(captures.out_eof && captures.err_eof && control_closed)?
        {
            drop(monitor_wait);
            // The namespace and monitor are reaped and all streams reached
            // EOF. Close the parent endpoints and pidfd before returning the
            // runner's descriptor credit to post-reap verification.
            drop(driver.child.take());
            drop(driver.life.take());
            drop(driver.selected_broker.take());
            drop(driver.monitor_mirrors.take());
            driver.credit.retain_descriptor_slots(0)?;
            if phase != Phase::Done {
                return Err(failure("unbound native completion"));
            }
            driver.launch.as_ref().unwrap().scope().check()?;
            if stop.load(Ordering::Acquire) {
                return Err(PhysicalRootError::Inactive);
            }
            let owner = driver.launch.take().unwrap();
            let root = owner
                .root_identity()
                .ok_or_else(|| failure("missing completed physical root"))?;
            let capture = driver.captures.take().unwrap().finish(
                completion.ok_or_else(|| failure("missing reaped helper completion"))?,
                driver.plan.take().unwrap(),
                owner.covered_request_owner(),
                root,
                proof,
                custody
                    .take()
                    .map(|permit| (permit, custody::Wait::new(owner.scope(), &stop, deadline))),
                &mut driver.credit,
                control_bytes,
            )?;
            #[cfg(all(test, feature = "native-probe-observer"))]
            let post_reap_span = probe.and_then(|probe| {
                use crate::runtime::probe_observer::workspace_progress::Stage;
                if matches!(
                    owner.mode(),
                    RunMode::FinalizeSourceArchive | RunMode::FinalizeCompactSourceArchive
                ) {
                    probe.workspace_progress_span(Stage::SourcePostReap)
                } else {
                    None
                }
            });
            let finished = owner.finish_reaped(capture, &|| !stop.load(Ordering::Acquire));
            #[cfg(all(test, feature = "native-probe-observer"))]
            if finished.is_ok()
                && let Some(span) = post_reap_span
            {
                span.finish();
            }
            return finished;
        }
        let child = driver.child.as_ref().unwrap();
        let captures = driver.captures.as_ref().unwrap();
        let streams_closed = control_closed && captures.out_eof && captures.err_eof;
        let mut polls = [
            libc::pollfd {
                fd: if control_closed {
                    -1
                } else {
                    child.control.as_raw_fd()
                },
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: if captures.out_eof {
                    -1
                } else {
                    child.stdout.as_raw_fd()
                },
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: if captures.err_eof {
                    -1
                } else {
                    child.stderr.as_raw_fd()
                },
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: driver.selected_broker.as_ref().map_or(-1, |broker| {
                    broker.pending_fd(driver.plan.as_ref().unwrap().selected_interpreters.len())
                }),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        if streams_closed {
            if !monitor_wait_attempted {
                monitor_wait_attempted = true;
                monitor_wait = driver.life.as_ref().unwrap().open_monitor_readiness();
            }
            if let Some(wait) = &monitor_wait {
                polls[0].fd = wait.as_raw_fd();
            }
        }
        #[cfg(all(test, feature = "native-probe-observer"))]
        let closed_stream_wait = if streams_closed {
            probe
                .zip(closed_stream_stage)
                .and_then(|(probe, stage)| probe.workspace_progress_span(stage))
        } else {
            None
        };
        let polled = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, 10) };
        if polled < 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e.into());
            }
        }
        if streams_closed && polls[0].revents != 0 {
            // Readiness is level-triggered. Recheck proof instead of polling
            // the same already-ready FD again if another witness is pending.
            monitor_wait = None;
        }
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some(wait) = closed_stream_wait
            && polled >= 0
        {
            wait.finish();
        }
    }
}

fn view_transfer_gate(
    _platform: &ProcessPlatform,
    _stop: &AtomicBool,
    _scope: &Arc<SourceServiceScope>,
) -> Result<(), PhysicalRootError> {
    #[cfg(test)]
    if _platform.hold_after_view_transfer {
        if let Some(stage) = &_platform.observer {
            stage.store(2, Ordering::Release);
        }
        loop {
            if _stop.load(Ordering::Acquire) {
                return Err(PhysicalRootError::Inactive);
            }
            _scope.check()?;
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "repository_process_owner/tests.rs"]
mod tests;

enum ProcessCompletion {
    Ordinary(i32),
    Selected(
        wire::SelectedExecTrace,
        selected_broker::SelectedDescendantGrants,
    ),
}

impl ProcessCompletion {
    fn receive(
        mode: RunMode,
        frame: Frame,
        grants: Option<selected_broker::SelectedDescendantGrants>,
    ) -> Result<Self, PhysicalRootError> {
        match (mode.selected_execution(), frame.kind, grants) {
            (false, Kind::Done, grants) if grants.is_none_or(|grants| grants.authorizes(0)) => {
                Ok(Self::Ordinary(normal_status(frame.words)?))
            }
            (true, Kind::SelectedDone, Some(grants)) => Ok(Self::Selected(
                wire::SelectedExecTrace::from_words(frame.words)?,
                grants,
            )),
            _ => Err(failure(
                "helper completion does not match its execution mode",
            )),
        }
    }

    fn reaped_code(self, mode: RunMode) -> Result<i32, PhysicalRootError> {
        match (self, mode.selected_execution()) {
            (Self::Ordinary(code), false) => Ok(code),
            (Self::Selected(trace, grants), true)
                if grants.authorizes(trace.descendant_execs()) =>
            {
                Ok(trace.code())
            }
            _ => Err(failure(
                "selected repository execs do not match authenticated grants",
            )),
        }
    }
}

fn normal_status(words: [u64; 8]) -> Result<i32, PhysicalRootError> {
    if words[0] > 0xff00 || words[0] & 0xff != 0 || words[1] != 1 || !zero(&words[2..]) {
        return Err(failure("repository payload did not exit normally"));
    }
    Ok((words[0] >> 8) as i32)
}

struct PlanForecast {
    bytes: usize,
    limit: usize,
}
impl PlanForecast {
    fn new(limit: usize) -> Self {
        Self {
            bytes: wire::PLAN_FIXED_BYTES,
            limit,
        }
    }
    fn raw(&mut self, bytes: usize) -> Result<(), PhysicalRootError> {
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|n| *n <= self.limit)
            .ok_or(PhysicalRootError::Resource)?;
        Ok(())
    }
    fn item(&mut self, bytes: usize) -> Result<(), PhysicalRootError> {
        self.raw(bytes.checked_add(4).ok_or(PhysicalRootError::Resource)?)
    }
}
