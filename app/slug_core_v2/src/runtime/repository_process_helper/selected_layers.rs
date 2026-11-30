//! Compose sealed selected runtime layers in the owning user namespace.
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;

use super::*;

const STAGE: u64 = 23;
const BASE: &CStr = c"/__slug_repositories__/selected_base";
const DELTA: &CStr = c"/__slug_repositories__/selected_delta";
const OPTIONS: &CStr = c"userxattr,xino=on,lowerdir=/__slug_repositories__/selected_delta:/__slug_repositories__/selected_base";

pub(super) fn compose(
    plan: &RunPlan,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    deadline: Instant,
) -> Result<File> {
    let base = attach(
        receive(plan, Kind::SelectedLowerIncoming, 3, deadline)?,
        BASE,
        resources,
        scope,
    )?;
    let delta = attach(
        receive(plan, Kind::Incoming, 3, deadline)?,
        DELTA,
        resources,
        scope,
    )?;
    let base_identity = identity(&base.file).map_err(|error| native(STAGE, error))?;
    let delta_identity = identity(&delta.file).map_err(|error| native(STAGE, error))?;
    if base_identity.device == delta_identity.device {
        return Err(invalid(STAGE));
    }
    checked(STAGE, unsafe {
        libc::mount(
            c"overlay".as_ptr(),
            plan.display.as_ptr(),
            c"overlay".as_ptr(),
            libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV,
            OPTIONS.as_ptr().cast(),
        )
    })?;
    let display = Path::new(OsStr::from_bytes(plan.display.as_bytes()));
    let root = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(display)
        .map_err(|error| failure(STAGE, error))?;
    let combined = mount_identity(&root, MountRootKind::SelectedOverlay)
        .map_err(|error| native(STAGE, error))?;
    path_identity(display, combined).map_err(|error| native(STAGE, error))?;
    if combined.device == base_identity.device || combined.device == delta_identity.device {
        return Err(invalid(STAGE));
    }
    send_base(plan, &base.file, BASE, resources, scope)?;
    scope.check().map_err(|_| invalid(STAGE))?;
    Ok(root)
}

pub(super) fn send_base(
    plan: &RunPlan,
    root: &File,
    display: &CStr,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
) -> Result<()> {
    readonly::check_readonly(root).map_err(|error| native(STAGE, error))?;
    let clone = clone_from_attached_root(
        root,
        Path::new(OsStr::from_bytes(display.to_bytes())),
        resources,
        scope,
        &|| true,
    )
    .map_err(|error| native(STAGE, error))?;
    send_mount_successor(plan, Kind::SelectedBaseSuccessor, root, &clone)
}

fn attach(
    incoming: Vec<File>,
    target: &CStr,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
) -> Result<AttachedSetupRoot> {
    let [original, token, namespace]: [File; 3] =
        incoming.try_into().map_err(|_| invalid(STAGE))?;
    let expected = backing_identity_for_quota(&original, wire::SELECTED_RUNTIME_QUOTA)
        .map_err(|_| invalid(STAGE))?;
    readonly::check_readonly(&original).map_err(|error| native(STAGE, error))?;
    readonly::check_readonly(&token).map_err(|error| native(STAGE, error))?;
    checked(STAGE, unsafe { libc::mkdir(target.as_ptr(), 0o755) })?;
    let root = attach_in_owning_namespace(
        token,
        &namespace,
        Path::new(OsStr::from_bytes(target.to_bytes())),
        resources,
        scope,
        &|| true,
    )
    .map_err(|error| native(STAGE, error))?;
    let actual = backing_identity_for_quota(&root.file, wire::SELECTED_RUNTIME_QUOTA)
        .map_err(|_| invalid(STAGE))?;
    readonly::check_readonly(&root.file).map_err(|error| native(STAGE, error))?;
    if !same_backing(expected, actual) {
        return Err(invalid(STAGE));
    }
    Ok(root)
}
