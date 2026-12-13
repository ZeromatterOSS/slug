//! Trusted namespace setup only. Every refusal precedes arbitrary payload code.
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;

use sha2::Digest;
use sha2::Sha256;

use super::*;
use wire::{MOUNTINFO_BYTES, MOUNT_PATH_BYTES, PROC_MOUNT_ROW_BYTES, ProcMountQuote};
const MOUNT_PATH_WIRE_BYTES: usize = 4 * MOUNT_PATH_BYTES;

pub(super) fn single_thread() -> Result<()> {
    let mut count = 0usize;
    for entry in std::fs::read_dir("/proc/self/task").map_err(|e| failure(2, e))? {
        entry.map_err(|e| failure(2, e))?;
        count += 1;
        if count > 1 {
            return Err(invalid(2));
        }
    }
    if count != 1 {
        return Err(invalid(2));
    }
    Ok(())
}
fn cpath(bytes: &[u8]) -> Result<CString> {
    CString::new(bytes).map_err(|_| invalid(3))
}
fn lstat(path: &CStr) -> Result<libc::stat> {
    let mut value = std::mem::MaybeUninit::zeroed();
    checked(3, unsafe { libc::lstat(path.as_ptr(), value.as_mut_ptr()) })?;
    Ok(unsafe { value.assume_init() })
}
fn mount_id(path: &CStr) -> Result<u64> {
    let mut value = std::mem::MaybeUninit::<libc::statx>::zeroed();
    checked(3, unsafe {
        libc::statx(
            libc::AT_FDCWD,
            path.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
            libc::STATX_MNT_ID,
            value.as_mut_ptr(),
        )
    })?;
    let value = unsafe { value.assume_init() };
    if value.stx_mask & libc::STATX_MNT_ID == 0 || value.stx_mnt_id == 0 {
        return Err(invalid(3));
    }
    Ok(value.stx_mnt_id)
}
fn attributes(path: &CStr, recursive: bool, set: u64, clear: u64) -> Result<()> {
    #[repr(C)]
    struct Attr {
        set: u64,
        clear: u64,
        propagation: u64,
        userns: u64,
    }
    let attr = Attr {
        set,
        clear,
        propagation: 0,
        userns: 0,
    };
    let flags = libc::AT_SYMLINK_NOFOLLOW as u32
        | if recursive {
            libc::AT_RECURSIVE as u32
        } else {
            0
        };
    checked(3, unsafe {
        libc::syscall(
            libc::SYS_mount_setattr,
            libc::AT_FDCWD,
            path.as_ptr(),
            flags,
            &attr,
            std::mem::size_of::<Attr>(),
        )
    } as i32)?;
    let mut actual = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    checked(3, unsafe {
        libc::statvfs(path.as_ptr(), actual.as_mut_ptr())
    })?;
    let actual = unsafe { actual.assume_init() }.f_flag as u64;
    // mount_setattr and statvfs have distinct UAPI flag domains. Translate the
    // four admitted attributes explicitly instead of comparing their numbers.
    if (set | clear) & !(RO | NOSUID | NODEV | NOEXEC) != 0 {
        return Err(invalid(3));
    }
    for (attribute, observed) in [
        (RO, libc::ST_RDONLY as u64),
        (NOSUID, libc::ST_NOSUID as u64),
        (NODEV, libc::ST_NODEV as u64),
        (NOEXEC, libc::ST_NOEXEC as u64),
    ] {
        if (set & attribute != 0 && actual & observed == 0)
            || (clear & attribute != 0 && actual & observed != 0)
        {
            return Err(invalid(3));
        }
    }
    Ok(())
}
const RO: u64 = 1;
const NOSUID: u64 = 2;
const NODEV: u64 = 4;
const NOEXEC: u64 = 8;
fn fs(path: &CStr) -> Result<libc::statfs> {
    let mut value = std::mem::MaybeUninit::zeroed();
    checked(3, unsafe {
        libc::statfs(path.as_ptr(), value.as_mut_ptr())
    })?;
    Ok(unsafe { value.assume_init() })
}
fn tmpfs(path: &CStr, bytes: u64, inodes: u64) -> Result<()> {
    let value = fs(path)?;
    let mut vfs = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    checked(3, unsafe { libc::statvfs(path.as_ptr(), vfs.as_mut_ptr()) })?;
    let vfs = unsafe { vfs.assume_init() };
    if value.f_type != libc::TMPFS_MAGIC
        || value.f_bsize != 4096
        || vfs.f_frsize != 4096
        || (vfs.f_blocks as u64).checked_mul(4096) != Some(bytes)
        || vfs.f_files as u64 != inodes
    {
        return Err(invalid(3));
    }
    Ok(())
}
fn top(name: &CStr) -> Result<CString> {
    let mut bytes = Vec::with_capacity(name.to_bytes().len() + 1);
    bytes.push(b'/');
    bytes.extend_from_slice(name.to_bytes());
    cpath(&bytes)
}

pub(super) fn host_view(
    plan: &RunPlan,
    quoted_proc: bool,
    deadline: Instant,
) -> Result<Option<ProcMountQuote>> {
    // No propagation from a concurrent Host mount may enter after inventory.
    checked(3, unsafe {
        libc::mount(
            std::ptr::null(),
            c"/".as_ptr(),
            std::ptr::null(),
            libc::MS_PRIVATE | libc::MS_REC,
            std::ptr::null(),
        )
    })?;
    // bwrap's --size controls blocks only. These three are fresh private
    // setup tmpfs mounts; establish explicit inode quotas before attestation.
    let (tmp_bytes, tmp_inodes) = plan.mode.temporary_tmpfs_quota();
    let tmp_options = cpath(format!("size={tmp_bytes},nr_inodes={tmp_inodes}").as_bytes())?;
    for (path, options) in [
        (c"/", c"size=1048576,nr_inodes=512"),
        (c"/__slug_repositories__", c"size=1048576,nr_inodes=512"),
        (c"/tmp", tmp_options.as_c_str()),
    ] {
        if fs(path)?.f_type != libc::TMPFS_MAGIC {
            return Err(invalid(3));
        }
        checked(3, unsafe {
            libc::mount(
                std::ptr::null(),
                path.as_ptr(),
                c"tmpfs".as_ptr(),
                libc::MS_REMOUNT | libc::MS_NOSUID | libc::MS_NODEV,
                options.as_ptr().cast(),
            )
        })?;
    }
    tmpfs(c"/", 1024 * 1024, 512)?;
    tmpfs(c"/__slug_repositories__", 1024 * 1024, 512)?;
    tmpfs(c"/tmp", tmp_bytes, tmp_inodes)?;
    for row in &plan.mirrors {
        let path = top(&row.name)?;
        let actual = lstat(&path)?;
        match &row.source {
            wire::MirrorSource::Bind {
                fd,
                device,
                inode,
                mode,
            } => {
                let mut pin = std::mem::MaybeUninit::<libc::stat>::zeroed();
                checked(3, unsafe { libc::fstat(*fd, pin.as_mut_ptr()) })?;
                let pin = unsafe { pin.assume_init() };
                if [pin, actual].iter().any(|stat| {
                    stat.st_dev as u64 != *device
                        || stat.st_ino as u64 != *inode
                        || stat.st_mode != *mode
                }) {
                    return Err(invalid(3));
                }
                attributes(&path, true, RO | NOSUID | NODEV, 0)?;
            }
            wire::MirrorSource::Symlink(expected) => {
                if actual.st_mode & libc::S_IFMT != libc::S_IFLNK {
                    return Err(invalid(3));
                }
                let mut target = [0u8; wire::MAX_MIRROR_LINK_BYTES + 1];
                let count = unsafe {
                    libc::readlink(path.as_ptr(), target.as_mut_ptr().cast(), target.len())
                };
                if count < 0 {
                    return Err(failure(3, io::Error::last_os_error()));
                }
                if expected.as_bytes() != &target[..count as usize] {
                    return Err(invalid(3));
                }
            }
        }
    }
    // Check the complete namespace root, not just the requested mirror rows.
    let mut seen = 0usize;
    for item in std::fs::read_dir("/").map_err(|e| failure(3, e))? {
        let item = item.map_err(|e| failure(3, e))?;
        let name = item.file_name();
        let bytes = name.as_bytes();
        if [b"proc".as_slice(), b"dev", b"tmp", b"__slug_repositories__"].contains(&bytes) {
            continue;
        }
        if !plan.mirrors.iter().any(|row| row.name.as_bytes() == bytes) {
            return Err(invalid(3));
        }
        seen += 1;
        if seen > wire::MAX_MIRRORS {
            return Err(invalid(3));
        }
    }
    if seen != plan.mirrors.len() {
        return Err(invalid(3));
    }
    let quote = protect_proc(quoted_proc.then_some((plan, deadline)))?;
    devices()?;
    attributes(c"/tmp", true, NOSUID | NODEV, 0)?;
    // Source Host pins are setup-only and must not survive READY. No target
    // root authority has been received at this point.
    checked(3, unsafe {
        libc::syscall(
            libc::SYS_close_range,
            wire::FIRST_MIRROR_FD as u32,
            u32::MAX,
            0u32,
        )
    } as i32)?;
    Ok(quote)
}

// Paths and their fixed offset/length/original-order rows share one heap
// allocation. An accepted proc row contains at least seven field separators,
// an ID, a dash and "proc" aside from the mount path. Decoding never expands
// that path, and the stored row and NUL use only nine of those wire bytes.
// Preserve the non-proc part of the original two-table control allowance.
pub(super) const PRIOR_PROC_MOUNT_HEAP_BYTES: usize = MOUNTINFO_BYTES
    + wire::MOUNTINFO_ROWS * (1 + size_of::<usize>() + 2 * size_of::<CString>());
const _: () = assert!(PRIOR_PROC_MOUNT_HEAP_BYTES < 384 * 1024);

type ProcMountRow = [u8; PROC_MOUNT_ROW_BYTES];
const _: () = assert!(MOUNT_PATH_BYTES < u16::MAX as usize);
const _: () = assert!(wire::MOUNTINFO_ROWS <= u16::MAX as usize);
const _: () = assert!(MOUNTINFO_BYTES <= u32::MAX as usize);

struct ProcMounts {
    bytes: Vec<u8>,
    path_bytes: usize,
    rows: usize,
}

impl ProcMounts {
    fn new(capacity: usize) -> Result<Self> {
        if capacity > MOUNTINFO_BYTES {
            return Err(invalid(3));
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(capacity).map_err(|_| invalid(3))?;
        if bytes.capacity() != capacity {
            return Err(invalid(3));
        }
        bytes.resize(capacity, 0);
        Ok(Self {
            bytes,
            path_bytes: 0,
            rows: 0,
        })
    }

    fn push(&mut self, path: &CStr) -> Result<()> {
        if self.rows == wire::MOUNTINFO_ROWS || path.to_bytes().len() > MOUNT_PATH_BYTES {
            return Err(invalid(3));
        }
        let path = path.to_bytes_with_nul();
        let start = self.path_bytes;
        let end = start + path.len();
        let row_start = self
            .bytes
            .len()
            .checked_sub((self.rows + 1) * PROC_MOUNT_ROW_BYTES)
            .ok_or_else(|| invalid(3))?;
        if end > row_start {
            return Err(invalid(3));
        }
        self.bytes[start..end].copy_from_slice(path);
        let row = &mut self.bytes[row_start..row_start + PROC_MOUNT_ROW_BYTES];
        row[..4].copy_from_slice(&(start as u32).to_le_bytes());
        row[4..6].copy_from_slice(&(path.len() as u16).to_le_bytes());
        row[6..].copy_from_slice(&(self.rows as u16).to_le_bytes());
        self.path_bytes = end;
        self.rows += 1;
        Ok(())
    }

    fn sorted(&mut self) -> (&[u8], &mut [ProcMountRow]) {
        let row_start = self.bytes.len() - self.rows * PROC_MOUNT_ROW_BYTES;
        let (paths, rows) = self.bytes.split_at_mut(row_start);
        let (rows, tail) = rows.as_chunks_mut::<PROC_MOUNT_ROW_BYTES>();
        debug_assert!(tail.is_empty());
        rows.sort_unstable_by_key(|row| (proc_mount_length(row), proc_mount_ordinal(row)));
        (&paths[..self.path_bytes], rows)
    }
}

fn proc_mount_length(row: &ProcMountRow) -> usize {
    u16::from_le_bytes([row[4], row[5]]) as usize
}

fn proc_mount_ordinal(row: &ProcMountRow) -> u16 {
    u16::from_le_bytes([row[6], row[7]])
}

fn proc_mount_path<'a>(paths: &'a [u8], row: &ProcMountRow) -> &'a [u8] {
    let start = u32::from_le_bytes([row[0], row[1], row[2], row[3]]) as usize;
    &paths[start..start + proc_mount_length(row)]
}

fn proc_mount_cstr<'a>(paths: &'a [u8], row: &ProcMountRow) -> Result<&'a CStr> {
    CStr::from_bytes_with_nul(proc_mount_path(paths, row)).map_err(|_| invalid(3))
}

fn proc_mount_covers(paths: &[u8], row: &ProcMountRow, path: &[u8]) -> bool {
    let parent = proc_mount_path(paths, row);
    beneath(path, &parent[..parent.len() - 1])
}

fn decode_mount_path_into<'a>(
    bytes: &[u8],
    path: &'a mut [u8; MOUNT_PATH_BYTES + 1],
) -> Result<&'a CStr> {
    if bytes.len() > MOUNT_PATH_WIRE_BYTES {
        return Err(invalid(3));
    }
    let mut i = 0;
    let mut len = 0;
    while i < bytes.len() {
        if len == MOUNT_PATH_BYTES {
            return Err(invalid(3));
        }
        path[len] = if bytes[i] == b'\\' {
            let code = bytes.get(i + 1..i + 4).ok_or_else(|| invalid(3))?;
            let decoded = match code {
                b"040" => b' ',
                b"011" => b'\t',
                b"012" => b'\n',
                b"134" => b'\\',
                _ => return Err(invalid(3)),
            };
            i += 4;
            decoded
        } else {
            let decoded = bytes[i];
            i += 1;
            decoded
        };
        len += 1;
    }
    path[len] = 0;
    let value = &path[..len];
    if !value.starts_with(b"/")
        || (value != b"/"
            && value[1..]
                .split(|b| *b == b'/')
                .any(|v| v.is_empty() || v == b"." || v == b".."))
    {
        return Err(invalid(3));
    }
    CStr::from_bytes_with_nul(&path[..=len]).map_err(|_| invalid(3))
}

#[cfg(test)]
pub(super) fn decode_mount_path(bytes: &[u8]) -> Result<CString> {
    Ok(decode_mount_path_into(bytes, &mut [0; MOUNT_PATH_BYTES + 1])?.to_owned())
}

/// Stream space-delimited fields. Only the path and a short classification
/// prefix need storage. Skipped fields and non-proc paths may be arbitrarily
/// long within the existing full-file limit.
struct MountinfoRow {
    field: usize,
    token_len: usize,
    prefix: [u8; b"propagate_from:".len()],
    nonempty: bool,
    id: Option<u64>,
    root: bool,
    path: [u8; MOUNT_PATH_WIRE_BYTES],
    path_len: usize,
    dash: bool,
    proc: Option<bool>,
    bad_optional: bool,
}

impl MountinfoRow {
    fn new() -> Self {
        Self {
            field: 0,
            token_len: 0,
            prefix: [0; b"propagate_from:".len()],
            nonempty: false,
            id: Some(0),
            root: false,
            path: [0; MOUNT_PATH_WIRE_BYTES],
            path_len: 0,
            dash: false,
            proc: None,
            bad_optional: false,
        }
    }

    fn push(&mut self, b: u8) {
        self.nonempty = true;
        if self.proc.is_some() {
            return;
        }
        if b == b' ' {
            self.finish_field();
            return;
        }
        if self.field == 0 && !(self.token_len == 0 && b == b'+') {
            self.id = if b.is_ascii_digit() {
                self.id
                    .and_then(|n| n.checked_mul(10)?.checked_add(u64::from(b - b'0')))
            } else {
                None
            };
        }
        if self.field == 4
            && let Some(slot) = self.path.get_mut(self.token_len)
        {
            *slot = b;
        }
        if let Some(slot) = self.prefix.get_mut(self.token_len) {
            *slot = b;
        }
        self.token_len += 1;
    }

    fn finish_field(&mut self) {
        if self.proc.is_some() {
            return;
        }
        let prefix = &self.prefix[..self.token_len.min(self.prefix.len())];
        let equals = |text: &[u8]| self.token_len == text.len() && prefix == text;
        match self.field {
            3 => self.root = equals(b"/"),
            4 => self.path_len = self.token_len,
            0..=5 => {}
            _ if self.dash => self.proc = Some(equals(b"proc")),
            _ if equals(b"-") => self.dash = true,
            _ => {
                self.bad_optional |= [b"shared:".as_slice(), b"master:", b"propagate_from:"]
                    .iter()
                    .any(|field| prefix.starts_with(field));
            }
        }
        self.field += 1;
        self.token_len = 0;
    }

    fn finish<'a>(
        &mut self,
        decoded: &'a mut [u8; MOUNT_PATH_BYTES + 1],
    ) -> Result<Option<(u64, &'a CStr)>> {
        self.finish_field();
        if self.bad_optional || !self.dash {
            return Err(invalid(3));
        }
        if self.proc != Some(true) {
            return Ok(None);
        }
        let id = self.id.filter(|&id| id != 0).ok_or_else(|| invalid(3))?;
        let wire = self.path.get(..self.path_len).ok_or_else(|| invalid(3))?;
        let path = decode_mount_path_into(wire, decoded)?;
        // A proc root with a non-root source is still a proc alias and must
        // be masked/refused. Only private /proc itself must expose the true root.
        if path == c"/proc" && !self.root {
            return Err(invalid(3));
        }
        Ok(Some((id, path)))
    }

    fn reset(&mut self) {
        // token_len and path_len delimit every future read. Clear control
        // state only, leaving the bounded scratch buffers in place.
        self.field = 0;
        self.token_len = 0;
        self.nonempty = false;
        self.id = Some(0);
        self.root = false;
        self.path_len = 0;
        self.dash = false;
        self.proc = None;
        self.bad_optional = false;
    }
}

fn visit_proc_mounts(
    mut input: impl Read,
    mut visit: impl FnMut(u64, &CStr) -> Result<()>,
) -> Result<()> {
    let mut bytes = [0; 8192];
    let mut row = MountinfoRow::new();
    let mut decoded = [0; MOUNT_PATH_BYTES + 1];
    let mut rows = 0;
    let mut text = 0usize;
    let mut finish = |row: &mut MountinfoRow| {
        if row.nonempty {
            rows += 1;
            if rows > wire::MOUNTINFO_ROWS {
                return Err(invalid(3));
            }
            if let Some((id, path)) = row.finish(&mut decoded)? {
                text = text
                    .checked_add(path.to_bytes().len())
                    .ok_or_else(|| invalid(3))?;
                if text > MOUNTINFO_BYTES {
                    return Err(invalid(3));
                }
                visit(id, path)?;
            }
        }
        row.reset();
        Ok(())
    };
    let mut total = 0;
    let mut parse_error = None;
    loop {
        let limit = bytes.len().min(MOUNTINFO_BYTES + 1 - total);
        let n = match input.read(&mut bytes[..limit]) {
            Ok(0) => return parse_error.map_or_else(|| finish(&mut row), Err),
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(failure(3, error)),
        };
        total += n;
        if total > MOUNTINFO_BYTES {
            return Err(invalid(3));
        }
        if parse_error.is_none() {
            for &b in &bytes[..n] {
                if b == b'\n' {
                    if let Err(error) = finish(&mut row) {
                        parse_error = Some(error);
                        break;
                    }
                } else {
                    row.push(b);
                }
            }
        }
        // Complete the bounded file read even on a bad row, preserving the
        // original precedence of read errors and the whole-file byte limit.
    }
}

fn mountinfo() -> Result<File> {
    File::open("/proc/self/mountinfo").map_err(|e| failure(3, e))
}
fn beneath(path: &[u8], parent: &[u8]) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|tail| tail.starts_with(b"/"))
}
fn proc_mount_quote(
    input: impl Read,
    private: u64,
    mut alias: impl FnMut(&CStr) -> Result<()>,
) -> Result<ProcMountQuote> {
    let mut hash = Sha256::new();
    hash.update(b"slug-proc-mount-quote-v1");
    let mut rows = 0;
    let mut path_bytes = 0;
    let mut seen_private = false;
    visit_proc_mounts(input, |id, path| {
        let bytes = path.to_bytes_with_nul();
        hash.update(id.to_le_bytes());
        hash.update((bytes.len() as u16).to_le_bytes());
        hash.update(bytes);
        if id == private && path == c"/proc" {
            if std::mem::replace(&mut seen_private, true) {
                return Err(invalid(3));
            }
        } else {
            rows += 1;
            path_bytes += bytes.len();
            alias(path)?;
        }
        Ok(())
    })?;
    if !seen_private {
        return Err(invalid(3));
    }
    ProcMountQuote::new(rows, path_bytes, private, hash.finalize().into())
        .map_err(|error| failure(3, error))
}

fn read_quoted_proc_mounts(
    input: impl Read,
    private: u64,
    quote: ProcMountQuote,
) -> Result<ProcMounts> {
    let mut mounts = ProcMounts::new(quote.slab_bytes())?;
    let observed = proc_mount_quote(input, private, |path| mounts.push(path))?;
    if observed != quote {
        return Err(invalid(3));
    }
    Ok(mounts)
}

fn protect_proc(grant: Option<(&RunPlan, Instant)>) -> Result<Option<ProcMountQuote>> {
    let mut own = [0u8; 32];
    let count =
        unsafe { libc::readlink(c"/proc/self".as_ptr(), own.as_mut_ptr().cast(), own.len()) };
    if count != 1 || own[0] != b'1' || fs(c"/proc")?.f_type != libc::PROC_SUPER_MAGIC {
        return Err(invalid(3));
    }
    let private = mount_id(c"/proc")?;
    let (mut mounts, quote) = if let Some((plan, deadline)) = grant {
        let quote = proc_mount_quote(mountinfo()?, private, |_| Ok(()))?;
        send(plan, Kind::ProcMountQuote, quote.words(), &[])?;
        receive_words(plan, Kind::ProcMountGrant, 0, quote.words(), deadline)?;
        (
            read_quoted_proc_mounts(mountinfo()?, private, quote)?,
            Some(quote),
        )
    } else {
        let mut mounts = ProcMounts::new(MOUNTINFO_BYTES)?;
        let mut seen_private = false;
        visit_proc_mounts(mountinfo()?, |id, path| {
            if id == private && path == c"/proc" {
                seen_private = true;
            } else {
                mounts.push(path)?;
            }
            Ok(())
        })?;
        if !seen_private {
            return Err(invalid(3));
        }
        (mounts, None)
    };
    let (paths, rows) = mounts.sorted();
    let mut kept = 0;
    for next in 0..rows.len() {
        let path = proc_mount_cstr(paths, &rows[next])?;
        if rows[..kept]
            .iter()
            .any(|mask| proc_mount_covers(paths, mask, path.to_bytes()))
        {
            continue;
        }
        // Directory aliases are covered by an actual tiny RO filesystem. A
        // remaining file bind of proc is an unsupported setup, never ignored.
        if lstat(path)?.st_mode & libc::S_IFMT != libc::S_IFDIR {
            return Err(invalid(3));
        }
        checked(3, unsafe {
            libc::mount(
                c"tmpfs".as_ptr(),
                path.as_ptr(),
                c"tmpfs".as_ptr(),
                libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                c"size=4096,nr_inodes=16,mode=0000".as_ptr().cast(),
            )
        })?;
        attributes(path, true, RO | NOSUID | NODEV | NOEXEC, 0)?;
        tmpfs(path, 4096, 16)?;
        // Only swap with an already processed row. The sorted encounter
        // order and the covering mount chosen for each path are unchanged.
        rows.swap(kept, next);
        kept += 1;
    }
    let masks = &rows[..kept];
    attributes(c"/proc", true, RO | NOSUID | NODEV | NOEXEC, 0)?;
    // Covered lower proc mounts may remain in mountinfo. Every visible alias
    // must resolve through its actual covering tmpfs, not a path-only allowlist.
    // Verify the complete second parse first, then perform the original
    // filesystem checks in its row order. This table never owns a path.
    let mut covering = [u16::MAX; wire::MOUNTINFO_ROWS];
    let mut count = 0;
    visit_proc_mounts(mountinfo()?, |id, path| {
        if id == private && path == c"/proc" {
            return Ok(());
        }
        if let Some(slot) = masks
            .iter()
            .position(|mask| proc_mount_covers(paths, mask, path.to_bytes()))
        {
            covering[count] = u16::try_from(slot).expect("bounded proc masks");
        }
        count += 1;
        Ok(())
    })?;
    for &slot in &covering[..count] {
        let mask = masks.get(usize::from(slot)).ok_or_else(|| invalid(3))?;
        if fs(proc_mount_cstr(paths, mask)?)?.f_type != libc::TMPFS_MAGIC {
            return Err(invalid(3));
        }
    }
    if mount_id(c"/proc")? != private {
        return Err(invalid(3));
    }
    Ok(quote)
}
fn devices() -> Result<()> {
    let devices = [
        (b"null".as_slice(), 3),
        (b"zero".as_slice(), 5),
        (b"random".as_slice(), 8),
        (b"urandom".as_slice(), 9),
    ];
    if fs(c"/dev")?.f_type != libc::TMPFS_MAGIC {
        return Err(invalid(3));
    }
    let mut count = 0;
    for item in std::fs::read_dir("/dev").map_err(|e| failure(3, e))? {
        let name = item.map_err(|e| failure(3, e))?.file_name();
        let Some((_, minor)) = devices
            .iter()
            .find(|(expected, _)| *expected == name.as_bytes())
        else {
            return Err(invalid(3));
        };
        let mut bytes = b"/dev/".to_vec();
        bytes.extend_from_slice(name.as_bytes());
        let path = cpath(&bytes)?;
        let stat = lstat(&path)?;
        if stat.st_mode & libc::S_IFMT != libc::S_IFCHR || stat.st_rdev != libc::makedev(1, *minor)
        {
            return Err(invalid(3));
        }
        attributes(&path, false, RO | NOSUID | NOEXEC, NODEV)?;
        count += 1;
    }
    if count != 4 {
        return Err(invalid(3));
    }
    attributes(c"/dev", false, RO | NOSUID | NOEXEC, 0)
}

pub(super) fn mountpoint(plan: &RunPlan) -> Result<()> {
    if plan.mode.selected_root().is_some() {
        // The validated setup has precisely one root spelling. This
        // directory is created in the helper's private root tmpfs.
        return checked(3, unsafe { libc::mkdir(plan.display.as_ptr(), 0o755) });
    }
    mountpoint_at(&plan.display)?;
    for row in &plan.views {
        mountpoint_at(&row.display)?;
    }
    Ok(())
}
fn mountpoint_at(display: &CStr) -> Result<()> {
    let mut current = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(wire::RESERVED_PREFIX)
        .map_err(|e| failure(3, e))?;
    let tail = display
        .to_bytes()
        .strip_prefix(b"/__slug_repositories__/")
        .ok_or_else(|| invalid(3))?;
    for component in tail.split(|b| *b == b'/') {
        let component = cpath(component)?;
        let status = unsafe { libc::mkdirat(current.as_raw_fd(), component.as_ptr(), 0o755) };
        if status != 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) {
            return Err(failure(3, io::Error::last_os_error()));
        }
        let raw = unsafe {
            libc::openat(
                current.as_raw_fd(),
                component.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        checked(3, raw)?;
        current = unsafe { File::from_raw_fd(raw) };
    }
    Ok(())
}
pub(super) fn initialize_root(plan: &RunPlan) -> Result<File> {
    let (options, flags) = match plan.mode {
        RunMode::InitializeArchive => (c"size=2147483648,nr_inodes=262144,mode=0755", 0),
        RunMode::InitializeCompactSourceArchive => {
            (c"size=1073741824,nr_inodes=262144,mode=0755,huge=never", 0)
        }
        RunMode::InitializeSelectedScratch => {
            (c"size=134217728,nr_inodes=4096,mode=0755", libc::MS_NOEXEC)
        }
        RunMode::InitializeSelectedRuntime => (c"size=2147483648,nr_inodes=65536,mode=0755", 0),
        _ => return Err(invalid(5)),
    };
    checked(5, unsafe {
        libc::mount(
            c"tmpfs".as_ptr(),
            plan.display.as_ptr(),
            c"tmpfs".as_ptr(),
            libc::MS_NOSUID | libc::MS_NODEV | flags,
            options.as_ptr().cast(),
        )
    })?;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(Path::new(plan.display.to_str().map_err(|_| invalid(5))?))
        .map_err(|e| failure(5, e))
}

pub(super) fn seal_runtime(plan: &RunPlan) -> Result<()> {
    // Plain MS_REMOUNT seals the tmpfs superblock. MS_BIND would change only
    // the new mount and would leave older descriptors able to modify it.
    checked(6, unsafe {
        libc::mount(
            std::ptr::null(),
            plan.display.as_ptr(),
            std::ptr::null(),
            libc::MS_REMOUNT | libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV,
            std::ptr::null(),
        )
    })
}
pub(super) fn finish_mounts(_plan: &RunPlan) -> Result<()> {
    attributes(c"/__slug_repositories__", false, RO | NOSUID | NODEV, 0)?;
    attributes(c"/", false, RO | NOSUID | NODEV, 0)
}

pub(super) const MAX_PAYLOAD_TASKS: usize = 64;
pub(super) const MAX_PAYLOAD_FDS: u64 = 64;

pub(super) fn limits(timeout_millis: u64, mode: RunMode) -> Result<()> {
    let cpu = timeout_millis.div_ceil(1000).min(27);
    for (resource, maximum) in [
        (libc::RLIMIT_AS, 512 * 1024 * 1024u64),
        (libc::RLIMIT_CPU, cpu),
        (libc::RLIMIT_NPROC, MAX_PAYLOAD_TASKS as u64),
        (libc::RLIMIT_NOFILE, MAX_PAYLOAD_FDS),
        (
            libc::RLIMIT_FSIZE,
            if mode.selected_execution() {
                wire::SELECTED_MAX_FILE_BYTES
            } else {
                PROCESS_BYTES
            },
        ),
        (libc::RLIMIT_CORE, 0),
        (libc::RLIMIT_STACK, 8 * 1024 * 1024),
    ] {
        let mut previous = std::mem::MaybeUninit::<libc::rlimit>::zeroed();
        checked(15, unsafe {
            libc::getrlimit(resource, previous.as_mut_ptr())
        })?;
        let previous = unsafe { previous.assume_init() };
        let limit = maximum
            .min(previous.rlim_cur as u64)
            .min(previous.rlim_max as u64) as libc::rlim_t;
        let next = libc::rlimit {
            rlim_cur: limit,
            rlim_max: limit,
        };
        checked(15, unsafe { libc::setrlimit(resource, &next) })?;
        let mut actual = std::mem::MaybeUninit::<libc::rlimit>::zeroed();
        checked(15, unsafe {
            libc::getrlimit(resource, actual.as_mut_ptr())
        })?;
        let actual = unsafe { actual.assume_init() };
        if actual.rlim_cur != limit || actual.rlim_max != limit {
            return Err(invalid(15));
        }
    }
    Ok(())
}
pub(super) fn retire_privileges() -> Result<()> {
    checked(9, unsafe {
        libc::prctl(
            libc::PR_CAP_AMBIENT,
            libc::PR_CAP_AMBIENT_CLEAR_ALL,
            0,
            0,
            0,
        )
    })?;
    let mut last = None;
    for cap in 0..64 {
        let value = unsafe { libc::prctl(libc::PR_CAPBSET_READ, cap, 0, 0, 0) };
        if value < 0 {
            if io::Error::last_os_error().raw_os_error() != Some(libc::EINVAL) {
                return Err(failure(9, io::Error::last_os_error()));
            }
            last = Some(cap);
            break;
        }
        checked(9, unsafe {
            libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0)
        })?;
    }
    let last = last.ok_or_else(|| invalid(9))?;
    #[repr(C)]
    struct Header {
        version: u32,
        pid: i32,
    }
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Caps {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }
    let header = Header {
        version: 0x20080522,
        pid: 0,
    };
    let zero = Caps {
        effective: 0,
        permitted: 0,
        inheritable: 0,
    };
    let mut caps = [zero; 2];
    checked(
        9,
        unsafe { libc::syscall(libc::SYS_capset, &header, caps.as_ptr()) } as i32,
    )?;
    checked(
        9,
        unsafe { libc::syscall(libc::SYS_capget, &header, caps.as_mut_ptr()) } as i32,
    )?;
    if caps != [zero; 2] {
        return Err(invalid(9));
    }
    for cap in 0..last {
        if unsafe { libc::prctl(libc::PR_CAPBSET_READ, cap, 0, 0, 0) } != 0
            || unsafe { libc::prctl(libc::PR_CAP_AMBIENT, libc::PR_CAP_AMBIENT_IS_SET, cap, 0, 0) }
                != 0
        {
            return Err(invalid(9));
        }
    }
    checked(9, unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)
    })?;
    if unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) } != 1
        || unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) } != 0
    {
        return Err(invalid(9));
    }
    Ok(())
}

pub(super) fn stdio() -> Result<()> {
    for fd in 0..=2 {
        let mut stat = std::mem::MaybeUninit::<libc::stat>::zeroed();
        checked(2, unsafe { libc::fstat(fd, stat.as_mut_ptr()) })?;
        let stat = unsafe { stat.assume_init() };
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        checked(2, flags)?;
        if fd == 0 {
            if stat.st_mode & libc::S_IFMT != libc::S_IFCHR
                || stat.st_rdev != libc::makedev(1, 3)
                || flags & libc::O_ACCMODE != libc::O_RDONLY
            {
                return Err(invalid(2));
            }
        } else if stat.st_mode & libc::S_IFMT != libc::S_IFIFO
            || flags & libc::O_ACCMODE != libc::O_WRONLY
        {
            return Err(invalid(2));
        }
    }
    Ok(())
}
pub(super) fn cwd(
    plan: &RunPlan,
    root: &File,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
) -> Result<()> {
    let suffix = plan
        .cwd
        .as_bytes()
        .strip_prefix(plan.display.as_bytes())
        .ok_or_else(|| invalid(14))?;
    let relative = if suffix.is_empty() {
        b"".as_slice()
    } else {
        suffix.strip_prefix(b"/").ok_or_else(|| invalid(14))?
    };
    if plan.mode.has_payload() {
        let _scratch = resources
            .reserve(IO_SCRATCH, 3, 0)
            .map_err(|_| invalid(14))?;
        scope.check().map_err(|_| invalid(14))?;
        let limit = RootIoLimits {
            max_path_bytes: 4096usize
                .saturating_sub(plan.display.as_bytes().len().saturating_add(1)),
            max_name_bytes: 255,
            max_depth: 64,
            max_entries: 8192,
            max_directory_name_bytes: 1024 * 1024,
            max_file_bytes: PROCESS_BYTES,
            max_link_bytes: 4096,
        };
        RootIo::new(root, limit)
            .map_err(|e| failure(14, e))?
            .ensure_directory(Path::new(std::ffi::OsStr::from_bytes(relative)), 0o755)
            .map_err(|e| failure(14, e))?;
        scope.check().map_err(|_| invalid(14))?;
    } else if !relative.is_empty() {
        return Err(invalid(14));
    }
    // The cwd is reached from the held actual root, never a Host display reopen.
    checked(14, unsafe { libc::fchdir(root.as_raw_fd()) })?;
    if !relative.is_empty() {
        let relative = cpath(relative)?;
        checked(14, unsafe { libc::chdir(relative.as_ptr()) })?;
    }
    Ok(())
}

#[cfg(test)]
mod proc_mount_stream_tests {
    use super::*;

    struct Fragmented<'a>(&'a [u8], usize, bool);
    impl Read for Fragmented<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.2 {
                self.2 = false;
                return Err(io::ErrorKind::Interrupted.into());
            }
            let limit = out.len().min(self.1);
            self.0.read(&mut out[..limit])
        }
    }

    #[test]
    fn proc_mount_stream_checks_fragments_and_whole_file_limits_without_a_line_cap() {
        let prefix = b"bad 0 0 / /a  rw - tmpfs x x\n+007 0 0 / /proc rw - proc x x\n";
        let row = b"8 0 0 / /run/a\\040b\\134c rw private - proc x ";
        let mut input = [prefix.as_slice(), row.as_slice()].concat();
        input.resize(MOUNTINFO_BYTES, b'x');
        let mut seen = Vec::new();
        visit_proc_mounts(Fragmented(&input, 3, true), |id, path| {
            seen.push((id, path.to_owned()));
            Ok(())
        })
        .unwrap();
        assert_eq!(
            seen,
            vec![(7, c"/proc".to_owned()), (8, c"/run/a b\\c".to_owned())]
        );
        input.push(b'\n');
        assert!(visit_proc_mounts(Fragmented(&input, 113, false), |_, _| Ok(())).is_err());
    }

    #[test]
    fn proc_mount_stream_handles_large_nested_alias_tables_in_occurrence_order() {
        let tail = format!("/{}", "x".repeat(250)).repeat(14);
        let input = (1..=30)
            .map(|id| format!("{id} 0 0 / /run/{id}{tail} rw - proc x x\n"))
            .collect::<String>();
        assert!(input.len() > 100_000);
        let mut next = 1;
        visit_proc_mounts(Fragmented(input.as_bytes(), 97, false), |id, path| {
            assert_eq!(id, next);
            assert_eq!(path.to_bytes(), format!("/run/{id}{tail}").as_bytes());
            next += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(next, 31);
    }

    #[test]
    fn packed_proc_mounts_fit_the_maximum_stream_without_losing_occurrences() {
        let mut input = format!("2    /{}  - proc\n", "x".repeat(113))
            .as_bytes()
            .repeat(wire::MOUNTINFO_ROWS);
        assert_eq!(input.len(), MOUNTINFO_BYTES);
        let mut table = ProcMounts::new(MOUNTINFO_BYTES).unwrap();
        visit_proc_mounts(Fragmented(&input, 257, true), |_, path| table.push(path)).unwrap();
        assert_eq!(table.bytes.capacity(), MOUNTINFO_BYTES);
        let (paths, rows) = table.sorted();
        assert_eq!(rows.len(), wire::MOUNTINFO_ROWS);
        assert_eq!(paths.len(), rows.len() * 115);
        for (ordinal, row) in rows.iter().enumerate() {
            let path = proc_mount_cstr(paths, row).unwrap().to_bytes();
            assert_eq!(path.first(), Some(&b'/'));
            assert_eq!(path.len(), 114);
            assert!(path[1..].iter().all(|&byte| byte == b'x'));
            assert_eq!(usize::from(proc_mount_ordinal(row)), ordinal);
        }
        input.push(b' ');
        assert!(visit_proc_mounts(Fragmented(&input, 257, false), |_, _| Ok(())).is_err());
        let too_many = b"2    /alias  - proc\n".repeat(wire::MOUNTINFO_ROWS + 1);
        assert!(visit_proc_mounts(too_many.as_slice(), |_, _| Ok(())).is_err());

        let original = b"2    /a/child  - proc\n3    /b  - proc\n4    /a  - proc";
        let mut table = ProcMounts::new(MOUNTINFO_BYTES).unwrap();
        visit_proc_mounts(original.as_slice(), |_, path| table.push(path)).unwrap();
        let (paths, rows) = table.sorted();
        assert_eq!(
            rows.iter().map(proc_mount_ordinal).collect::<Vec<_>>(),
            [1, 2, 0],
        );
        assert!(proc_mount_covers(paths, &rows[1], b"/a/child"));
        assert!(!proc_mount_covers(paths, &rows[1], b"/ab/child"));
    }

    #[test]
    fn quoted_proc_mount_slab_refuses_equal_extent_drift_and_short_claims() {
        const PRIVATE: &[u8] = b"7 0 0 / /proc rw - proc proc rw\n";
        const FIRST: &[u8] = b"8 0 0 / /run/left rw - proc proc rw\n";
        const SECOND: &[u8] = b"9 0 0 / /run/west rw - proc proc rw\n";
        let input = [PRIVATE, FIRST, SECOND].concat();
        let quote = proc_mount_quote(Fragmented(&input, 3, true), 7, |_| Ok(())).unwrap();
        let path_bytes =
            c"/run/left".to_bytes_with_nul().len() + c"/run/west".to_bytes_with_nul().len();
        assert_eq!(quote.slab_bytes(), path_bytes + 2 * PROC_MOUNT_ROW_BYTES);
        assert_eq!(ProcMountQuote::from_words(quote.words()).unwrap(), quote);
        let mut verified = read_quoted_proc_mounts(&input[..], 7, quote).unwrap();
        assert_eq!(verified.bytes.capacity(), quote.slab_bytes());
        assert_eq!(verified.sorted().1.len(), 2);

        let drift = [PRIVATE, SECOND, FIRST].concat();
        assert_eq!(drift.len(), input.len());
        assert!(read_quoted_proc_mounts(&drift[..], 7, quote).is_err());
        let mut short = quote.words();
        short[1] -= 1;
        let short = ProcMountQuote::from_words(short).unwrap();
        assert!(read_quoted_proc_mounts(&input[..], 7, short).is_err());
        let mut foreign = quote.words();
        foreign[7] = 1;
        assert!(ProcMountQuote::from_words(foreign).is_err());
        assert!(proc_mount_quote(&input[..], 6, |_| Ok(())).is_err());

        let empty = proc_mount_quote(PRIVATE, 7, |_| Ok(())).unwrap();
        assert_eq!(empty.slab_bytes(), 0);
        assert_eq!(
            read_quoted_proc_mounts(PRIVATE, 7, empty)
                .unwrap()
                .bytes
                .capacity(),
            0
        );
        assert!(read_quoted_proc_mounts(&input[..], 7, empty).is_err());
    }

    #[test]
    fn proc_mount_stream_preserves_optional_field_and_late_read_failures() {
        for bad in [
            b"8 0 0 / /alias rw master:123 - tmpfs x x".as_slice(),
            b"8 0 0 / /alias rw missing-separator",
            b"18446744073709551616 0 0 / /proc rw - proc x x",
            b"8 0 0 /foreign /proc rw - proc x x",
        ] {
            assert!(visit_proc_mounts(Fragmented(bad, 1, false), |_, _| Ok(())).is_err());
        }
        struct FailsAfterBadRow(bool);
        impl Read for FailsAfterBadRow {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                if std::mem::replace(&mut self.0, true) {
                    Err(io::ErrorKind::BrokenPipe.into())
                } else {
                    out[..2].copy_from_slice(b"?\n");
                    Ok(2)
                }
            }
        }
        let failure = visit_proc_mounts(FailsAfterBadRow(false), |_, _| Ok(())).unwrap_err();
        assert_eq!(failure.error.kind(), io::ErrorKind::BrokenPipe);
    }
}
