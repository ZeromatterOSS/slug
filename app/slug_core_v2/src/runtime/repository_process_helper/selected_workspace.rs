//! Trusted assembly of the sealed image, writable scratch and certified leaves.
use std::os::unix::fs::MetadataExt;

use nix::fcntl::OFlag;
use nix::fcntl::OpenHow;
use nix::fcntl::ResolveFlag;
use nix::fcntl::openat2;

use super::super::selected_runtime_volume::OpenChannel;
use super::super::selected_runtime_volume::OpenResult;
use super::trace::ExecutableIdentity;
use super::*;

const STAGE: u64 = 17;
const LEAF_IO: RootIoLimits = RootIoLimits {
    max_path_bytes: 4096,
    max_name_bytes: 255,
    max_depth: 2048,
    max_entries: wire::MAX_SELECTED_OVERLAYS,
    max_directory_name_bytes: 0,
    max_file_bytes: 1024 * 1024 * 1024,
    max_link_bytes: 0,
};

pub(super) struct Attachment {
    pub(super) scratch: RootIdentity,
    pub(super) executable: Option<(u64, u64)>,
}

pub(super) fn attach(
    plan: &RunPlan,
    runtime: &File,
    incoming: Vec<File>,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
) -> Result<Attachment> {
    let [original, token, owner]: [File; 3] = incoming.try_into().map_err(|_| invalid(STAGE))?;
    let _io = resources
        .reserve(IO_SCRATCH, wire::MAX_SELECTED_OVERLAYS + 5, 0)
        .map_err(|_| invalid(STAGE))?;
    let at = |error| failure(STAGE, error);
    let check_readonly = |file: &File| readonly::check_readonly(file).map_err(|e| native(STAGE, e));
    check_readonly(runtime)?;
    let root = RootIo::new(runtime, LEAF_IO).map_err(at)?;
    // A Label program keeps its original spelling in the sealed image. Pin
    // its identity before assembly, just as for a scratch overlay.
    let mut executable = None;
    if let Some(program) = plan.argv.first() {
        let path = Path::new(std::ffi::OsStr::from_bytes(program.as_bytes()));
        if !path.starts_with(wire::SELECTED_SCRATCH_ROOT) {
            let relative = path.strip_prefix("/").map_err(|_| invalid(STAGE))?;
            let source =
                match open_tool_member(runtime, &plan.views, path, OFlag::O_RDONLY).map_err(at)? {
                    Some(source) => source,
                    None => root.open_read_regular(relative).map_err(at)?,
                };
            check_readonly(&source)?;
            let metadata = source.metadata().map_err(at)?;
            if metadata.mode() & 0o111 == 0 {
                return Err(invalid(STAGE));
            }
            executable = Some((metadata.dev(), metadata.ino()));
        }
    }
    // Resolve sealed sources before the writable mount hides their directory.
    let mut leaves = Vec::new();
    leaves
        .try_reserve_exact(plan.selected_overlays.len())
        .map_err(|_| invalid(STAGE))?;
    for path in &plan.selected_overlays {
        let path = Path::new(std::ffi::OsStr::from_bytes(&path.as_bytes()[1..]));
        let source = root.open_read_regular(path).map_err(at)?;
        check_readonly(&source)?;
        let metadata = source.metadata().map_err(at)?;
        if metadata.mode() & 0o111 == 0 {
            return Err(invalid(STAGE));
        }
        let path = path
            .strip_prefix(&wire::SELECTED_SCRATCH_ROOT[1..])
            .map_err(|_| invalid(STAGE))?;
        let token = detach_tree(&source, false).map_err(at)?;
        leaves.push((path, metadata, token));
    }

    let scratch_name =
        CString::new(&wire::SELECTED_SCRATCH_ROOT.as_bytes()[1..]).map_err(|_| invalid(STAGE))?;
    let scratch = attach_mount(
        token,
        &owner,
        MountTarget::Beneath {
            anchor: runtime,
            relative: &scratch_name,
        },
        resources,
        scope,
        &|| true,
        MountRootKind::Tmpfs,
    )
    .map_err(|e| native(STAGE, e))?;
    let (attached, flags) =
        backing_identity_and_flags_for_quota(&scratch.file, wire::SELECTED_SCRATCH_QUOTA)
            .map_err(|_| invalid(STAGE))?;
    let required = (libc::ST_NOSUID | libc::ST_NODEV | libc::ST_NOEXEC) as u64;
    if !same_backing(identity(&original).map_err(|e| native(STAGE, e))?, attached)
        || flags & (required | libc::ST_RDONLY as u64) != required
    {
        return Err(invalid(STAGE));
    }
    let root = RootIo::new(&scratch.file, LEAF_IO).map_err(at)?;
    for (path, sealed, token) in leaves {
        scope.check().map_err(|_| invalid(STAGE))?;
        let target = root.open_read_regular(path).map_err(at)?;
        let metadata = target.metadata().map_err(at)?;
        if metadata.mode() != sealed.mode() || metadata.len() != sealed.len() {
            return Err(invalid(STAGE));
        }
        move_mount_to(&token, target.as_raw_fd(), c"", MOVE_TO_EMPTY).map_err(at)?;
        drop(target);

        // RootIo deliberately refuses mount crossings. Open the single leaf
        // from its checked scratch parent to attest the crossing we just made.
        let parent = root
            .open_directory(path.parent().ok_or_else(|| invalid(STAGE))?)
            .map_err(at)?;
        let name = path.file_name().ok_or_else(|| invalid(STAGE))?;
        let name = CString::new(name.as_bytes()).map_err(|_| invalid(STAGE))?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        checked(STAGE, fd)?;
        let leaf = unsafe { File::from_raw_fd(fd) };
        let actual = leaf.metadata().map_err(at)?;
        if (actual.dev(), actual.ino()) != (sealed.dev(), sealed.ino()) {
            return Err(invalid(STAGE));
        }
        check_readonly(&leaf)?;
        if let Some(program) = plan.argv.first()
            && Path::new(std::ffi::OsStr::from_bytes(program.as_bytes()))
                .strip_prefix(wire::SELECTED_SCRATCH_ROOT)
                .ok()
                == Some(path)
        {
            executable = Some((actual.dev(), actual.ino()));
        }
    }
    scope.check().map_err(|_| invalid(STAGE))?;
    Ok(Attachment {
        scratch: attached,
        executable,
    })
}

/// Open a canonical tool member only beneath the declared, attached root.
fn open_tool_member(
    runtime: &File,
    views: &[wire::ViewEntry],
    path: &Path,
    flags: OFlag,
) -> io::Result<Option<File>> {
    let Some((view, suffix)) = views.iter().find_map(|view| {
        let root = Path::new(std::ffi::OsStr::from_bytes(view.display.as_bytes()));
        path.strip_prefix(root).ok().map(|suffix| (view, suffix))
    }) else {
        return Ok(None);
    };
    let resolve = ResolveFlag::RESOLVE_IN_ROOT | ResolveFlag::RESOLVE_NO_SYMLINKS;
    let root = File::from(openat2(
        runtime,
        view.display.as_c_str(),
        OpenHow::new()
            .flags(OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC)
            .resolve(resolve),
    )?);
    let kind = readonly::received_mount_kind(&root).map_err(|error| native(STAGE, error).error)?;
    let id = mount_identity(&root, kind).map_err(|error| native(STAGE, error).error)?;
    if (id.device, id.inode, id.mount) != (view.device, view.inode, view.mount) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let suffix = CString::new(suffix.as_os_str().as_bytes())?;
    Ok(Some(File::from(openat2(
        &root,
        suffix.as_c_str(),
        OpenHow::new()
            .flags(flags | OFlag::O_CLOEXEC)
            .resolve(resolve | ResolveFlag::RESOLVE_NO_XDEV),
    )?)))
}

/// The caller has closed setup FDs and selected the assembled root as cwd.
/// Stacking at "." lets the helper retire the scaffold without a directory
/// inside the sealed runtime, using only its existing mount capability.
pub(super) fn switch_root(expected: RootIdentity) -> Result<()> {
    const STAGE: u64 = 18;
    checked(STAGE, unsafe {
        libc::syscall(libc::SYS_pivot_root, c".".as_ptr(), c".".as_ptr()) as i32
    })?;
    checked(STAGE, unsafe {
        libc::umount2(c".".as_ptr(), libc::MNT_DETACH)
    })?;
    checked(STAGE, unsafe { libc::chdir(c"/".as_ptr()) })?;
    path_identity(Path::new("/"), expected).map_err(|error| native(STAGE, error))
}

/// The kernel resolves PT_INTERP itself. Before execute can use this root,
/// verify that the observed spelling names the same sealed executable here.
pub(super) fn check_interpreters(plan: &RunPlan, broker: &mut OpenChannel) -> Result<()> {
    const STAGE: u64 = 19;
    let io = |error| failure(STAGE, error);
    let root = File::open("/").map_err(io)?;
    let how = |resolve| {
        OpenHow::new()
            .flags(OFlag::O_PATH | OFlag::O_CLOEXEC)
            .resolve(ResolveFlag::RESOLVE_IN_ROOT | ResolveFlag::RESOLVE_NO_MAGICLINKS | resolve)
    };
    for path in &plan.selected_interpreters {
        let OpenResult::File(file) = broker.request(path).map_err(io)? else {
            return Err(invalid(STAGE));
        };
        let admitted = file.metadata().map_err(io)?;
        let local = match openat2(&root, path.as_c_str(), how(ResolveFlag::RESOLVE_NO_XDEV)) {
            // Core already verified the interpreter's exact spelling through
            // every traversed mount in its separately attested runtime clone.
            Err(nix::errno::Errno::EXDEV) if !plan.views.is_empty() => {
                openat2(&root, path.as_c_str(), how(ResolveFlag::empty()))
            }
            result => result,
        };
        let local = File::from(local.map_err(|error| io(error.into()))?);
        let actual = local.metadata().map_err(io)?;
        if !admitted.is_file()
            || admitted.mode() & 0o111 == 0
            || (actual.dev(), actual.ino()) != (admitted.dev(), admitted.ino())
        {
            return Err(invalid(STAGE));
        }
    }
    Ok(())
}

pub(super) fn open_executable(
    plan: &RunPlan,
    expected: (u64, u64),
) -> Result<(File, ExecutableIdentity)> {
    const STAGE: u64 = 20;
    let io = |error| failure(STAGE, error);
    let root = File::open("/").map_err(io)?;
    let how = |flags| {
        OpenHow::new()
            .flags(flags | OFlag::O_PATH | OFlag::O_CLOEXEC)
            .resolve(
                ResolveFlag::RESOLVE_IN_ROOT
                    | ResolveFlag::RESOLVE_NO_SYMLINKS
                    | ResolveFlag::RESOLVE_NO_MAGICLINKS,
            )
    };
    let cwd =
        openat2(&root, plan.cwd.as_c_str(), how(OFlag::O_DIRECTORY)).map_err(|e| io(e.into()))?;
    checked(STAGE, unsafe { libc::fchdir(cwd.as_raw_fd()) })?;
    let file = File::from(
        openat2(&root, plan.argv[0].as_c_str(), how(OFlag::empty())).map_err(|e| io(e.into()))?,
    );
    let metadata = file.metadata().map_err(io)?;
    let flags = readonly::check_readonly(&file).map_err(|e| native(STAGE, e))?;
    if !metadata.is_file()
        || metadata.mode() & 0o111 == 0
        || (metadata.dev(), metadata.ino()) != expected
        || flags & libc::ST_NOEXEC as u64 != 0
    {
        return Err(invalid(STAGE));
    }
    Ok((file, ExecutableIdentity::from_metadata(&metadata)))
}

pub(super) fn certify_descendant(
    path: &CStr,
    broker: &mut OpenChannel,
    views: &[wire::ViewEntry],
) -> io::Result<ExecutableIdentity> {
    let OpenResult::File(owned) = broker.request_executable(path)? else {
        return Err(io::Error::from_raw_os_error(libc::EPERM));
    };
    let root = File::open("/")?;
    let name = Path::new(std::ffi::OsStr::from_bytes(path.to_bytes()));
    let local = match open_tool_member(&root, views, name, OFlag::O_PATH)? {
        Some(file) => file,
        None => File::from(openat2(
            &root,
            path,
            OpenHow::new()
                .flags(OFlag::O_PATH | OFlag::O_CLOEXEC)
                .resolve(
                    ResolveFlag::RESOLVE_IN_ROOT
                        | ResolveFlag::RESOLVE_NO_XDEV
                        | ResolveFlag::RESOLVE_NO_SYMLINKS,
                ),
        )?),
    };
    let flags = readonly::check_readonly(&local).map_err(|error| native(STAGE, error).error)?;
    let expected = owned.metadata()?;
    let actual = local.metadata()?;
    if !actual.is_file()
        || actual.mode() & 0o111 == 0
        || flags & libc::ST_NOEXEC as u64 != 0
        || (actual.dev(), actual.ino()) != (expected.dev(), expected.ino())
    {
        return Err(io::Error::from_raw_os_error(libc::EPERM));
    }
    Ok(ExecutableIdentity::from_metadata(&actual))
}
