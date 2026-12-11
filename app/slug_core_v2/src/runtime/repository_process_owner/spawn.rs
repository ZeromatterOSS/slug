//! Bounded Host view acquisition and posix_spawn machinery. The FD aliases in
//! this leaf select pinned HOST mounts only; no workspace root is reopened.
//! Spawn actions and closefrom are source-derived from the protected
//! repository_process.rs runner; no GCC argument/source/environment policy is
//! imported.
use std::ffi::CStr;
use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::ptr;

use super::*;

struct Pin {
    file: File,
    _credit: resources::ResourceCredit,
}
struct Row {
    row: wire::MirrorEntry,
    pin: Option<Pin>,
}
pub(super) struct HostMirror {
    pins: Vec<Pin>,
}
struct Directory(*mut libc::DIR);
impl Drop for Directory {
    fn drop(&mut self) {
        unsafe {
            libc::closedir(self.0);
        }
    }
}
pub(super) fn stat(fd: BorrowedFd<'_>) -> io::Result<libc::stat> {
    let mut value = MaybeUninit::zeroed();
    if unsafe { libc::fstat(fd.as_raw_fd(), value.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { value.assume_init() })
}
fn same(a: &libc::stat, b: &libc::stat) -> bool {
    a.st_dev == b.st_dev
        && a.st_ino == b.st_ino
        && a.st_mode == b.st_mode
        && a.st_mtime == b.st_mtime
        && a.st_mtime_nsec == b.st_mtime_nsec
        && a.st_ctime == b.st_ctime
        && a.st_ctime_nsec == b.st_ctime_nsec
}

pub(super) fn same_image(a: &libc::stat, b: &libc::stat) -> bool {
    same(a, b) && a.st_uid == b.st_uid && a.st_gid == b.st_gid && a.st_size == b.st_size
}
impl HostMirror {
    pub(super) fn collect(
        resources: &Arc<RepositoryRootResources>,
        stop: &AtomicBool,
        scope: &SourceServiceScope,
        mode: wire::RunMode,
    ) -> Result<(Self, Vec<wire::MirrorEntry>), PhysicalRootError> {
        let raw = unsafe {
            libc::open(
                c"/".as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if raw < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let root = unsafe { File::from_raw_fd(raw) };
        let before = stat(root.as_fd())?;
        let duplicate = unsafe { libc::fcntl(raw, libc::F_DUPFD_CLOEXEC, 3) };
        if duplicate < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let directory = unsafe { libc::fdopendir(duplicate) };
        if directory.is_null() {
            unsafe {
                libc::close(duplicate);
            }
            return Err(io::Error::last_os_error().into());
        }
        let directory = Directory(directory);
        let mut rows = Vec::new();
        rows.try_reserve_exact(wire::MAX_MIRRORS)
            .map_err(|_| PhysicalRootError::Resource)?;
        let mut text = 0usize;
        let mut seen = 0usize;
        loop {
            if stop.load(Ordering::Acquire) {
                return Err(PhysicalRootError::Inactive);
            }
            scope.check()?;
            unsafe {
                *libc::__errno_location() = 0;
            }
            let entry = unsafe { libc::readdir(directory.0) };
            if entry.is_null() {
                let errno = unsafe { *libc::__errno_location() };
                if errno == libc::EINTR {
                    continue;
                }
                if errno != 0 {
                    return Err(io::Error::from_raw_os_error(errno).into());
                }
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            seen += 1;
            if seen > wire::MAX_MIRRORS {
                return Err(PhysicalRootError::Resource);
            }
            if [
                b"proc".as_slice(),
                b"dev",
                b"tmp",
                &wire::RESERVED_PREFIX.as_bytes()[1..],
            ]
            .contains(&name)
                || mode
                    .selected_root()
                    .is_some_and(|root| name == &root.as_bytes()[1..])
            {
                continue;
            }
            if name.is_empty() || name.len() > 255 || name.contains(&b'/') {
                return Err(failure("invalid Host mirror name"));
            }
            text = text
                .checked_add(name.len())
                .filter(|n| *n <= wire::MAX_MIRROR_TEXT)
                .ok_or(PhysicalRootError::Resource)?;
            let name = CString::new(name).map_err(|_| failure("invalid Host mirror name"))?;
            let credit = resources.reserve(std::mem::size_of::<Pin>(), 1, 0)?;
            let raw = unsafe {
                libc::openat(
                    root.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if raw < 0 {
                return Err(io::Error::last_os_error().into());
            }
            let pin = Pin {
                file: unsafe { File::from_raw_fd(raw) },
                _credit: credit,
            };
            let frame = stat(pin.file.as_fd())?;
            let kind = frame.st_mode & libc::S_IFMT;
            if !matches!(kind, libc::S_IFDIR | libc::S_IFREG | libc::S_IFLNK) {
                return Err(failure("unsupported Host mirror node"));
            }
            let link = if kind == libc::S_IFLNK {
                let mut scratch = [0u8; wire::MAX_MIRROR_LINK_BYTES + 1];
                let n = unsafe {
                    libc::readlinkat(
                        raw,
                        c"".as_ptr(),
                        scratch.as_mut_ptr().cast(),
                        scratch.len(),
                    )
                };
                if n < 0 {
                    return Err(io::Error::last_os_error().into());
                }
                if n as usize >= scratch.len() {
                    return Err(PhysicalRootError::Resource);
                }
                text = text
                    .checked_add(n as usize)
                    .filter(|n| *n <= wire::MAX_MIRROR_TEXT)
                    .ok_or(PhysicalRootError::Resource)?;
                Some(
                    CString::new(&scratch[..n as usize])
                        .map_err(|_| failure("invalid Host link"))?,
                )
            } else {
                None
            };
            let mut named = MaybeUninit::zeroed();
            if unsafe {
                libc::fstatat(
                    root.as_raw_fd(),
                    name.as_ptr(),
                    named.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } != 0
            {
                return Err(io::Error::last_os_error().into());
            }
            if !same(&frame, &unsafe { named.assume_init() })
                || !same(&frame, &stat(pin.file.as_fd())?)
            {
                return Err(failure("unstable Host mirror"));
            }
            let (source, pin) = if let Some(link) = link {
                drop(pin);
                (wire::MirrorSource::Symlink(link), None)
            } else {
                let source = wire::MirrorSource::Bind {
                    fd: 0,
                    device: frame.st_dev as u64,
                    inode: frame.st_ino as u64,
                    mode: frame.st_mode,
                };
                (source, Some(pin))
            };
            rows.push(Row {
                row: wire::MirrorEntry { name, source },
                pin,
            });
        }
        if !same(&before, &stat(root.as_fd())?) {
            return Err(failure("unstable Host root"));
        }
        rows.sort_unstable_by(|a, b| a.row.name.as_bytes().cmp(b.row.name.as_bytes()));
        let mut pins = Vec::new();
        let mut mirrors = Vec::new();
        pins.try_reserve_exact(rows.iter().filter(|row| row.pin.is_some()).count())
            .map_err(|_| PhysicalRootError::Resource)?;
        mirrors
            .try_reserve_exact(rows.len())
            .map_err(|_| PhysicalRootError::Resource)?;
        for mut row in rows {
            if mirrors
                .last()
                .is_some_and(|last: &wire::MirrorEntry| last.name == row.row.name)
            {
                return Err(failure("duplicate Host mirror"));
            }
            if let wire::MirrorSource::Bind { fd, .. } = &mut row.row.source {
                *fd = wire::FIRST_MIRROR_FD + pins.len() as i32;
            }
            mirrors.push(row.row);
            pins.extend(row.pin);
        }
        Ok((Self { pins }, mirrors))
    }
}

pub(super) fn nonblocking(fd: BorrowedFd<'_>) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    if flags < 0
        || unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn pipe() -> io::Result<(File, File)> {
    let mut raw = [-1; 2];
    if unsafe { libc::pipe2(raw.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { (File::from_raw_fd(raw[0]), File::from_raw_fd(raw[1])) })
}
pub(super) fn socket() -> io::Result<(File, File)> {
    let mut raw = [-1; 2];
    if unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
            0,
            raw.as_mut_ptr(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { (File::from_raw_fd(raw[0]), File::from_raw_fd(raw[1])) })
}
fn code(value: i32) -> io::Result<()> {
    if value == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(value))
    }
}
pub(super) type CloseFrom = unsafe extern "C" fn(*mut libc::posix_spawn_file_actions_t, i32) -> i32;
pub(super) fn resolve_closefrom() -> io::Result<CloseFrom> {
    closefrom_with(|name| unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) })
}

pub(super) fn closefrom_with(resolve: impl FnOnce(&CStr) -> *mut c_void) -> io::Result<CloseFrom> {
    let address = resolve(c"posix_spawn_file_actions_addclosefrom_np");
    if address.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "native closefrom spawn action unavailable",
        ));
    }
    Ok(unsafe { std::mem::transmute::<*mut c_void, CloseFrom>(address) })
}
struct Actions(libc::posix_spawn_file_actions_t);
impl Actions {
    fn new() -> io::Result<Self> {
        let mut value = MaybeUninit::uninit();
        code(unsafe { libc::posix_spawn_file_actions_init(value.as_mut_ptr()) })?;
        Ok(Self(unsafe { value.assume_init() }))
    }
    fn ptr(&mut self) -> *mut libc::posix_spawn_file_actions_t {
        &mut self.0
    }
}
impl Drop for Actions {
    fn drop(&mut self) {
        unsafe {
            libc::posix_spawn_file_actions_destroy(self.ptr());
        }
    }
}

fn add_spawn_sources<'a>(
    actions: &mut Actions,
    sources: impl IntoIterator<Item = (BorrowedFd<'a>, i32)>,
    minimum: i32,
) -> Result<(), PhysicalRootError> {
    const TARGET_SLOTS: usize = wire::FIRST_MIRROR_FD as usize + wire::MAX_MIRRORS + 3;
    const STDIN: usize = libc::STDIN_FILENO as usize;
    let mut pending = [None; TARGET_SLOTS];
    let pending = pending
        .get_mut(..minimum as usize)
        .ok_or_else(|| failure("invalid spawn closefrom boundary"))?;
    let mut reads = [0u16; TARGET_SLOTS];
    let reads = &mut reads[..pending.len()];
    let mut copy = |source: usize, target: usize| {
        code(unsafe {
            libc::posix_spawn_file_actions_adddup2(actions.ptr(), source as i32, target as i32)
        })
    };
    for (source, target) in sources {
        let target = target as usize;
        let slot = pending
            .get_mut(target)
            .filter(|_| target != STDIN)
            .ok_or_else(|| failure("invalid spawn descriptor target"))?;
        if slot.replace(source).is_some() {
            return Err(failure("duplicate spawn descriptor target"));
        }
        let source = source.as_raw_fd() as usize;
        if source != target
            && let Some(count) = reads.get_mut(source)
        {
            *count += 1;
        }
    }

    // Move into a target once its original descriptor has no remaining
    // readers. The last reader discovers the next available target in a chain.
    for start in 0..pending.len() {
        let mut target = start;
        while target < pending.len()
            && reads[target] == 0
            && let Some(source) = pending[target].take()
        {
            let source = source.as_raw_fd() as usize;
            // The same-FD spawn action clears CLOEXEC for an in-place input.
            copy(source, target)?;
            if source == target {
                break;
            }
            if let Some(count) = reads.get_mut(source) {
                *count -= 1;
            }
            target = source;
        }
    }

    // Every remaining target has one pending reader and is in a cycle.
    // All reads of the original stdin are complete. Use the prepaid child
    // stdin slot for each rotation and install /dev/null before exec.
    for first in 0..pending.len() {
        if pending[first].is_none() {
            continue;
        }
        copy(first, STDIN)?;
        let mut target = first;
        loop {
            let source = pending
                .get_mut(target)
                .and_then(Option::take)
                .ok_or_else(|| failure("incomplete spawn descriptor cycle"))?
                .as_raw_fd() as usize;
            if source == first {
                copy(STDIN, target)?;
                break;
            }
            copy(source, target)?;
            target = source;
        }
    }
    code(unsafe {
        libc::posix_spawn_file_actions_addopen(
            actions.ptr(),
            libc::STDIN_FILENO,
            c"/dev/null".as_ptr(),
            libc::O_RDONLY,
            0,
        )
    })?;
    Ok(())
}

struct Attributes(libc::posix_spawnattr_t);
impl Attributes {
    fn new() -> io::Result<Self> {
        let mut value = MaybeUninit::uninit();
        code(unsafe { libc::posix_spawnattr_init(value.as_mut_ptr()) })?;
        Ok(Self(unsafe { value.assume_init() }))
    }
    fn ptr(&mut self) -> *mut libc::posix_spawnattr_t {
        &mut self.0
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe {
            libc::posix_spawnattr_destroy(self.ptr());
        }
    }
}

pub(super) struct Spawned {
    pub pid: libc::pid_t,
    pub control: File,
    pub stdout: File,
    pub stderr: File,
    pub status: File,
}
pub(super) fn launch(
    platform: &ProcessPlatform,
    plan: &RunPlan,
    mirror: &HostMirror,
    namespace: Option<BorrowedFd<'_>>,
    resources: &Arc<RepositoryRootResources>,
) -> Result<Spawned, PhysicalRootError> {
    let display = Path::new(OsStr::from_bytes(plan.display.as_bytes()));
    #[cfg(any(test, feature = "repository-workspace-test-support"))]
    let fixture;
    let (bwrap_image, helper_image, closefrom) = match &platform.images {
        ProcessImages::Installed(images) => images.launch_images(display)?,
        #[cfg(any(test, feature = "repository-workspace-test-support"))]
        ProcessImages::Fixture { bwrap, helper } => {
            let closefrom = resolve_closefrom()?;
            fixture = (
                pin_image(bwrap, display, false, false)?,
                pin_image(helper, display, false, false)?,
            );
            (fixture.0.as_fd(), fixture.1.as_fd(), closefrom)
        }
    };
    if mirror.pins.len() != plan.mirror_bind_count() {
        return Err(failure("Host mirror pins do not match the spawn plan"));
    }
    let bwrap_fd = wire::FIRST_MIRROR_FD + mirror.pins.len() as i32;
    let argv = arguments(platform, plan, namespace.is_some(), bwrap_fd)?;
    let pointers: Vec<*mut libc::c_char> = argv
        .iter()
        .map(|v| v.as_ptr().cast_mut())
        .chain(std::iter::once(ptr::null_mut()))
        .collect();
    let environment = [ptr::null_mut()];
    let plan_file = plan.sealed_file()?;
    let (stdout, stdout_write) = pipe()?;
    let (stderr, stderr_write) = pipe()?;
    let (control, child_control) = socket()?;
    let (status, status_write) = pipe()?;
    nonblocking(stdout.as_fd())?;
    nonblocking(stderr.as_fd())?;
    nonblocking(control.as_fd())?;
    nonblocking(status.as_fd())?;
    let minimum = bwrap_fd + 3;
    let sources = [
        (stdout_write.as_fd(), 1),
        (stderr_write.as_fd(), 2),
        (child_control.as_fd(), 3),
        (plan_file.as_fd(), 4),
    ]
    .into_iter()
    .chain(namespace.map(|fd| (fd, 5)))
    .chain(
        mirror
            .pins
            .iter()
            .zip(wire::FIRST_MIRROR_FD..bwrap_fd)
            .map(|(pin, target)| (pin.file.as_fd(), target)),
    )
    .chain([
        (bwrap_image, bwrap_fd),
        (helper_image, bwrap_fd + 1),
        (status_write.as_fd(), bwrap_fd + 2),
    ]);
    let _scratch = resources.reserve(4096, 0, 0)?;
    let mut actions = Actions::new()?;
    add_spawn_sources(&mut actions, sources, minimum)?;
    if namespace.is_none() {
        code(unsafe {
            libc::posix_spawn_file_actions_addopen(
                actions.ptr(),
                5,
                c"/dev/null".as_ptr(),
                libc::O_RDONLY,
                0,
            )
        })?;
    }
    code(unsafe { closefrom(actions.ptr(), minimum) })?;
    let mut attrs = Attributes::new()?;
    code(unsafe { libc::posix_spawnattr_setflags(attrs.ptr(), libc::POSIX_SPAWN_SETSID) })?;
    let mut pid = 0;
    let executable = CString::new(format!("/proc/self/fd/{bwrap_fd}"))
        .map_err(|_| failure("invalid pinned executable"))?;
    code(unsafe {
        libc::posix_spawn(
            &mut pid,
            executable.as_ptr(),
            actions.ptr(),
            attrs.ptr(),
            pointers.as_ptr(),
            environment.as_ptr(),
        )
    })?;
    if pid <= 0 {
        return Err(failure("invalid native launcher PID"));
    }
    Ok(Spawned {
        pid,
        control,
        stdout,
        stderr,
        status,
    })
}

#[cfg(test)]
#[test]
fn spawn_moves_a_descriptor_cycle_and_preserves_shared_and_in_place_sources() {
    use std::io::Seek;
    use std::io::Write;

    fn input(bytes: &[u8]) -> File {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        file.rewind().unwrap();
        file
    }

    let left = input(b"left\n");
    let right = input(b"right\n");
    let stable = input(b"stable\n");
    let alias = File::open("/dev/null").unwrap();
    let fds = [&left, &right, &stable, &alias].map(AsRawFd::as_raw_fd);
    let [left_fd, right_fd, stable_fd, alias_fd] = fds;
    let minimum = fds.into_iter().max().unwrap() + 1;
    let mut actions = Actions::new().unwrap();
    let sources = [
        (right.as_fd(), left_fd),
        (left.as_fd(), right_fd),
        (stable.as_fd(), stable_fd),
        (left.as_fd(), alias_fd),
    ];
    add_spawn_sources(&mut actions, sources, minimum).unwrap();
    let closefrom = resolve_closefrom().unwrap();
    code(unsafe { closefrom(actions.ptr(), minimum) }).unwrap();

    let shell = c"/bin/sh";
    let command = c"
        [ /proc/self/fd/0 -ef /dev/null ] &&
        [ /proc/self/fd/\"$2\" -ef /proc/self/fd/\"$4\" ] &&
        IFS= read -r left </proc/self/fd/\"$1\" && [ \"$left\" = right ] &&
        IFS= read -r right </proc/self/fd/\"$2\" && [ \"$right\" = left ] &&
        IFS= read -r stable </proc/self/fd/\"$3\" && [ \"$stable\" = stable ]";
    let [left_arg, right_arg, stable_arg, alias_arg] =
        fds.map(|fd| CString::new(fd.to_string()).unwrap());
    let argv = [
        shell.as_ptr().cast_mut(),
        c"-c".as_ptr().cast_mut(),
        command.as_ptr().cast_mut(),
        c"sh".as_ptr().cast_mut(),
        left_arg.as_ptr().cast_mut(),
        right_arg.as_ptr().cast_mut(),
        stable_arg.as_ptr().cast_mut(),
        alias_arg.as_ptr().cast_mut(),
        ptr::null_mut(),
    ];
    let environment = [ptr::null_mut()];
    let mut pid = 0;
    code(unsafe {
        libc::posix_spawn(
            &mut pid,
            shell.as_ptr(),
            actions.ptr(),
            ptr::null(),
            argv.as_ptr(),
            environment.as_ptr(),
        )
    })
    .unwrap();
    let mut status = 0;
    loop {
        let result = unsafe { libc::waitpid(pid, &mut status, 0) };
        if result == pid {
            break;
        }
        assert_eq!(
            io::Error::last_os_error().kind(),
            io::ErrorKind::Interrupted
        );
    }
    assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
}

#[cfg(any(test, feature = "repository-workspace-test-support"))]
fn pin_image(path: &Path, display: &Path, root_owned: bool, current: bool) -> io::Result<File> {
    use std::os::unix::fs::MetadataExt;
    if !path.is_absolute() || path.starts_with(display) {
        return Err(invalid("invalid native setup image"));
    }
    let canonical = path.canonicalize()?;
    let named = canonical.metadata()?;
    if canonical.starts_with(display) || !admitted_image_mode(named.mode(), named.uid(), root_owned)
    {
        return Err(invalid("untrusted native setup image"));
    }
    let source = if current {
        c"/proc/self/exe".to_owned()
    } else {
        CString::new(canonical.as_os_str().as_bytes())
            .map_err(|_| invalid("invalid trusted image"))?
    };
    // Only the kernel's live executable reference needs to follow a link. A
    // concurrent replacement with a FIFO must not block trusted setup.
    let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK;
    let flags = if current {
        flags
    } else {
        flags | libc::O_NOFOLLOW
    };
    let raw = unsafe { libc::open(source.as_ptr(), flags) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(raw) };
    let actual = stat(file.as_fd())?;
    if actual.st_dev as u64 != named.dev()
        || actual.st_ino as u64 != named.ino()
        || actual.st_mode != named.mode()
        || actual.st_uid != named.uid()
        || actual.st_ctime != named.ctime()
        || actual.st_ctime_nsec != named.ctime_nsec()
    {
        return Err(invalid("trusted image identity changed"));
    }
    check_image_contents(&file)?;
    Ok(file)
}

pub(super) fn check_image_contents(file: &File) -> io::Result<()> {
    require_no_file_capabilities(file.as_fd())?;
    use std::os::unix::fs::FileExt;
    let mut magic = [0u8; 4];
    file.read_exact_at(&mut magic, 0)?;
    if magic != *b"\x7fELF" {
        return Err(invalid("trusted setup image is not ELF"));
    }
    Ok(())
}

pub(super) fn admitted_image_mode(mode: libc::mode_t, uid: libc::uid_t, root_owned: bool) -> bool {
    mode & libc::S_IFMT == libc::S_IFREG
        && mode & 0o111 != 0
        && mode & (libc::S_ISUID | libc::S_ISGID | 0o022) == 0
        && (uid == 0 || (!root_owned && uid == unsafe { libc::geteuid() }))
}

fn require_no_file_capabilities(fd: BorrowedFd<'_>) -> io::Result<()> {
    let size = unsafe {
        libc::fgetxattr(
            fd.as_raw_fd(),
            c"security.capability".as_ptr(),
            ptr::null_mut(),
            0,
        )
    };
    if size >= 0 {
        return Err(invalid("native setup image has file capabilities"));
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENODATA | libc::EOPNOTSUPP) => Ok(()),
        _ => Err(error),
    }
}
fn arguments(
    platform: &ProcessPlatform,
    plan: &RunPlan,
    namespace: bool,
    bwrap_fd: i32,
) -> io::Result<Vec<CString>> {
    let mut args = Vec::new();
    args.try_reserve_exact(64 + plan.mirrors.len() * 3)
        .map_err(|_| invalid("native argv allocation"))?;
    let mut add = |value: &[u8]| -> io::Result<()> {
        args.push(CString::new(value).map_err(|_| invalid("invalid native setup argument"))?);
        Ok(())
    };
    add(platform.launcher_path().as_os_str().as_bytes())?;
    if namespace {
        add(b"--userns")?;
        add(b"5")?;
    } else {
        add(b"--unshare-user")?;
    }
    for arg in [
        "--unshare-pid",
        "--as-pid-1",
        "--unshare-net",
        "--unshare-ipc",
        "--unshare-uts",
        "--die-with-parent",
        "--new-session",
        "--uid",
        "0",
        "--gid",
        "0",
        "--clearenv",
        "--cap-drop",
        "ALL",
        "--cap-add",
        "CAP_SYS_ADMIN",
        "--cap-add",
        "CAP_SETPCAP",
        "--size",
        "1048576",
        "--tmpfs",
        "/",
    ] {
        add(arg.as_bytes())?;
    }
    if plan.mode == RunMode::ComposeArchiveOverlay {
        // OverlayFS stashes the mounting credentials for access to its own
        // mode-000 work directory. This private no-payload setup is the only
        // mode that receives the capability.
        add(b"--cap-add")?;
        add(b"CAP_DAC_OVERRIDE")?;
    }
    for row in &plan.mirrors {
        let mut target = Vec::with_capacity(1 + row.name.as_bytes().len());
        target.push(b'/');
        target.extend_from_slice(row.name.as_bytes());
        match &row.source {
            wire::MirrorSource::Bind { fd, .. } => {
                let source = format!("/proc/self/fd/{fd}");
                add(b"--ro-bind")?;
                add(source.as_bytes())?;
            }
            wire::MirrorSource::Symlink(target) => {
                add(b"--symlink")?;
                add(target.as_bytes())?;
            }
        }
        add(&target)?;
    }
    let tmp_bytes = plan.mode.temporary_tmpfs_quota().0.to_string();
    for arg in [
        "--proc",
        "/proc",
        "--size",
        "4096",
        "--tmpfs",
        "/dev",
        "--dev-bind",
        "/dev/null",
        "/dev/null",
        "--dev-bind",
        "/dev/zero",
        "/dev/zero",
        "--dev-bind",
        "/dev/random",
        "/dev/random",
        "--dev-bind",
        "/dev/urandom",
        "/dev/urandom",
        "--size",
        tmp_bytes.as_str(),
        "--tmpfs",
        "/tmp",
        "--size",
        "1048576",
        "--tmpfs",
        wire::RESERVED_PREFIX,
        "--chdir",
        "/",
    ] {
        add(arg.as_bytes())?;
    }
    add(b"--json-status-fd")?;
    let status_fd = (bwrap_fd + 2).to_string();
    add(status_fd.as_bytes())?;
    add(b"--")?;
    let helper = format!("/proc/self/fd/{}", bwrap_fd + 1);
    add(helper.as_bytes())?;
    add(wire::HELPER_ARGUMENT.as_bytes())?;
    Ok(args)
}

#[cfg(test)]
mod image_tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn setup_image_modes_require_the_right_owner_and_no_elevated_bits() {
        let executable = libc::S_IFREG | 0o755;
        assert!(admitted_image_mode(executable, 0, true));
        assert!(!admitted_image_mode(executable, 1, true));
        assert!(admitted_image_mode(
            executable,
            unsafe { libc::geteuid() },
            false
        ));
        for mode in [
            executable | libc::S_ISUID,
            executable | libc::S_ISGID,
            executable | 0o020,
            executable | 0o002,
            libc::S_IFREG | 0o644,
            libc::S_IFIFO | 0o755,
        ] {
            assert!(!admitted_image_mode(mode, 0, true), "{mode:o}");
        }
    }

    #[test]
    fn pinned_image_checks_the_opened_executable_and_excludes_display_roots() {
        let directory = tempfile::tempdir().unwrap();
        let display = directory.path().join("display");
        let named = directory.path().join("named");
        let current = std::env::current_exe().unwrap();
        pin_image(&current, &display, false, true).unwrap();
        pin_image(&current, &display, false, false).unwrap();

        std::fs::write(&named, b"not an ELF image").unwrap();
        std::fs::set_permissions(&named, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            pin_image(&named, &display, false, false)
                .unwrap_err()
                .to_string(),
            "trusted setup image is not ELF"
        );
        assert_eq!(
            pin_image(&named, &display, false, true)
                .unwrap_err()
                .to_string(),
            "trusted image identity changed"
        );
        assert_eq!(
            pin_image(&named, directory.path(), false, false)
                .unwrap_err()
                .to_string(),
            "invalid native setup image"
        );
    }
}
