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
impl Pin {
    fn acquire(
        resources: &Arc<RepositoryRootResources>,
        open: impl FnOnce() -> io::Result<File>,
    ) -> Result<Self, PhysicalRootError> {
        // Only an FD is acquired here. The existing worker control covers
        // the inline local; collection and spawn pay their owning tables.
        let credit = resources.reserve(0, 1, 0)?;
        Ok(Self {
            file: open()?,
            _credit: credit,
        })
    }
}

pub(super) struct HostMirror {
    pins: Vec<Pin>,
}
impl HostMirror {
    pub(super) fn pin_capacity(&self) -> usize {
        self.pins.capacity()
    }
}
pub(super) const MIRROR_PIN_BYTES: usize = size_of::<Pin>();
// Keep the preexisting floor, including for whole-plan launch modes.
pub(super) const SPAWN_ACTION_BYTES: usize = 4096;
// The tightened quote uses the installed GNU spawn backend on x86_64.
// Other libc targets keep the existing closed collection and plan allowance.
pub(super) const SPARSE_METADATA_SUPPORTED: bool = cfg!(target_env = "gnu");
const GLIBC_ACTION_ROW_ALLOWANCE: usize = 64;
const GLIBC_ACTION_GROWTH: usize = 8;
const FIXED_ARG_SLOTS: usize = 64;
const MIRROR_ARG_SLOTS: usize = 3;
const FD_ARGUMENT_PREFIX: &[u8] = b"/proc/self/fd/";
const FD_ARGUMENT_BYTES: usize = FD_ARGUMENT_PREFIX.len() + 3;
const _: () = assert!(wire::FIRST_MIRROR_FD as usize + wire::MAX_MIRRORS + 2 < 1000);
// Each final column can keep its old allocation during growth. Strings
// retain one NUL per item. The worker stack covers getdents and readlink
// buffers, and pins keep their descriptor credits.
pub(super) const MIRROR_COLLECTION_BYTES: usize = wire::MAX_MIRROR_TEXT
    + wire::MAX_MIRRORS
        * (2 + 2 * (size_of::<Pin>() + size_of::<wire::MirrorEntry>()));

fn exact_table<T>(count: usize) -> Result<Vec<T>, PhysicalRootError> {
    let mut table = Vec::new();
    table
        .try_reserve_exact(count)
        .map_err(|_| PhysicalRootError::Resource)?;
    if table.capacity() != count {
        return Err(PhysicalRootError::Resource);
    }
    Ok(table)
}

pub(super) struct ClosedMetadataPlanBytes {
    pub(super) launch: usize,
    pub(super) after_hello: usize,
}

pub(super) fn closed_metadata_plan_bytes(
    paths: [&[u8]; 3],
    rows: &Vec<wire::MirrorEntry>,
    pin_capacity: usize,
    views: &[wire::ViewEntry],
    launcher: &Path,
) -> Option<ClosedMetadataPlanBytes> {
    let wire = wire::closed_plan_wire_len(paths, rows, views)?;
    let binds = rows
        .iter()
        .filter(|row| matches!(&row.source, wire::MirrorSource::Bind { .. }))
        .count();
    if !(binds..=wire::MAX_MIRRORS).contains(&pin_capacity)
        || rows.capacity() > wire::MAX_MIRRORS
    {
        return None;
    }
    // Cover both plans, their owning text, codec buffers and variable
    // spawn text. Keep the full wire-size allowance across HELLO.
    let strings = wire.checked_mul(4)?;
    let mirrors = (rows.capacity() + rows.len()).checked_mul(size_of::<wire::MirrorEntry>())?;
    let views = views.len().checked_mul(2 * size_of::<wire::ViewEntry>())?;
    let after_hello = strings.checked_add(mirrors)?.checked_add(views)?;
    let bind_storage = pin_capacity
        .checked_mul(MIRROR_PIN_BYTES)?
        .checked_add(binds.checked_mul(FD_ARGUMENT_BYTES + 1)?)?;
    // The parent's argv objects and pointer array retire after spawning.
    let mirror_argv = rows.len().checked_mul(
        MIRROR_ARG_SLOTS * (size_of::<CString>() + size_of::<*mut libc::c_char>())
            + c"--symlink".to_bytes_with_nul().len()
            + 1,
    )?;
    let fixed_argv = FIXED_ARG_SLOTS * size_of::<CString>()
        + (FIXED_ARG_SLOTS + 1) * size_of::<*mut libc::c_char>();
    // Other fixed short setup strings remain on the existing process
    // control allowance. Test platforms can have longer launcher paths.
    let launch = after_hello
        .checked_add(bind_storage)?
        .checked_add(mirror_argv)?
        .checked_add(fixed_argv)?
        .checked_add(launcher.as_os_str().as_bytes().len().checked_add(1)?)?
        .checked_next_multiple_of(4096)?;
    Some(ClosedMetadataPlanBytes { launch, after_hello })
}

struct MirrorRows<'a> {
    rows: Vec<wire::MirrorEntry>,
    pins: Vec<Pin>,
    resources: &'a Arc<RepositoryRootResources>,
    // The Driver owns this credit before, during and after collection,
    // including every failure while this borrowed staging table drops.
    credit: Option<&'a mut resources::ResourceCredit>,
}

impl<'a> MirrorRows<'a> {
    fn new(
        resources: &'a Arc<RepositoryRootResources>,
        credit: Option<&'a mut resources::ResourceCredit>,
    ) -> Self {
        Self {
            rows: Vec::new(),
            pins: Vec::new(),
            resources,
            credit,
        }
    }

    fn admit(&mut self, bytes: usize) -> Result<(), PhysicalRootError> {
        if let Some(credit) = &mut self.credit {
            grow_metadata_credit(self.resources, credit, bytes)?;
        }
        Ok(())
    }

    fn copy(&mut self, text: &CStr) -> Result<CString, PhysicalRootError> {
        if self.credit.is_none() {
            return Ok(text.to_owned());
        }
        self.admit(text.to_bytes_with_nul().len())?;
        wire::exact_cstring(text.to_bytes()).map_err(Into::into)
    }

    fn push(&mut self, mut row: wire::MirrorEntry, pin: Option<Pin>) -> Result<(), PhysicalRootError> {
        reserve_mirror_slot(&mut self.rows, self.resources, self.credit.as_deref_mut())?;
        match (&mut row.source, pin) {
            (wire::MirrorSource::Bind { fd, .. }, Some(pin)) => {
                reserve_mirror_slot(&mut self.pins, self.resources, self.credit.as_deref_mut())?;
                *fd = wire::FIRST_MIRROR_FD + self.pins.len() as i32;
                self.pins.push(pin);
            }
            (wire::MirrorSource::Symlink(_), None) => {}
            _ => return Err(failure("Host mirror row has inconsistent pin custody")),
        }
        self.rows.push(row);
        Ok(())
    }

    fn finish(mut self) -> Result<(HostMirror, Vec<wire::MirrorEntry>), PhysicalRootError> {
        self.rows
            .sort_unstable_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
        if self.rows.windows(2).any(|rows| rows[0].name == rows[1].name) {
            return Err(failure("duplicate Host mirror"));
        }
        // Bind rows record the original pin position. The permutation keeps
        // inherited descriptors in the sorted wire order without a copy.
        const _: () = assert!(wire::MAX_MIRRORS < u8::MAX as usize);
        let mut order = [0u8; wire::MAX_MIRRORS];
        let mut next = 0u8;
        for row in &mut self.rows {
            if let wire::MirrorSource::Bind { fd, .. } = &mut row.source {
                order[(*fd - wire::FIRST_MIRROR_FD) as usize] = next;
                *fd = wire::FIRST_MIRROR_FD + i32::from(next);
                next += 1;
            }
        }
        for index in 0..self.pins.len() {
            while usize::from(order[index]) != index {
                let target = usize::from(order[index]);
                self.pins.swap(index, target);
                order.swap(index, target);
            }
        }
        Ok((HostMirror { pins: self.pins }, self.rows))
    }
}

fn reserve_mirror_slot<T>(
    rows: &mut Vec<T>,
    resources: &Arc<RepositoryRootResources>,
    mut credit: Option<&mut resources::ResourceCredit>,
) -> Result<(), PhysicalRootError> {
    let old = rows.capacity();
    if rows.len() < old {
        return Ok(());
    }
    // Modest geometric growth limits both spare entries and the peak
    // while this column's previous allocation is still live.
    let capacity = (old + (old / 2).max(1)).min(wire::MAX_MIRRORS);
    if capacity <= old {
        return Err(PhysicalRootError::Resource);
    }
    if let Some(credit) = &mut credit {
        grow_metadata_credit(resources, credit, capacity * size_of::<T>())?;
    }
    rows.try_reserve_exact(capacity - old).map_err(|_| PhysicalRootError::Resource)?;
    if rows.capacity() != capacity {
        return Err(PhysicalRootError::Resource);
    }
    if let Some(credit) = credit {
        let retained = credit
            .bytes
            .charged_bytes()
            .checked_sub(old * size_of::<T>())
            .ok_or(PhysicalRootError::Resource)?;
        credit.shrink_retained_to(retained)?;
    }
    Ok(())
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
        credit: Option<&mut resources::ResourceCredit>,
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
        let mut rows = MirrorRows::new(resources, credit);
        let mut text = 0usize;
        let mut seen = 0usize;
        let active = || {
            if stop.load(Ordering::Acquire) {
                return Err(PhysicalRootError::Inactive);
            }
            scope.check()?;
            Ok(())
        };
        let visit = |entry: &CStr| {
            active()?;
            let name = entry.to_bytes();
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
                return Ok(());
            }
            if name.is_empty() || name.len() > 255 || name.contains(&b'/') {
                return Err(failure("invalid Host mirror name"));
            }
            text = text
                .checked_add(name.len())
                .filter(|n| *n <= wire::MAX_MIRROR_TEXT)
                .ok_or(PhysicalRootError::Resource)?;
            let pin = Pin::acquire(resources, || {
                let raw = unsafe {
                    libc::openat(
                        root.as_raw_fd(),
                        entry.as_ptr(),
                        libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    )
                };
                if raw < 0 {
                    return Err(io::Error::last_os_error());
                }
                // Successful openat transfers ownership of this FD.
                Ok(unsafe { File::from_raw_fd(raw) })
            })?;
            let raw = pin.file.as_raw_fd();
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
                let link = CStr::from_bytes_with_nul(&scratch[..=n as usize])
                    .map_err(|_| failure("invalid Host link"))?;
                Some(rows.copy(link)?)
            } else {
                None
            };
            let mut named = MaybeUninit::zeroed();
            if unsafe {
                libc::fstatat(
                    root.as_raw_fd(),
                    entry.as_ptr(),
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
            let name = rows.copy(entry)?;
            rows.push(wire::MirrorEntry { name, source }, pin)
        };
        // This FD was just opened and no other owner uses its directory
        // cursor. Relative stat and pin acquisition do not change it.
        super::super::super::repository_root_io::visit_open_directory(&root, &active, true, visit)?;
        if !same(&before, &stat(root.as_fd())?) {
            return Err(failure("unstable Host root"));
        }
        rows.finish()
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

fn spawn_action_bytes(
    descriptor_targets: usize,
    open_namespace: bool,
) -> Result<usize, PhysicalRootError> {
    if descriptor_targets > wire::FIRST_MIRROR_FD as usize + wire::MAX_MIRRORS + 2 {
        return Err(PhysicalRootError::Resource);
    }
    // One dup2 per target, including in-place entries. Each disjoint cycle
    // needs one extra dup2 through stdin and consumes at least two targets.
    let copies = descriptor_targets + descriptor_targets / 2;
    // add_spawn_sources always resets stdin. Launch can also open fd 5.
    // closefrom occupies one final action, with no copied path.
    let opens = 1 + usize::from(open_namespace);
    let actions = copies + opens + 1;

    // The verified x86_64 GNU spawn implementation adds eight action
    // rows per realloc. Allow 64 bytes per slot, twice the observed
    // native row size, without depending on its private layout. Cover
    // both arrays during growth and each copied /dev/null path.
    let capacity = actions.next_multiple_of(GLIBC_ACTION_GROWTH);
    let previous = capacity - GLIBC_ACTION_GROWTH;
    let table = (capacity + previous) * GLIBC_ACTION_ROW_ALLOWANCE;
    let paths = opens * c"/dev/null".to_bytes_with_nul().len();
    Ok(SPAWN_ACTION_BYTES.max(table + paths))
}

pub(super) struct Spawned {
    pub pid: libc::pid_t,
    pub control: File,
    pub stdout: File,
    pub stderr: File,
    pub status: File,
    pub selected_image: Option<libc::stat>,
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
    let selected_image = plan
        .mode
        .selected_execution()
        .then(|| stat(helper_image))
        .transpose()?;
    if mirror.pins.len() != plan.mirror_bind_count() {
        return Err(failure("Host mirror pins do not match the spawn plan"));
    }
    let bwrap_fd = wire::FIRST_MIRROR_FD + mirror.pins.len() as i32;
    let argv = arguments(platform, plan, namespace.is_some(), bwrap_fd)?;
    let items = argv
        .iter()
        .map(|v| v.as_ptr().cast_mut())
        .chain(std::iter::once(ptr::null_mut()));
    let pointers = if plan.mode.closed_plan() {
        let mut pointers = exact_table(argv.len() + 1)?;
        pointers.extend(items);
        pointers
    } else {
        items.collect::<Vec<_>>()
    };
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
    let channels = [
        (stdout_write.as_fd(), 1),
        (stderr_write.as_fd(), 2),
        (child_control.as_fd(), 3),
        (plan_file.as_fd(), 4),
    ];
    let images = [
        (bwrap_image, bwrap_fd),
        (helper_image, bwrap_fd + 1),
        (status_write.as_fd(), bwrap_fd + 2),
    ];
    let scratch = if plan.mode.closed_plan() && SPARSE_METADATA_SUPPORTED {
        let targets = channels.len() + usize::from(namespace.is_some())
            + mirror.pins.len() + images.len();
        spawn_action_bytes(targets, namespace.is_none())?
    } else {
        SPAWN_ACTION_BYTES
    };
    let sources = channels
        .into_iter()
        .chain(namespace.map(|fd| (fd, 5)))
        .chain(
            mirror
                .pins
                .iter()
                .zip(wire::FIRST_MIRROR_FD..bwrap_fd)
                .map(|(pin, target)| (pin.file.as_fd(), target)),
        )
        .chain(images);
    let _scratch = resources.reserve(scratch, 0, 0)?;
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
        selected_image,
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
fn closed_fd_argument(fd: i32, bytes: &mut [u8; FD_ARGUMENT_BYTES]) -> io::Result<&[u8]> {
    use std::io::Write as _;

    let (prefix, mut digits) = bytes.split_at_mut(FD_ARGUMENT_PREFIX.len());
    prefix.copy_from_slice(FD_ARGUMENT_PREFIX);
    write!(digits, "{fd}")?;
    let len = FD_ARGUMENT_BYTES - digits.len();
    Ok(&bytes[..len])
}

fn arguments(
    platform: &ProcessPlatform,
    plan: &RunPlan,
    namespace: bool,
    bwrap_fd: i32,
) -> io::Result<Vec<CString>> {
    let closed = plan.mode.closed_plan();
    let capacity = FIXED_ARG_SLOTS + plan.mirrors.len() * MIRROR_ARG_SLOTS;
    let mut args = Vec::new();
    args.try_reserve_exact(capacity)
        .map_err(|_| invalid("native argv allocation"))?;
    if closed && args.capacity() != capacity {
        return Err(invalid("native argv allocation"));
    }
    let mut add = |value: &[u8]| -> io::Result<()> {
        if closed && args.len() == capacity {
            return Err(invalid("native argv allocation"));
        }
        let argument = if closed {
            wire::exact_cstring(value)?
        } else {
            CString::new(value).map_err(|_| invalid("invalid native setup argument"))?
        };
        args.push(argument);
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
        let name = row.name.as_bytes();
        let mut closed_target = [0; 256];
        let ordinary_target;
        let target = if closed {
            let target = closed_target
                .get_mut(..1 + name.len())
                .ok_or_else(|| invalid("invalid native mirror name"))?;
            target[0] = b'/';
            target[1..].copy_from_slice(name);
            &*target
        } else {
            let mut bytes = Vec::with_capacity(1 + name.len());
            bytes.push(b'/');
            bytes.extend_from_slice(name);
            ordinary_target = bytes;
            ordinary_target.as_slice()
        };
        match &row.source {
            wire::MirrorSource::Bind { fd, .. } => {
                if closed {
                    let mut source = [0; FD_ARGUMENT_BYTES];
                    add(b"--ro-bind")?;
                    add(closed_fd_argument(*fd, &mut source)?)?;
                } else {
                    let source = format!("/proc/self/fd/{fd}");
                    add(b"--ro-bind")?;
                    add(source.as_bytes())?;
                }
            }
            wire::MirrorSource::Symlink(target) => {
                add(b"--symlink")?;
                add(target.as_bytes())?;
            }
        }
        add(target)?;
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
mod metadata_budget_tests {
    use super::super::tests::small_metadata_mirror_rows;
    use super::*;

    fn platform() -> ProcessPlatform {
        ProcessPlatform::new(ProcessImages::Fixture {
            bwrap: PathBuf::from("/usr/bin/bwrap"),
            helper: PathBuf::from("/proc/self/exe"),
        })
    }

    fn closed_plan(rows: Vec<wire::MirrorEntry>) -> RunPlan {
        let prefix = format!("{}/v1/", wire::RESERVED_PREFIX);
        let display = format!("{prefix}{}", "d".repeat(128 - prefix.len()));
        let workspace = format!("/{}", "w".repeat(52));
        RunPlan {
            mode: RunMode::SealArchiveOverlay,
            display: wire::exact_cstring(display.as_bytes()).unwrap(),
            workspace: wire::exact_cstring(workspace.as_bytes()).unwrap(),
            cwd: wire::exact_cstring(display.as_bytes()).unwrap(),
            argv: Vec::new(),
            env: Vec::new(),
            mirrors: rows,
            views: Vec::new(),
            selected_overlays: Vec::new(),
            selected_interpreters: Vec::new(),
            nonce: [1; 16],
            index: 0,
            timeout_millis: 1_000,
        }
    }

    fn paths(plan: &RunPlan) -> [&[u8]; 3] {
        [plan.display.as_bytes(), plan.workspace.as_bytes(), plan.cwd.as_bytes()]
    }

    #[test]
    fn closed_metadata_quote_covers_real_wire_and_exact_spawn_arrays() {
        let plan = closed_plan(small_metadata_mirror_rows());
        let platform = platform();
        let wire = plan.encode().unwrap();
        assert_eq!(wire.len(), wire::PLAN_FIXED_BYTES + 12 + 128 + 53 + 128 + 466);
        let decoded = RunPlan::decode(&wire).unwrap();
        assert_eq!(decoded.encode().unwrap(), wire);
        let allowance = closed_metadata_plan_bytes(
            paths(&plan), &plan.mirrors, plan.mirror_bind_count(), &plan.views, platform.launcher_path(),
        ).unwrap();
        assert!(allowance.launch <= 32 * 1024);
        assert!(allowance.launch < wire::actual_closed_plan_allowance(paths(&plan), &plan.mirrors, &[]).unwrap());
        let bwrap_fd = wire::FIRST_MIRROR_FD + plan.mirror_bind_count() as i32;
        let argv = arguments(&platform, &plan, true, bwrap_fd).unwrap();
        let argv_bytes = argv
            .iter()
            .map(|argument| argument.to_bytes_with_nul().len())
            .sum::<usize>();
        let arrays = argv.capacity() * size_of::<CString>()
            + (argv.len() + 1) * size_of::<*mut libc::c_char>()
            + (plan.mirrors.capacity() + decoded.mirrors.capacity()) * size_of::<wire::MirrorEntry>()
            + plan.mirror_bind_count() * MIRROR_PIN_BYTES;
        assert!(arrays + argv_bytes + 3 * wire.len() <= allowance.launch);
        assert!(
            2 * wire.len()
                + (plan.mirrors.capacity() + decoded.mirrors.capacity())
                    * size_of::<wire::MirrorEntry>()
                <= allowance.after_hello
        );
        let mut fd = [0; FD_ARGUMENT_BYTES];
        assert_eq!(closed_fd_argument(136, &mut fd).unwrap(), b"/proc/self/fd/136");
        assert!(closed_fd_argument(1000, &mut fd).is_err());
        let invalid_paths = [plan.display.as_bytes(), b"relative", plan.cwd.as_bytes()];
        assert!(closed_metadata_plan_bytes(
            invalid_paths, &plan.mirrors, plan.mirror_bind_count(), &plan.views, platform.launcher_path(),
        ).is_none());
    }

    #[test]
    fn spawn_action_quote_covers_maximum_descriptor_cycles_and_realloc_overlap() {
        let plan_maximum_targets = 4 + 1 + wire::MAX_MIRRORS + 3;
        // Each pair can form a separate two-target cycle. At maximum:
        // 136 ordinary + 68 cycle dup2, reset stdin, then closefrom.
        // The last grow from 200 to 208 actions can keep both arrays live.
        let expected = (200 + 208) * 64 + 10;
        assert_eq!(spawn_action_bytes(plan_maximum_targets, false).unwrap(), expected);
        assert!(spawn_action_bytes(plan_maximum_targets + 1, false).is_err());
        // With no namespace FD, fd 5 is an additional copied open path.
        assert_eq!(
            spawn_action_bytes(plan_maximum_targets - 1, true).unwrap(),
            expected + 10
        );
        // One more two-target cycle crosses the 200-to-208 growth boundary.
        assert_eq!(spawn_action_bytes(132, false).unwrap(), (192 + 200) * 64 + 10);
        assert_eq!(spawn_action_bytes(133, false).unwrap(), expected);
        assert_eq!(spawn_action_bytes(4 + 1 + 12 + 3, false).unwrap(), 4096);
    }

    fn stage_fixture_row(
        bank: &Arc<RepositoryRootResources>,
        staged: &mut MirrorRows<'_>,
        wire::MirrorEntry { name, source }: wire::MirrorEntry,
    ) -> (wire::MirrorEntry, Option<Pin>) {
        let name = staged.copy(&name).unwrap();
        let (source, pin) = match source {
            wire::MirrorSource::Bind { fd, .. } => {
                let pin = Pin::acquire(bank, tempfile::tempfile).unwrap();
                let facts = stat(pin.file.as_fd()).unwrap();
                (
                    wire::MirrorSource::Bind {
                        fd,
                        device: facts.st_dev as u64,
                        inode: facts.st_ino as u64,
                        mode: facts.st_mode,
                    },
                    Some(pin),
                )
            }
            wire::MirrorSource::Symlink(link) => {
                (wire::MirrorSource::Symlink(staged.copy(&link).unwrap()), None)
            }
        };
        (wire::MirrorEntry { name, source }, pin)
    }

    #[test]
    fn separate_mirror_columns_fit_the_growth_of_an_existing_bind() {
        const LIMIT: usize = 512 * 1024 * 1024;
        const OLD_HEADROOM: usize = 371;
        let mode = RunMode::InitializeSelectedRuntime;
        let bank = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(LIMIT, CONTROL_FDS + 3, mode.temporary_backing())
                .unwrap(),
        )
        .unwrap();
        let before = bank.snapshot();
        let mut credit = bank
            .reserve_process_temporary(SPARSE_METADATA_CONTROL_BYTES, CONTROL_FDS, mode)
            .unwrap();
        let captures = capture::Captures::new(&bank, mode).unwrap();
        let mut staged = MirrorRows::new(&bank, Some(&mut credit));
        let mut rows = small_metadata_mirror_rows().into_iter();
        for _ in 0..2 {
            let (row, pin) = stage_fixture_row(&bank, &mut staged, rows.next().unwrap());
            assert!(pin.is_some());
            staged.push(row, pin).unwrap();
        }
        let (row, pin) = stage_fixture_row(&bank, &mut staged, rows.next().unwrap());
        assert!(pin.is_some());
        assert_eq!(staged.rows.capacity(), 2);
        assert_eq!(staged.pins.capacity(), 2);
        let growth = 4 * (size_of::<wire::MirrorEntry>() + MIRROR_PIN_BYTES);
        assert_eq!(growth, 416);
        let pressure = bank
            .reserve(LIMIT - bank.snapshot().retained_bytes - OLD_HEADROOM, 0, 0)
            .unwrap();
        assert!(matches!(
            bank.reserve(growth, 0, 0),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes, used, requested: 416, limit,
            }) if limit - used == 371
        ));
        staged.push(row, pin).unwrap();
        assert_eq!(staged.rows.capacity(), 3);
        assert_eq!(staged.pins.capacity(), 3);
        assert_eq!(bank.snapshot().native_fds, CONTROL_FDS + 3);
        drop(staged);
        drop((captures, credit, pressure));
        let after = bank.snapshot();
        assert_eq!(before.retained_bytes, after.retained_bytes);
        assert_eq!(before.native_fds, after.native_fds);
        assert_eq!(before.backing_bytes, after.backing_bytes);
    }

    #[test]
    fn sparse_closed_metadata_launch_fits_observed_headroom_through_spawn() {
        const LIMIT: usize = 512 * 1024 * 1024;
        const OCCUPIED: usize = 536_141_611;
        const HEADROOM: usize = LIMIT - OCCUPIED;
        const BINDS: usize = 12;
        let mode = RunMode::InitializeSelectedRuntime;
        let bank = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(
                LIMIT, CONTROL_FDS + 3 * BINDS, mode.temporary_backing(),
            )
            .unwrap(),
        )
        .unwrap();
        let baseline = bank.snapshot();
        let pressure = bank.reserve(OCCUPIED - baseline.retained_bytes, 0, 0).unwrap();
        assert_eq!(LIMIT - bank.snapshot().retained_bytes, HEADROOM);
        assert!(matches!(
            bank.reserve_process_temporary(POST_REAP_CONTROL_BYTES, CONTROL_FDS, mode),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes,
                used: 536_141_611,
                requested: 786_432,
                limit: 536_870_912,
            })
        ));

        let fixed = SPARSE_METADATA_CONTROL_BYTES;
        assert_eq!(fixed + wire::MOUNTINFO_BYTES, 702_464);
        let mut credit = bank
            .reserve_process_temporary(fixed, CONTROL_FDS, mode)
            .unwrap();
        let captures = capture::Captures::new(&bank, mode).unwrap();
        let mut staged = MirrorRows::new(&bank, Some(&mut credit));
        for row in small_metadata_mirror_rows().into_iter().rev() {
            let (row, pin) = stage_fixture_row(&bank, &mut staged, row);
            staged.push(row, pin).unwrap();
        }
        assert_eq!(staged.rows.capacity(), 19);
        let (mirror, rows) = staged.finish().unwrap();
        assert_eq!((mirror.pins.capacity(), rows.capacity()), (13, 19));
        assert!(rows.windows(2).all(|pair| pair[0].name < pair[1].name));
        let binds = rows.iter().filter_map(|row| match row.source {
            wire::MirrorSource::Bind { fd, inode, .. } => Some((fd, inode)),
            wire::MirrorSource::Symlink(_) => None,
        });
        for (index, ((fd, inode), pin)) in binds.zip(&mirror.pins).enumerate() {
            assert_eq!(fd, wire::FIRST_MIRROR_FD + index as i32);
            assert_eq!(inode, stat(pin.file.as_fd()).unwrap().st_ino as u64);
        }
        assert!(bank.snapshot().peak_retained_bytes < OCCUPIED + fixed + 5_628);
        let strings = rows.iter().map(|row| {
            row.name.to_bytes_with_nul().len()
                + match &row.source {
                    wire::MirrorSource::Bind { .. } => 0,
                    wire::MirrorSource::Symlink(target) => target.to_bytes_with_nul().len(),
                }
        }).sum::<usize>();
        assert_eq!(
            credit.bytes.charged_bytes(),
            fixed + strings + mirror.pin_capacity() * size_of::<Pin>()
                + rows.capacity() * size_of::<wire::MirrorEntry>()
        );
        let mut plan = closed_plan(rows);
        plan.mode = mode;
        plan.display = CString::new(wire::SELECTED_RUNTIME_ROOT).unwrap();
        plan.cwd = plan.display.clone();
        let platform = platform();
        let allowance = closed_metadata_plan_bytes(
            paths(&plan), &plan.mirrors, mirror.pin_capacity(), &plan.views, platform.launcher_path(),
        ).unwrap();
        fund_metadata_plan(&bank, &mut credit, allowance.launch, fixed).unwrap();
        assert_eq!(credit.bytes.charged_bytes(), fixed + allowance.launch);
        let bwrap_fd = wire::FIRST_MIRROR_FD + BINDS as i32;
        let argv = arguments(&platform, &plan, true, bwrap_fd).unwrap();
        let wire = plan.encode().unwrap();
        let inherited = bank.reserve(0, 2 * BINDS, 0).unwrap();
        let before_spawn = bank.snapshot();
        assert_eq!(before_spawn.native_fds, CONTROL_FDS + 3 * BINDS);
        assert_eq!(before_spawn.backing_bytes, mode.temporary_backing());
        let quote = spawn_action_bytes(4 + 1 + BINDS + 3, false).unwrap();
        assert_eq!(quote, SPAWN_ACTION_BYTES);
        let scratch = bank.reserve(quote, 0, 0).unwrap();
        let spawning = bank.snapshot();
        assert_eq!(spawning.retained_bytes, before_spawn.retained_bytes + 4_096);
        assert_eq!(spawning.peak_retained_bytes, before_spawn.retained_bytes + quote);
        assert!(spawning.retained_bytes < LIMIT);
        drop(scratch);

        let exact_fill = bank
            .reserve(LIMIT - before_spawn.retained_bytes - quote, 0, 0)
            .unwrap();
        let one = bank.reserve(1, 0, 0).unwrap();
        assert!(matches!(
            bank.reserve(quote, 0, 0),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes,
                used, requested: 4_096, limit,
            }) if used + 4_096 == limit + 1
        ));
        drop(one);
        let scratch = bank.reserve(quote, 0, 0).unwrap();
        assert_eq!(bank.snapshot().retained_bytes, LIMIT);
        drop((scratch, exact_fill, argv, wire, mirror));

        let slab = wire::ProcMountQuote::from_words([32, 3_072, 7, 1, 2, 3, 4, 0]).unwrap();
        let occupied = bank.reserve(LIMIT - bank.snapshot().retained_bytes - 1_230, 0, 0).unwrap();
        assert!(matches!(
            bank.reserve(slab.slab_bytes(), 0, 0),
            Err(PhysicalRootError::ResourceLimit { used, requested: 3_328, limit, .. })
                if used + 3_328 == limit + 2_098
        ));
        credit.shrink_retained_to(fixed + allowance.after_hello).unwrap();
        drop(bank.reserve(slab.slab_bytes(), 0, 0).unwrap());
        drop(occupied);
        let used = bank.snapshot().retained_bytes;
        let tight = bank
            .reserve(LIMIT - used - slab.slab_bytes(), 0, 0)
            .unwrap();
        let one = bank.reserve(1, 0, 0).unwrap();
        assert!(matches!(
            bank.reserve(slab.slab_bytes(), 0, 0),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes, used, requested, limit,
            }) if used + requested == limit + 1 && requested == slab.slab_bytes() as u64
        ));
        drop(one);
        let admitted = bank.reserve(slab.slab_bytes(), 0, 0).unwrap();
        assert_eq!(bank.snapshot().retained_bytes, LIMIT);
        drop((admitted, tight, plan, inherited, captures, credit));

        let boundary = bank.reserve(HEADROOM - fixed, 0, 0).unwrap();
        let excess = bank.reserve(1, 0, 0).unwrap();
        assert!(matches!(
            bank.reserve_process_temporary(fixed, CONTROL_FDS, mode),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes, used, requested, limit
            }) if used + requested == limit + 1 && requested == fixed as u64
        ));
        drop(excess);
        let exact = bank.reserve_process_temporary(fixed, CONTROL_FDS, mode).unwrap();
        assert_eq!(bank.snapshot().retained_bytes, LIMIT);
        drop((exact, boundary));
        drop(pressure);
        let retired = bank.snapshot();
        assert_eq!(retired.retained_bytes, baseline.retained_bytes);
        assert_eq!(retired.native_fds, baseline.native_fds);
        assert_eq!(retired.backing_bytes, baseline.backing_bytes);
    }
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
