//! Private no-payload archive overlay transitions in the owning namespace.
use std::os::unix::fs::OpenOptionsExt;

use super::*;

const STAGE: u64 = 24;
const LOWER: &CStr = c"/tmp/slug-archive-lower";
const UPPER: &CStr = c"/tmp/slug-archive-upper";
const UPPER_DATA: &CStr = c"/tmp/slug-archive-upper/data";
const UPPER_WORK: &CStr = c"/tmp/slug-archive-upper/work";
// Compose verifies both limits against PROJECTED_ARCHIVE_UPPER_QUOTA.
const UPPER_OPTIONS: &CStr = c"size=262144,nr_inodes=262144,mode=0755";
// uuid=null makes statfs report the upper filesystem's ID.
const OVERLAY_OPTIONS: &CStr = c"userxattr,xino=on,uuid=null,lowerdir=/tmp/slug-archive-lower,upperdir=/tmp/slug-archive-upper/data,workdir=/tmp/slug-archive-upper/work";
const FLAGS: libc::c_ulong = libc::MS_NOSUID | libc::MS_NODEV;

pub(super) fn compose(
    plan: &RunPlan,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    deadline: Instant,
) -> Result<File> {
    let (frame, _) = receive_frame(plan, Kind::ArchiveLowerQuota, 0, deadline)?;
    let [bytes, inodes, 0, 0, 0, 0, 0, 0] = frame.words else {
        return Err(invalid(STAGE));
    };
    let expected = (bytes, inodes);
    let lower = attach(
        receive(plan, Kind::ArchiveLower, 3, deadline)?,
        LOWER,
        expected,
        true,
        resources,
        scope,
    )?;
    let facts = quota::facts_for_quota(&lower.file, expected).map_err(|_| invalid(STAGE))?;
    let (bytes, inodes) = wire::SELECTED_RUNTIME_QUOTA;
    if FrozenArchiveQuota::compact_facts(quota::QuotaFacts {
        bytes,
        inodes,
        ..facts
    }) != facts
    {
        return Err(invalid(STAGE));
    }
    create(UPPER)?;
    checked(STAGE, unsafe {
        libc::mount(
            c"tmpfs".as_ptr(),
            UPPER.as_ptr(),
            c"tmpfs".as_ptr(),
            FLAGS,
            UPPER_OPTIONS.as_ptr().cast(),
        )
    })?;
    let upper = directory(UPPER)?;
    create(UPPER_DATA)?;
    create(UPPER_WORK)?;
    checked(STAGE, unsafe {
        libc::mount(
            c"overlay".as_ptr(),
            plan.display.as_ptr(),
            c"overlay".as_ptr(),
            FLAGS,
            OVERLAY_OPTIONS.as_ptr().cast(),
        )
    })?;
    let view = directory(&plan.display)?;
    check_archive_overlay_quota(&view, &upper, PROJECTED_ARCHIVE_UPPER_QUOTA, false)
        .map_err(|e| native(STAGE, e))?;
    let lower_id = identity(&lower.file).map_err(|e| native(STAGE, e))?;
    if lower_id.device == identity(&upper).map_err(|e| native(STAGE, e))?.device
        || lower_id.device
            == mount_identity(&view, MountRootKind::ArchiveOverlay)
                .map_err(|e| native(STAGE, e))?
                .device
    {
        return Err(invalid(STAGE));
    }
    send_layer(
        plan,
        Kind::ArchiveLower,
        &lower.file,
        LOWER,
        resources,
        scope,
    )?;
    send_layer(plan, Kind::ArchiveUpper, &upper, UPPER, resources, scope)?;
    Ok(view)
}

pub(super) fn seal(
    plan: &RunPlan,
    view: &File,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    deadline: Instant,
) -> Result<()> {
    let (frame, _) = receive_frame(plan, Kind::ArchiveSealQuota, 0, deadline)?;
    let [bytes, inodes, 0, 0, 0, 0, 0, 0] = frame.words else {
        return Err(invalid(STAGE));
    };
    let expected = (bytes, inodes);
    if !archive_upper_quota(expected) && !quota::valid_process_upper(expected) {
        return Err(invalid(STAGE));
    }
    let upper = attach(
        receive(plan, Kind::ArchiveUpper, 3, deadline)?,
        UPPER,
        expected,
        false,
        resources,
        scope,
    )?;
    check_archive_overlay_quota(view, &upper.file, expected, false)
        .map_err(|e| native(STAGE, e))?;
    let freeze = |path: &CStr| {
        scope.check().map_err(|_| invalid(STAGE))?;
        checked(STAGE, unsafe {
            libc::mount(
                std::ptr::null(),
                path.as_ptr(),
                std::ptr::null(),
                FLAGS | libc::MS_REMOUNT | libc::MS_RDONLY,
                std::ptr::null(),
            )
        })
    };
    freeze(&plan.display)?;
    let (before, after) = if archive_upper_quota(expected) {
        readonly_quota::compact_attached_from(
            &upper,
            path(UPPER),
            expected,
            resources,
            scope,
            &|| true,
        )
        .map_err(|e| native(STAGE, e))?
    } else {
        let before = quota::facts_for_quota(&upper.file, expected).map_err(|_| invalid(STAGE))?;
        freeze(UPPER)?;
        let after = quota::facts_for_quota(&upper.file, expected).map_err(|_| invalid(STAGE))?;
        if before != after {
            return Err(invalid(STAGE));
        }
        (before, after)
    };
    check_archive_overlay_quota(view, &upper.file, (after.bytes, after.inodes), true)
        .map_err(|e| native(STAGE, e))?;
    send_layer(
        plan,
        Kind::ArchiveUpper,
        &upper.file,
        UPPER,
        resources,
        scope,
    )?;
    send(plan, Kind::Quota, before.transition_words(after), &[])
}

pub(super) fn prepare_process(
    plan: &RunPlan,
    view: &File,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    deadline: Instant,
) -> Result<()> {
    let incoming = receive(plan, Kind::ArchiveUpper, 3, deadline)?;
    let (frame, _) = receive_frame(plan, Kind::ArchiveProcessBudget, 0, deadline)?;
    let [
        lower_bytes,
        lower_inodes,
        upper_bytes,
        upper_inodes,
        0,
        0,
        0,
        0,
    ] = frame.words
    else {
        return Err(invalid(STAGE));
    };
    let archive_quota = (upper_bytes, upper_inodes);
    if !archive_upper_quota(archive_quota) {
        return Err(invalid(STAGE));
    }
    let upper = attach(incoming, UPPER, archive_quota, false, resources, scope)?;
    let (before_view, before_upper) =
        check_archive_overlay_quota(view, &upper.file, archive_quota, false)
            .map_err(|e| native(STAGE, e))?;
    let before = quota::facts_for_quota(&upper.file, archive_quota).map_err(|_| invalid(STAGE))?;
    let admitted = quota::LayeredProcessQuota::admit(lower_bytes, lower_inodes, before)
        .map_err(|_| invalid(STAGE))?;
    let target = (admitted.after.bytes, admitted.after.inodes);
    let observed = quota::resize_layered_process_upper(
        &upper,
        path(UPPER),
        admitted,
        resources,
        scope,
        &|| true,
    )
    .map_err(|e| native(STAGE, e))?;
    if observed != (admitted.before, admitted.after)
        || check_archive_overlay_quota(view, &upper.file, target, false)
            .map_err(|e| native(STAGE, e))?
            != (before_view, before_upper)
    {
        return Err(invalid(STAGE));
    }
    send_layer(
        plan,
        Kind::ArchiveUpper,
        &upper.file,
        UPPER,
        resources,
        scope,
    )?;
    send(plan, Kind::Quota, admitted.attestation(), &[])
}

fn path(name: &CStr) -> &Path {
    use std::os::unix::ffi::OsStrExt;
    Path::new(std::ffi::OsStr::from_bytes(name.to_bytes()))
}

fn create(name: &CStr) -> Result<()> {
    checked(STAGE, unsafe { libc::mkdir(name.as_ptr(), 0o755) })
}

fn directory(name: &CStr) -> Result<File> {
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path(name))
        .map_err(|error| failure(STAGE, error))
}

fn attach(
    incoming: Vec<File>,
    target: &CStr,
    expected_quota: (u64, u64),
    sealed: bool,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
) -> Result<AttachedSetupRoot> {
    let [original, token, owner]: [File; 3] = incoming.try_into().map_err(|_| invalid(STAGE))?;
    let expected =
        backing_identity_for_quota(&original, expected_quota).map_err(|_| invalid(STAGE))?;
    let check = |fd: &File| {
        if sealed {
            readonly::check_readonly(fd).map(|_| ())
        } else {
            readonly::check_writable(fd)
        }
        .map_err(|e| native(STAGE, e))
    };
    check(&original)?;
    check(&token)?;
    create(target)?;
    let attached =
        attach_in_owning_namespace(token, &owner, path(target), resources, scope, &|| true)
            .map_err(|e| native(STAGE, e))?;
    let actual =
        backing_identity_for_quota(&attached.file, expected_quota).map_err(|_| invalid(STAGE))?;
    if !same_backing(expected, actual) {
        return Err(invalid(STAGE));
    }
    check(&attached.file)?;
    Ok(attached)
}

fn send_layer(
    plan: &RunPlan,
    kind: Kind,
    file: &File,
    target: &CStr,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
) -> Result<()> {
    let successor = clone_from_attached_root(file, path(target), resources, scope, &|| true)
        .map_err(|e| native(STAGE, e))?;
    send_mount_successor(plan, kind, file, &successor)
}
