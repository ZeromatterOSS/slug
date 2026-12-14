//! Early, single-threaded PID 1 for the native repository runner. This entry
//! receives only an immutable sealed plan and an anonymous private channel;
//! immutable DICE observations never contain this authority.
use std::ffi::CStr;
use std::ffi::CString;
use std::os::fd::AsFd;
use std::time::Duration;
use std::time::Instant;

use wire::Frame;
use wire::Kind;
use wire::RunMode;
use wire::RunPlan;

use super::*;
use crate::runtime::repository_process_wire as wire;

#[path = "repository_process_helper/archive_overlay.rs"]
mod archive_overlay;
#[path = "repository_process_helper/selected_execute.rs"]
mod selected_execute;
#[path = "repository_process_helper/selected_layers.rs"]
mod selected_layers;
#[path = "repository_process_helper/selected_scratch.rs"]
mod selected_scratch;
#[path = "repository_process_helper/selected_workspace.rs"]
mod selected_workspace;
#[path = "repository_process_helper/setup.rs"]
mod setup;

pub(in crate::runtime::repository_physical_root) const PRIOR_PROC_MOUNT_HEAP_BYTES: usize =
    setup::PRIOR_PROC_MOUNT_HEAP_BYTES;
#[path = "repository_process_helper/supervisor.rs"]
mod supervisor;
#[path = "repository_process_helper/trace.rs"]
mod trace;

#[derive(Debug)]
struct Failure {
    stage: u64,
    error: io::Error,
}
type Result<T> = std::result::Result<T, Failure>;
fn failure(stage: u64, error: io::Error) -> Failure {
    Failure { stage, error }
}
fn invalid(stage: u64) -> Failure {
    failure(
        stage,
        io::Error::new(
            io::ErrorKind::InvalidData,
            "repository helper refused setup",
        ),
    )
}
fn native(stage: u64, error: MountLeaseError) -> Failure {
    match error {
        MountLeaseError::Io(error) | MountLeaseError::Root(PhysicalRootError::Io(error)) => {
            failure(stage, error)
        }
        _ => invalid(stage),
    }
}
fn checked(stage: u64, value: i32) -> Result<()> {
    if value < 0 {
        Err(failure(stage, io::Error::last_os_error()))
    } else {
        Ok(())
    }
}
fn control() -> BorrowedFd<'static> {
    // run() validates that descriptor 3 is open and a seqpacket socket first.
    unsafe { BorrowedFd::borrow_raw(wire::CONTROL_FD) }
}
fn send(plan: &RunPlan, kind: Kind, words: [u64; 8], rights: &[BorrowedFd<'_>]) -> Result<()> {
    let frame = Frame {
        kind,
        nonce: plan.nonce,
        index: plan.index,
        words,
    };
    wire::send(control(), &frame, rights).map_err(|e| failure(8, e))
}
fn receive(plan: &RunPlan, kind: Kind, count: usize, deadline: Instant) -> Result<Vec<File>> {
    receive_words(plan, kind, count, [0; 8], deadline)
}
fn receive_words(
    plan: &RunPlan,
    kind: Kind,
    count: usize,
    words: [u64; 8],
    deadline: Instant,
) -> Result<Vec<File>> {
    let (frame, files) = receive_frame(plan, kind, count, deadline)?;
    if frame.words != words {
        return Err(invalid(8));
    }
    Ok(files)
}

fn receive_frame(
    plan: &RunPlan,
    kind: Kind,
    count: usize,
    deadline: Instant,
) -> Result<(Frame, Vec<File>)> {
    loop {
        match wire::receive(control()) {
            Ok((frame, files)) => {
                if frame.kind != kind || !frame.matches(plan) || files.len() != count {
                    return Err(invalid(8));
                }
                return Ok((frame, files));
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(failure(8, io::Error::from(io::ErrorKind::TimedOut)));
                }
                let mut poll = libc::pollfd {
                    fd: wire::CONTROL_FD,
                    events: libc::POLLIN,
                    revents: 0,
                };
                checked(8, unsafe { libc::poll(&mut poll, 1, 10) })?;
            }
            Err(error) => return Err(failure(8, error)),
        }
    }
}

/// Called only by the reserved CLI dispatch before ordinary argument parsing or
/// Tokio startup. The runner owns and prepays this helper until actual death.
pub(in crate::runtime) fn run() -> i32 {
    if unsafe { libc::fcntl(wire::CONTROL_FD, libc::F_GETFD) } < 0
        || wire::check_socket(control()).is_err()
        || unsafe { libc::fcntl(wire::PLAN_FD, libc::F_GETFD) } < 0
    {
        return 125;
    }
    let input = unsafe { File::from_raw_fd(wire::PLAN_FD) };
    let plan = match RunPlan::read_sealed(&input) {
        Ok(plan) => plan,
        Err(_) => return 125,
    };
    drop(input);
    match run_checked(&plan) {
        Ok(()) => 0,
        Err(error) => {
            let mut words = [0; 8];
            words[0] = error.stage;
            words[1] = error.error.raw_os_error().unwrap_or(libc::EINVAL) as u64;
            let _ = send(&plan, Kind::SetupError, words, &[]);
            125
        }
    }
}
/// One Ack from the launch owner, consumed at the trusted first fork.
struct SelectedForkPermit {
    mode: RunMode,
    nonce: [u8; 16],
    index: u64,
    qualified_clone3: bool,
}

impl SelectedForkPermit {
    fn consume(self, plan: &RunPlan) -> Result<bool> {
        if self.mode != plan.mode
            || self.nonce != plan.nonce
            || self.index != plan.index
            || !plan.mode.selected_execution()
        {
            return Err(invalid(20));
        }
        Ok(self.qualified_clone3)
    }
}

fn run_checked(plan: &RunPlan) -> Result<()> {
    if unsafe { libc::getpid() } != 1 {
        return Err(invalid(2));
    }
    setup::single_thread()?;
    setup::stdio()?;
    checked(2, unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) })?;
    checked(2, unsafe {
        libc::fcntl(wire::CONTROL_FD, libc::F_SETFD, libc::FD_CLOEXEC)
    })?;
    let deadline = Instant::now() + Duration::from_millis(plan.timeout_millis);
    let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, 1, 0) };
    if pidfd < 0 {
        return Err(failure(2, io::Error::last_os_error()));
    }
    let pidfd = unsafe { File::from_raw_fd(pidfd as i32) };
    let words = plan.hello_words();
    if plan.mode.selected_execution() {
        // The namespace has a private proc mount. Send the kernel's running
        // image descriptor, including for an unlinked sealed helper memfd.
        let image =
            unsafe { libc::open(c"/proc/self/exe".as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        checked(2, image)?;
        let image = unsafe { File::from_raw_fd(image) };
        send(plan, Kind::Hello, words, &[pidfd.as_fd(), image.as_fd()])?;
    } else {
        send(plan, Kind::Hello, words, &[pidfd.as_fd()])?;
    }
    // No setup mutation or selected-root creation occurs before the launch
    // owner retains PID1 and acknowledges the bound executable and request.
    let (ack, _) = receive_frame(plan, Kind::HelloAck, 0, deadline)?;
    let quoted_proc = match ack.words[0] {
        0 => false,
        1 => true,
        _ => return Err(invalid(8)),
    };
    let qualified_clone3 = match ack.words[2] {
        0 => false,
        1 => true,
        _ => return Err(invalid(8)),
    };
    if ack.words
        != plan
            .hello_ack_words(quoted_proc, qualified_clone3)
            .map_err(|e| failure(8, e))?
    {
        return Err(invalid(8));
    }
    let selected_fork = plan
        .mode
        .selected_execution()
        .then_some(SelectedForkPermit {
            mode: plan.mode,
            nonce: ack.nonce,
            index: ack.index,
            qualified_clone3,
        });
    drop(pidfd);

    // The outer worker pays the complete plan/setup allowance before spawning.
    // This separate local bank bounds helper-owned intermediate objects; it is
    // never imported as the parent's source counters or shared backing guard.
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(16 * 1024 * 1024, 256, ARCHIVE_BYTES)
            .map_err(|_| invalid(1))?,
    )
    .map_err(|_| invalid(1))?;
    let _plan = resources
        .reserve(wire::PLAN_RETAINED_BYTES, wire::MAX_MIRRORS + 8, 0)
        .map_err(|_| invalid(1))?;
    let workspace = slug_workspace_v2::NormalizedAbsolutePath::new(
        std::str::from_utf8(plan.workspace.as_bytes()).map_err(|_| invalid(1))?,
    )
    .map_err(|_| invalid(1))?;
    let scope = SourceServiceScope::for_repository_helper(
        workspace,
        deadline,
        deadline + Duration::from_secs(2),
    )
    .map_err(|_| invalid(1))?;
    let proc_quote = setup::host_view(plan, quoted_proc, deadline)?;
    setup::mountpoint(plan)?;
    send(
        plan,
        Kind::Ready,
        proc_quote.map_or([0; 8], wire::ProcMountQuote::words),
        &[],
    )?;
    if plan.mode == RunMode::PackArchiveReadGroup {
        return pack_archive_read_group(plan, deadline);
    }
    let composed = plan.mode == RunMode::ComposeSelectedRuntime;
    let layered = plan.mode == RunMode::ExecuteSelectedLayeredWorkspace;
    let root_kind = if plan.mode.archive_overlay() {
        MountRootKind::ArchiveOverlay
    } else if composed || layered {
        MountRootKind::SelectedOverlay
    } else {
        MountRootKind::Tmpfs
    };
    let (initial, attached) = if composed {
        (
            Some(selected_layers::compose(
                plan, &resources, &scope, deadline,
            )?),
            None,
        )
    } else if plan.mode == RunMode::ComposeArchiveOverlay {
        (
            Some(archive_overlay::compose(
                plan, &resources, &scope, deadline,
            )?),
            None,
        )
    } else if plan.mode.is_initialize() {
        (Some(setup::initialize_root(plan)?), None)
    } else {
        let mut files = receive(plan, Kind::Incoming, 3, deadline)?;
        let owner = files.pop().ok_or_else(|| invalid(4))?;
        let token = files.pop().ok_or_else(|| invalid(4))?;
        let original = files.pop().ok_or_else(|| invalid(4))?;
        let attached = attach_mount(
            token,
            &owner,
            MountTarget::Display(Path::new(plan.display.to_str().map_err(|_| invalid(4))?)),
            &resources,
            &scope,
            &|| true,
            root_kind,
        )
        .map_err(|e| native(5, e))?;
        if !same_backing(
            mount_identity(&original, root_kind).map_err(|e| native(5, e))?,
            mount_identity(&attached.file, root_kind).map_err(|e| native(5, e))?,
        ) {
            return Err(invalid(5));
        }
        drop(original);
        drop(owner);
        (None, Some(attached))
    };
    let root = initial
        .as_ref()
        .unwrap_or_else(|| &attached.as_ref().expect("attached role").file);
    if plan.mode == RunMode::SealArchiveOverlay {
        archive_overlay::seal(plan, root, &resources, &scope, deadline)?;
    }
    let grown_archive_upper = if plan.mode == RunMode::GrowArchiveUpper {
        let (frame, _) = receive_frame(plan, Kind::ArchiveGrowthQuota, 0, deadline)?;
        let [old_bytes, old_inodes, new_bytes, new_inodes, 0, 0, 0, 0] = frame.words else {
            return Err(invalid(6));
        };
        let (before, after) = quota::grow_archive_upper(
            attached.as_ref().ok_or_else(|| invalid(6))?,
            Path::new(plan.display.to_str().map_err(|_| invalid(6))?),
            (old_bytes, old_inodes),
            (new_bytes, new_inodes),
            &resources,
            &scope,
            &|| true,
        )
        .map_err(|e| native(6, e))?;
        send(plan, Kind::Quota, before.transition_words(after), &[])?;
        Some((after.bytes, after.inodes))
    } else {
        None
    };
    if matches!(
        plan.mode,
        RunMode::PrepareArchiveOverlayProcess | RunMode::FirstExecuteLayered
    ) {
        archive_overlay::prepare_process(plan, root, &resources, &scope, deadline)?;
    }
    if plan.mode == RunMode::FirstExecute {
        let (before, after) = quota::shrink_attached(
            attached.as_ref().ok_or_else(|| invalid(6))?,
            Path::new(plan.display.to_str().map_err(|_| invalid(6))?),
            &resources,
            &scope,
            &|| true,
        )
        .map_err(|e| native(6, e))?;
        send(
            plan,
            Kind::Quota,
            [
                before.bytes,
                before.inodes,
                before.allocated,
                before.used_inodes,
                after.bytes,
                after.inodes,
                after.allocated,
                after.used_inodes,
            ],
            &[],
        )?;
    }
    let compact_quota = if matches!(
        plan.mode,
        RunMode::FinalizeArchive
            | RunMode::FinalizeSourceArchive
            | RunMode::FinalizeCompactSourceArchive
            | RunMode::FinalizeProjectedArchiveLower
    ) {
        let (before, after) = readonly_quota::compact_attached_from(
            attached.as_ref().ok_or_else(|| invalid(6))?,
            Path::new(plan.display.to_str().map_err(|_| invalid(6))?),
            match plan.mode {
                RunMode::FinalizeProjectedArchiveLower => wire::SELECTED_RUNTIME_QUOTA,
                RunMode::FinalizeCompactSourceArchive => SourceArchiveOpening::Compact.quota(),
                _ => quota(RepositoryWorkspaceMode::Archive),
            },
            &resources,
            &scope,
            &|| true,
        )
        .map_err(|e| native(6, e))?;
        send(
            plan,
            Kind::Quota,
            [
                before.bytes,
                before.inodes,
                before.allocated,
                before.used_inodes,
                after.bytes,
                after.inodes,
                after.allocated,
                after.used_inodes,
            ],
            &[],
        )?;
        Some((after.bytes, after.inodes))
    } else {
        None
    };
    if plan.mode == RunMode::FinalizeProcess {
        readonly_quota::freeze_process_attached(
            attached.as_ref().ok_or_else(|| invalid(6))?,
            Path::new(plan.display.to_str().map_err(|_| invalid(6))?),
            &resources,
            &scope,
            &|| true,
        )
        .map_err(|error| native(6, error))?;
    }
    let root_quota = match plan.mode {
        RunMode::InitializeSelectedScratch => wire::SELECTED_SCRATCH_QUOTA,
        RunMode::InitializeSelectedRuntime
        | RunMode::FinalizeSelectedRuntime
        | RunMode::AttachSelectedWorkspace
        | RunMode::ExecuteSelectedWorkspace
        | RunMode::ExecuteSelectedWorkspaceWithBase
        | RunMode::ExecuteSelectedLayeredWorkspace => wire::SELECTED_RUNTIME_QUOTA,
        RunMode::InitializeArchive | RunMode::FinalizeArchive | RunMode::FinalizeSourceArchive => {
            quota(RepositoryWorkspaceMode::Archive)
        }
        RunMode::InitializeCompactSourceArchive | RunMode::FinalizeCompactSourceArchive => {
            SourceArchiveOpening::Compact.quota()
        }
        RunMode::GrowArchiveUpper => grown_archive_upper.ok_or_else(|| invalid(6))?,
        _ => quota(RepositoryWorkspaceMode::Process),
    };
    if !composed && !layered && !plan.mode.archive_overlay() {
        backing_identity_for_quota(root, compact_quota.unwrap_or(root_quota))
            .map_err(|_| invalid(6))?;
    }
    if plan.mode == RunMode::FinalizeSelectedRuntime {
        setup::seal_runtime(plan)?;
    }
    let mut selected = None;
    let successor = if plan.mode.selected_workspace() {
        let incoming = receive(plan, Kind::SelectedScratchIncoming, 3, deadline)?;
        transfer_views(plan, Some(root), &resources, &scope, deadline)?;
        if plan.mode == RunMode::ExecuteSelectedWorkspaceWithBase {
            selected_layers::send_base(plan, root, &plan.display, &resources, &scope)?;
        }
        selected = Some(selected_workspace::attach(
            plan, root, incoming, &resources, &scope,
        )?);
        clone_attached_mount(
            root,
            Path::new(wire::SELECTED_RUNTIME_ROOT),
            &resources,
            &scope,
            &|| true,
            true,
            root_kind,
        )
        .map_err(|e| native(7, e))?
    } else if composed || plan.mode.archive_overlay() {
        clone_attached_mount(
            root,
            Path::new(plan.display.to_str().map_err(|_| invalid(7))?),
            &resources,
            &scope,
            &|| true,
            false,
            root_kind,
        )
        .map_err(|error| native(7, error))?
    } else if plan.mode.is_finalize() && plan.mode != RunMode::GrowArchiveUpper {
        readonly::clone_readonly_from_attached_root(
            root,
            Path::new(plan.display.to_str().map_err(|_| invalid(7))?),
            &resources,
            &scope,
            &|| true,
        )
        .map_err(|e| native(7, e))?
        .into_clone()
    } else {
        clone_from_attached_root(
            root,
            Path::new(plan.display.to_str().map_err(|_| invalid(7))?),
            &resources,
            &scope,
            &|| true,
        )
        .map_err(|e| native(7, e))?
    };
    if plan.mode.compact_source_archive() {
        // The detached token is O_PATH. Its identity was already attested
        // during cloning; statfs checks the same superblock's explicit quota.
        quota::facts_for_quota(&successor.token, compact_quota.unwrap_or(root_quota))
            .map_err(|_| invalid(7))?;
    }
    let a = successor.attached;
    send_mount_successor(plan, Kind::Successor, root, &successor)?;
    if !plan.mode.selected_workspace() {
        transfer_views(plan, None, &resources, &scope, deadline)?;
    }
    receive(plan, Kind::Ack, 0, deadline)?;
    setup::finish_mounts(plan)?;
    if plan.mode.selected_execution() {
        checked(14, unsafe { libc::fchdir(root.as_raw_fd()) })?;
    } else {
        setup::cwd(plan, root, &resources, &scope)?;
    }
    drop(successor);
    drop(initial);
    drop(attached);
    checked(
        9,
        unsafe { libc::syscall(libc::SYS_close_range, 4u32, u32::MAX, 0u32) } as i32,
    )?;
    setup::single_thread()?;
    let proc = if plan.mode.selected_execution() {
        Some(trace::TraceProc::pin().map_err(|error| failure(20, error))?)
    } else {
        None
    };
    if plan.mode.selected_workspace() {
        selected_workspace::switch_root(a)?;
    }
    setup::retire_privileges()?;
    setup::limits(plan.timeout_millis, plan.mode)?;
    if !plan.selected_interpreters.is_empty() || proc.is_some() {
        let [broker]: [File; 1] = receive(plan, Kind::SelectedBroker, 1, deadline)?
            .try_into()
            .map_err(|_| invalid(19))?;
        let mut broker = super::selected_runtime_volume::OpenChannel::new(
            broker, plan.nonce, plan.index, deadline,
        )
        .map_err(|error| failure(19, error))?;
        selected_workspace::check_interpreters(plan, &mut broker)?;
        if let Some(proc) = proc {
            let selected = selected.ok_or_else(|| invalid(20))?;
            let executable = selected_workspace::open_executable(
                plan,
                selected.executable.ok_or_else(|| invalid(20))?,
            )?;
            let scratch = selected_scratch::Access::pin(selected.scratch, plan)?;
            let trace = selected_execute::run(
                plan,
                executable,
                proc,
                broker,
                scratch,
                deadline,
                selected_fork.ok_or_else(|| invalid(20))?,
            )?;
            send(plan, Kind::SelectedDone, trace.words(), &[])?;
            return Ok(());
        }
    }
    if !plan.mode.has_payload() {
        return finish_without_payload(plan);
    }
    supervisor::execute(plan, deadline)
}

fn pack_archive_read_group(plan: &RunPlan, deadline: Instant) -> Result<()> {
    const GROUP_PARENT_STAGE: u64 = 21;
    const GROUP_MEMBER_STAGE: u64 = 22;
    let parent = archive_read_group::empty_parent(&plan.display, plan.views.len())
        .map_err(|error| native(GROUP_PARENT_STAGE, error))?;
    for (index, view) in plan.views.iter().enumerate() {
        let mut words = [0; 8];
        words[0] = index as u64;
        let [token]: [File; 1] = receive_words(plan, Kind::Incoming, 1, words, deadline)?
            .try_into()
            .map_err(|_| invalid(8))?;
        archive_read_group::attach_member(&parent, index, &token, view)
            .map_err(|error| native(GROUP_MEMBER_STAGE, error))?;
    }
    send(plan, Kind::Successor, [0; 8], &[parent.as_fd()])?;
    drop(parent);
    receive(plan, Kind::Ack, 0, deadline)?;
    setup::finish_mounts(plan)?;
    setup::retire_privileges()?;
    setup::limits(plan.timeout_millis, plan.mode)?;
    finish_without_payload(plan)
}

fn finish_without_payload(plan: &RunPlan) -> Result<()> {
    let mut status = 0;
    let waited = unsafe { libc::waitpid(-1, &mut status, libc::__WALL | libc::WNOHANG) };
    if waited != -1 || io::Error::last_os_error().raw_os_error() != Some(libc::ECHILD) {
        return Err(invalid(12));
    }
    send(plan, Kind::Done, [0, 1, 0, 0, 0, 0, 0, 0], &[])
}

fn send_mount_successor(
    plan: &RunPlan,
    kind: Kind,
    root: &File,
    successor: &AttachedMountClone,
) -> Result<()> {
    let a = successor.attached;
    let d = successor.detached;
    let n = successor.namespace;
    send(
        plan,
        kind,
        [
            a.device, a.inode, a.mount, d.device, d.inode, d.mount, n.device, n.inode,
        ],
        &[
            root.as_fd(),
            successor.token.as_fd(),
            successor.owner.as_fd(),
        ],
    )
}

/// Trusted sequential handoff. Each temporary attachment is closed after its
/// successor is sent; namespace attachment itself lasts until actual helper
/// death. No payload can run until the parent validates the whole batch.
fn transfer_views(
    plan: &RunPlan,
    selected_root: Option<&File>,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    deadline: Instant,
) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;

    for (slot, row) in plan.views.iter().enumerate() {
        let mut words = [0; 8];
        words[0] = slot as u64;
        let mut files = receive_words(plan, Kind::ViewIncoming, 1, words, deadline)?;
        let token = files.pop().ok_or_else(|| invalid(16))?;
        let kind = readonly::received_mount_kind(&token).map_err(|e| native(16, e))?;
        let incoming = mount_identity(&token, kind).map_err(|e| native(16, e))?;
        if incoming.device != row.device
            || incoming.inode != row.inode
            || incoming.mount != row.mount
        {
            return Err(invalid(16));
        }
        let _owner_credit = resources.reserve(8192, 2, 0).map_err(|_| invalid(16))?;
        let owner = current_owner(resources).map_err(|e| native(16, e))?;
        let source_display = Path::new(row.display.to_str().map_err(|_| invalid(16))?);
        let (scaffold, display, relative) = match selected_root {
            Some(_) => {
                let relative = source_display.strip_prefix("/").map_err(|_| invalid(16))?;
                (
                    None,
                    Path::new(wire::SELECTED_RUNTIME_ROOT).join(relative),
                    relative,
                )
            }
            None => {
                let scaffold = File::options()
                    .read(true)
                    .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                    .open(wire::RESERVED_PREFIX)
                    .map_err(|error| failure(16, error))?;
                let relative = source_display
                    .strip_prefix(wire::RESERVED_PREFIX)
                    .map_err(|_| invalid(16))?;
                (Some(scaffold), source_display.to_owned(), relative)
            }
        };
        let anchor = selected_root
            .or(scaffold.as_ref())
            .ok_or_else(|| invalid(16))?;
        let relative = CString::new(relative.as_os_str().as_bytes()).map_err(|_| invalid(16))?;
        let attached = attach_mount(
            token,
            &owner,
            MountTarget::Beneath {
                anchor,
                relative: &relative,
            },
            resources,
            scope,
            &|| true,
            kind,
        )
        .map_err(|e| native(16, e))?;
        let flags = readonly::check_readonly(&attached.file).map_err(|e| native(16, e))?;
        let successor = readonly::clone_readonly_mount(
            &attached.file,
            &display,
            resources,
            scope,
            &|| true,
            kind,
        )
        .map_err(|e| native(16, e))?
        .into_clone();
        let a = successor.attached;
        let d = successor.detached;
        send(
            plan,
            Kind::ViewSuccessor,
            [
                slot as u64,
                a.device,
                a.inode,
                a.mount,
                d.device,
                d.inode,
                d.mount,
                flags,
            ],
            &[attached.file.as_fd(), successor.token.as_fd()],
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "repository_process_helper/tests.rs"]
mod tests;
