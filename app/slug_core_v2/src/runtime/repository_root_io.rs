//! Private descriptor-relative repository IO. This borrows an already selected
//! root; it never discovers roots, mints source authority or owns mount leases.
//!
//! Mutation requires the caller's exclusive, quiescent workspace capability;
//! reads require that capability or a sealed generation. Component no-follow
//! walks are not a substitute for excluding concurrent rename/mount writers.
//! The owning adapter must reserve descriptor/scratch credits before calling:
//! at most three temporary descriptors and one 64 KiB read/write scratch buffer
//! (or one 8 KiB directory buffer) are live per operation. Directory callbacks borrow a bounded native name;
//! any retained capture and command-wide work/body accounting belong to callers.

use std::ffi::OsStr;
use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::io::Read;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::path::PathBuf;

use sha2::Digest;
use sha2::Sha256;

mod linux;
pub(super) use linux::visit_open_directory;

pub(super) const FILE_READ_BUFFER_BYTES: usize = 64 * 1024;
pub(super) const MIN_FILE_READ_BUFFER_BYTES: usize = 4096;
pub(super) const DIRECTORY_READ_BUFFER_BYTES: usize = 8192;
// RootIo borrows paths and passes validated components of at most 255
// bytes to nix's 1 KiB terminated-path stack buffer.
pub(super) const PATH_CONTROL_BYTES: usize = 4 * 1024
    + 3 * std::mem::size_of::<File>()
    + 3 * std::mem::size_of::<libc::stat>();

/// Local operation bounds, not physical quota or a command-wide memory receipt.
/// The path allowance is relative: the owner must first subtract display-prefix
/// bytes from its admitted absolute-path limit. No API normalizes input paths.
#[derive(Clone, Copy, Debug)]
pub(super) struct RootIoLimits {
    pub max_path_bytes: usize,
    pub max_name_bytes: usize,
    pub max_depth: usize,
    pub max_entries: usize,
    pub max_directory_name_bytes: usize,
    pub max_file_bytes: u64,
    pub max_link_bytes: usize,
}

impl RootIoLimits {
    fn validate(self) -> io::Result<Self> {
        // Archive-only complete trees have an absolute-path bound, not the
        // separate deletion walk's 256-level cap. Process owners select 64.
        // At most 2048 normal one-byte components can fit a 4096-byte path.
        if self.max_path_bytes > 4096
            || self.max_name_bytes > 255
            || self.max_depth > 2048
            || self.max_entries > 131_072
            || self.max_directory_name_bytes > 4 * 1024 * 1024
            || self.max_file_bytes > 1024 * 1024 * 1024
            || self.max_link_bytes > 4096
        {
            return Err(invalid("rooted IO bounds exceed the admitted envelope"));
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum WriteMode {
    CreateNew,
    /// Truncate an existing single-link regular file in place, or create it.
    /// No extra temporary inode or copy-on-replace allocation is introduced.
    ReplaceRegular,
}

#[derive(Clone, Copy)]
pub(super) enum RegularReplacement {
    InPlace,
    Staged,
}

pub(super) struct FileCapture {
    pub metadata: libc::stat,
    pub digest: [u8; 32],
}

/// The exact metadata compared by rooted reads. Immutability and file contents
/// remain properties of the owning capture.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct RootedFrame {
    device: libc::dev_t,
    inode: libc::ino_t,
    links: libc::nlink_t,
    pub(super) mode: libc::mode_t,
    pub(super) size: libc::off_t,
    modified: (libc::time_t, libc::c_long),
    changed: (libc::time_t, libc::c_long),
}

impl From<&libc::stat> for RootedFrame {
    fn from(stat: &libc::stat) -> Self {
        Self {
            device: stat.st_dev,
            inode: stat.st_ino,
            links: stat.st_nlink,
            mode: stat.st_mode,
            size: stat.st_size,
            modified: (stat.st_mtime, stat.st_mtime_nsec),
            changed: (stat.st_ctime, stat.st_ctime_nsec),
        }
    }
}

impl RootedFrame {
    pub(super) fn matches(&self, stat: &libc::stat) -> bool {
        *self == Self::from(stat)
    }
}

/// A borrowed IO adapter, never a retained capability in a semantic value.
pub(super) struct RootIo<'root> {
    root: &'root File,
    initial_root: libc::stat,
    limits: RootIoLimits,
    read_drain: Option<&'root RootedReadDrain>,
}

/// A caller-funded sink for rooted reads whose bytes have no consumer.
pub(super) struct RootedReadDrain(File);

impl RootedReadDrain {
    pub(super) fn open() -> io::Result<Self> {
        let sink = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NOCTTY | libc::O_NONBLOCK)
            .open("/dev/null")?;
        let frame = linux::stat(&sink)?;
        if frame.st_mode & libc::S_IFMT != libc::S_IFCHR
            || libc::major(frame.st_rdev) != 1
            || libc::minor(frame.st_rdev) != 3
        {
            return Err(invalid("rooted read drain is not the null device"));
        }
        Ok(Self(sink))
    }
}

/// An opened directory used only to start a digest on this root. The full
/// path still resolves afresh after EOF before any digest leaves this owner.
pub(super) struct DigestParent<'io, 'root> {
    source: &'io RootIo<'root>,
    directory: File,
}

impl DigestParent<'_, '_> {
    pub(super) fn digest_file(
        &self,
        relative: &Path,
        active: &dyn Fn() -> bool,
        buffer: &mut [u8; FILE_READ_BUFFER_BYTES],
    ) -> io::Result<FileCapture> {
        self.source
            .read_file_digest(relative, active, Some(&self.directory), buffer, |_| Ok(()))
    }
}

impl<'root> RootIo<'root> {
    pub fn new(root: &'root File, limits: RootIoLimits) -> io::Result<Self> {
        let limits = limits.validate()?;
        let initial_root = linux::stat(root)?;
        if initial_root.st_mode & libc::S_IFMT != libc::S_IFDIR {
            return Err(invalid("repository root descriptor is not a directory"));
        }
        Ok(Self {
            root,
            initial_root,
            limits,
            read_drain: None,
        })
    }

    pub(super) fn with_read_drain(mut self, drain: &'root RootedReadDrain) -> Self {
        self.read_drain = Some(drain);
        self
    }

    pub fn root_stat(&self) -> io::Result<libc::stat> {
        let current = linux::stat(self.root)?;
        if current.st_dev != self.initial_root.st_dev
            || current.st_ino != self.initial_root.st_ino
            || current.st_mode & libc::S_IFMT != libc::S_IFDIR
        {
            return Err(stale());
        }
        Ok(current)
    }

    /// Admit declared logical payload before opening/truncating a destination.
    /// Streaming adapters must also enforce this amount while copying bytes.
    pub fn admit_file_size(&self, size: u64) -> io::Result<()> {
        if size > self.limits.max_file_bytes {
            return Err(limit());
        }
        Ok(())
    }

    fn validate_path<'path>(
        &self,
        relative: &'path Path,
        root_allowed: bool,
    ) -> io::Result<&'path [u8]> {
        let bytes = relative.as_os_str().as_bytes();
        if bytes.is_empty() && root_allowed {
            return Ok(bytes);
        }
        if bytes.is_empty() || bytes.len() > self.limits.max_path_bytes || bytes.contains(&0) {
            return Err(invalid("invalid rooted relative path"));
        }
        let mut depth = 0usize;
        for name in bytes.split(|byte| *byte == b'/') {
            if name.is_empty()
                || name == b"."
                || name == b".."
                || name.len() > self.limits.max_name_bytes
            {
                return Err(invalid("rooted path requires bounded normal components"));
            }
            depth = depth.checked_add(1).ok_or_else(limit)?;
            if depth > self.limits.max_depth {
                return Err(limit());
            }
        }
        Ok(bytes)
    }

    fn same_device(&self, metadata: &libc::stat) -> io::Result<()> {
        if metadata.st_dev != self.initial_root.st_dev {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        Ok(())
    }

    fn directory(&self, relative: &Path) -> io::Result<File> {
        let bytes = self.validate_path(relative, true)?;
        self.root_stat()?;
        // Open a new file description, rather than dup: enumeration must not
        // change the root descriptor's offset or another reader's offset.
        let mut current = linux::directory(self.root, c".")?;
        for component in bytes
            .split(|byte| *byte == b'/')
            .filter(|name| !name.is_empty())
        {
            let next = linux::directory(&current, Path::new(OsStr::from_bytes(component)))?;
            self.same_device(&linux::stat(&next)?)?;
            current = next;
        }
        Ok(current)
    }

    /// Credited native source acquisition may pin a directory below its already
    /// authenticated Host anchor. Every intermediate component is no-follow.
    pub fn open_directory(&self, relative: &Path) -> io::Result<File> {
        self.directory(relative)
    }

    fn split_parent<'path>(&self, relative: &'path Path) -> io::Result<(&'path Path, &'path Path)> {
        let bytes = self.validate_path(relative, false)?;
        let (parent, name) = match bytes.iter().rposition(|byte| *byte == b'/') {
            Some(index) => (&bytes[..index], &bytes[index + 1..]),
            None => (&b""[..], bytes),
        };
        Ok((
            Path::new(OsStr::from_bytes(parent)),
            Path::new(OsStr::from_bytes(name)),
        ))
    }

    fn parent<'path>(&self, relative: &'path Path) -> io::Result<(File, &'path Path)> {
        let (parent, name) = self.split_parent(relative)?;
        Ok((self.directory(parent)?, name))
    }

    /// Empty relative path denotes the actual root descriptor itself.
    pub fn lstat(&self, relative: &Path) -> io::Result<libc::stat> {
        if self.validate_path(relative, true)?.is_empty() {
            return self.root_stat();
        }
        let (parent, name) = self.parent(relative)?;
        let metadata = linux::lstat(&parent, name)?;
        self.same_device(&metadata)?;
        Ok(metadata)
    }

    /// Verify each immediate child through one freshly opened directory, then
    /// resolve the directory's name again from the root before accepting it.
    pub(super) fn verify_framed_children<'rows>(
        &self,
        relative: &Path,
        expected: &RootedFrame,
        children: impl IntoIterator<Item = (&'rows Path, &'rows RootedFrame)>,
        active: &dyn Fn() -> bool,
    ) -> io::Result<bool> {
        check_active(active)?;
        let directory = self.directory(relative)?;
        if !expected.matches(&linux::stat(&directory)?) {
            return Ok(false);
        }
        for (path, frame) in children {
            check_active(active)?;
            let (parent, name) = self.split_parent(path)?;
            if parent != relative {
                return Err(invalid("rooted frame is not an immediate child"));
            }
            let metadata = linux::lstat(&directory, name)?;
            self.same_device(&metadata)?;
            if !frame.matches(&metadata) {
                return Ok(false);
            }
        }
        check_active(active)?;
        if !expected.matches(&linux::stat(&directory)?) {
            return Ok(false);
        }
        drop(directory);
        Ok(expected.matches(&self.lstat(relative)?))
    }

    /// The caller supplies max_link_bytes+1 scratch so exact and truncated
    /// targets are distinguishable without an allocation or unbounded retry.
    pub fn read_link<'buffer>(
        &self,
        relative: &Path,
        buffer: &'buffer mut [u8],
    ) -> io::Result<&'buffer [u8]> {
        self.read_link_kernel(relative, None, buffer)
            .map(|target| target.expect("link read has no expected frame"))
    }

    pub(super) fn read_framed_link<'buffer>(
        &self,
        relative: &Path,
        expected: &RootedFrame,
        buffer: &'buffer mut [u8],
    ) -> io::Result<Option<&'buffer [u8]>> {
        self.read_link_kernel(relative, Some(expected), buffer)
    }

    fn read_link_kernel<'buffer>(
        &self,
        relative: &Path,
        expected: Option<&RootedFrame>,
        buffer: &'buffer mut [u8],
    ) -> io::Result<Option<&'buffer [u8]>> {
        let needed = self
            .limits
            .max_link_bytes
            .checked_add(1)
            .ok_or_else(limit)?;
        if buffer.len() < needed {
            return Err(invalid("readlink scratch lacks the overflow byte"));
        }
        let (parent, name) = self.parent(relative)?;
        let before = linux::lstat(&parent, name)?;
        self.same_device(&before)?;
        if expected.is_some_and(|frame| !frame.matches(&before)) {
            return Ok(None);
        }
        if before.st_mode & libc::S_IFMT != libc::S_IFLNK {
            return Err(invalid("readlink target is not a literal link"));
        }
        let count = linux::read_link(&parent, name, &mut buffer[..needed])?;
        if count > self.limits.max_link_bytes {
            return Err(limit());
        }
        if !unchanged(&before, &linux::lstat(&parent, name)?) {
            return Err(stale());
        }
        Ok(Some(&buffer[..count]))
    }

    /// Visits immediate child names and no-follow metadata. Order is native;
    /// deterministic retained ordering belongs to the bounded caller capture.
    /// Entry/name limits are checked before metadata IO or invoking the visitor.
    #[inline(never)] // Keep the enumeration buffer out of other operation frames.
    pub fn read_directory(
        &self,
        relative: &Path,
        active: &dyn Fn() -> bool,
        visitor: impl FnMut(&OsStr, &libc::stat) -> io::Result<()>,
    ) -> io::Result<()> {
        self.read_directory_kernel(relative, None, active, visitor)
            .map(|_| ())
    }

    /// Check the discovered directory frame before visiting children. The
    /// snapshot owner rechecks every pathname after capture.
    pub(super) fn read_framed_directory(
        &self,
        relative: &Path,
        expected: &RootedFrame,
        active: &dyn Fn() -> bool,
        visitor: impl FnMut(&OsStr, &libc::stat) -> io::Result<()>,
    ) -> io::Result<bool> {
        self.read_directory_kernel(relative, Some(expected), active, visitor)
    }

    fn read_directory_kernel(
        &self,
        relative: &Path,
        expected: Option<&RootedFrame>,
        active: &dyn Fn() -> bool,
        mut visitor: impl FnMut(&OsStr, &libc::stat) -> io::Result<()>,
    ) -> io::Result<bool> {
        check_active(active)?;
        let directory = self.directory(relative)?;
        let before = linux::stat(&directory)?;
        if expected.is_some_and(|frame| !frame.matches(&before)) {
            return Ok(false);
        }
        let prefix = relative.as_os_str().as_bytes();
        let depth = if prefix.is_empty() {
            0
        } else {
            prefix.split(|b| *b == b'/').count()
        };
        let mut entries = 0usize;
        let mut name_bytes = 0usize;
        linux::read_directory(&directory, |name| {
            check_active(active)?;
            let bytes = name.to_bytes();
            if bytes.is_empty() || bytes.len() > self.limits.max_name_bytes || bytes.contains(&b'/')
            {
                return Err(invalid("invalid rooted directory entry name"));
            }
            let child_bytes = prefix
                .len()
                .checked_add(usize::from(!prefix.is_empty()))
                .and_then(|length| length.checked_add(bytes.len()))
                .ok_or_else(limit)?;
            if child_bytes > self.limits.max_path_bytes || depth + 1 > self.limits.max_depth {
                return Err(limit());
            }
            entries = entries.checked_add(1).ok_or_else(limit)?;
            name_bytes = name_bytes.checked_add(bytes.len()).ok_or_else(limit)?;
            if entries > self.limits.max_entries
                || name_bytes > self.limits.max_directory_name_bytes
            {
                return Err(limit());
            }
            let metadata = linux::lstat(&directory, name)?;
            self.same_device(&metadata)?;
            visitor(OsStr::from_bytes(bytes), &metadata)
        })?;
        check_active(active)?;
        if !unchanged(&before, &linux::stat(&directory)?) {
            return Err(stale());
        }
        Ok(true)
    }

    /// The returned descriptor stays internal to native IO. Its outer native
    /// reader must retain the backing lease and reserve its descriptor credit.
    pub fn open_read_regular(&self, relative: &Path) -> io::Result<File> {
        let (parent, name) = self.parent(relative)?;
        self.open_read_regular_at(&parent, name)
    }

    fn open_read_regular_at(&self, parent: &File, name: &Path) -> io::Result<File> {
        self.check_regular_metadata(&linux::lstat(parent, name)?)?;
        let file = linux::open_regular(parent, name, false, None)?;
        let opened = self.check_regular(&file)?;
        if !unchanged(&opened, &linux::lstat(parent, name)?) {
            return Err(stale());
        }
        Ok(file)
    }

    /// Verify a freshly opened no-follow regular file against an earlier
    /// frame. This supplies metadata evidence only; the sealed caller owns
    /// the proof of immutability and previous raw SHA-256.
    pub(super) fn verify_regular_frame(
        &self,
        relative: &Path,
        expected: &RootedFrame,
        active: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        check_active(active)?;
        let file = self.open_read_regular(relative)?;
        let opened = self.check_regular(&file)?;
        self.admit_file_size(u64::try_from(opened.st_size).map_err(|_| limit())?)?;
        if !expected.matches(&opened)
            || !expected.matches(&self.lstat(relative)?)
            || !expected.matches(&self.check_regular(&file)?)
        {
            return Err(stale());
        }
        check_active(active)
    }

    fn check_regular(&self, file: &File) -> io::Result<libc::stat> {
        let metadata = linux::stat(file)?;
        self.check_regular_metadata(&metadata)?;
        Ok(metadata)
    }

    fn check_regular_metadata(&self, metadata: &libc::stat) -> io::Result<()> {
        self.same_device(metadata)?;
        if metadata.st_mode & libc::S_IFMT != libc::S_IFREG || metadata.st_nlink != 1 {
            return Err(invalid("rooted file must be regular with one link"));
        }
        Ok(())
    }

    /// Stream actual bytes through a caller-owned credited capture, computing
    /// SHA-256 over those same bytes. Regularity, size, EOF, pathname association
    /// and opened-file identity must all remain stable before success.
    #[inline(never)] // Keep the 64 KiB block out of callers on fixed worker stacks.
    pub fn read_file(
        &self,
        relative: &Path,
        active: &dyn Fn() -> bool,
        capture: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<FileCapture> {
        self.read_file_with_buffer(relative, active, &mut [0; FILE_READ_BUFFER_BYTES], capture)
    }

    pub(super) fn read_file_with_buffer(
        &self,
        relative: &Path,
        active: &dyn Fn() -> bool,
        buffer: &mut [u8],
        capture: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<FileCapture> {
        self.read_file_digest(relative, active, None, buffer, capture)
    }

    pub(super) fn open_digest_parent(
        &self,
        relative: &Path,
        active: &dyn Fn() -> bool,
    ) -> io::Result<DigestParent<'_, 'root>> {
        check_active(active)?;
        Ok(DigestParent {
            source: self,
            directory: self.directory(relative)?,
        })
    }

    fn read_file_digest(
        &self,
        relative: &Path,
        active: &dyn Fn() -> bool,
        parent: Option<&File>,
        buffer: &mut [u8],
        capture: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<FileCapture> {
        let (metadata, digest) = self
            .read_file_kernel::<true>(relative, active, parent, None, buffer, capture)?
            .expect("digest read has no expected frame");
        Ok(FileCapture {
            metadata,
            digest: digest.ok_or_else(|| invalid("required rooted digest was not derived"))?,
        })
    }

    /// Stream complete actual file contents with the same admission, EOF and
    /// opened/named-frame checks, returning authenticated metadata only.
    // Snapshot comparison and fresh capture use this on separate branches. The
    // read block must be live only on the branch that enters the read.
    #[inline(never)]
    pub fn read_file_contents(
        &self,
        relative: &Path,
        active: &dyn Fn() -> bool,
        capture: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<libc::stat> {
        self.read_file_contents_with_buffer(
            relative, active, &mut [0; FILE_READ_BUFFER_BYTES], capture,
        )
    }

    pub(super) fn read_file_contents_with_buffer(
        &self,
        relative: &Path,
        active: &dyn Fn() -> bool,
        buffer: &mut [u8],
        capture: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<libc::stat> {
        self.read_file_kernel::<false>(relative, active, None, None, buffer, capture)
            .map(|result| result.expect("content read has no expected frame").0)
    }

    /// Check the discovered snapshot frame on the opened file before passing
    /// bytes to a consumer. The ordinary EOF and fresh pathname checks still
    /// attest that same descriptor at completion.
    #[inline(never)]
    pub(super) fn read_framed_file_contents(
        &self,
        relative: &Path,
        expected: &RootedFrame,
        active: &dyn Fn() -> bool,
        capture: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<bool> {
        self.read_file_kernel::<false>(
            relative,
            active,
            None,
            Some(expected),
            &mut [0; FILE_READ_BUFFER_BYTES],
            capture,
        )
        .map(|result| result.is_some())
    }

    /// Drain a current framed file through EOF without a userspace copy.
    /// The caller has independently proved the bytes may be discarded.
    /// Return no result when the optional kernel route cannot be used.
    pub(super) fn try_drain_framed_file(
        &self,
        relative: &Path,
        expected: &RootedFrame,
        active: &dyn Fn() -> bool,
    ) -> io::Result<Option<()>> {
        let Some(drain) = self.read_drain else {
            return Ok(None);
        };
        if expected.size < FILE_READ_BUFFER_BYTES as libc::off_t {
            return Ok(None);
        }
        check_active(active)?;
        let mut file = self.open_read_regular(relative)?;
        let before = self.check_regular(&file)?;
        let size = u64::try_from(before.st_size).map_err(|_| limit())?;
        self.admit_file_size(size)?;
        if !expected.matches(&before) {
            return Ok(None);
        }

        let mut remaining = size;
        while remaining != 0 {
            check_active(active)?;
            let length = remaining.min(FILE_READ_BUFFER_BYTES as u64) as usize;
            // SAFETY: both descriptors are live, with a private rooted read
            // position and a validated null sink. A null offset advances the
            // input descriptor just as a successful buffered read does.
            let count = unsafe {
                libc::sendfile(
                    drain.0.as_raw_fd(),
                    file.as_raw_fd(),
                    std::ptr::null_mut(),
                    length,
                )
            };
            if count == -1 {
                let error = io::Error::last_os_error();
                if remaining == size
                    && matches!(
                        error.raw_os_error(),
                        Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
                    )
                {
                    return Ok(None);
                }
                return Err(error);
            }
            if count == 0 {
                return Err(stale());
            }
            #[cfg(test)]
            read_work_for_test::record_chunk(false, count as usize, false);
            remaining -= count as u64;
        }
        self.finish_regular_read(relative, &mut file, &before, active)?;
        Ok(Some(()))
    }

    fn read_file_kernel<const DERIVE_DIGEST: bool>(
        &self,
        relative: &Path,
        active: &dyn Fn() -> bool,
        parent: Option<&File>,
        expected: Option<&RootedFrame>,
        buffer: &mut [u8],
        mut capture: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<Option<(libc::stat, Option<[u8; 32]>)>> {
        if buffer.is_empty() || buffer.len() > FILE_READ_BUFFER_BYTES {
            return Err(invalid("invalid rooted file read buffer"));
        }
        check_active(active)?;
        let mut file = if let Some(parent) = parent {
            let (_, name) = self.split_parent(relative)?;
            self.open_read_regular_at(parent, name)?
        } else {
            self.open_read_regular(relative)?
        };
        let before = self.check_regular(&file)?;
        if expected.is_some_and(|expected| !expected.matches(&before)) {
            return Ok(None);
        }
        let mut remaining = u64::try_from(before.st_size).map_err(|_| limit())?;
        self.admit_file_size(remaining)?;
        // Only a digest-returning API requests SHA; both result classes retain
        // the same complete byte stream and opened/named-frame checks.
        let mut digest = DERIVE_DIGEST.then(Sha256::new);
        while remaining != 0 {
            check_active(active)?;
            let length = usize::try_from(remaining.min(buffer.len() as u64)).unwrap();
            let count = file.read(&mut buffer[..length])?;
            if count == 0 {
                return Err(stale());
            }
            #[cfg(test)]
            read_work_for_test::record_chunk(DERIVE_DIGEST, count, digest.is_some());
            if let Some(digest) = &mut digest {
                digest.update(&buffer[..count]);
            }
            capture(&buffer[..count])?;
            remaining -= count as u64;
        }
        self.finish_regular_read(relative, &mut file, &before, active)?;
        Ok(Some((
            before,
            digest.map(|digest| digest.finalize().into()),
        )))
    }

    fn finish_regular_read(
        &self,
        relative: &Path,
        file: &mut File,
        before: &libc::stat,
        active: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        check_active(active)?;
        if file.read(&mut [0u8; 1])? != 0
            || !unchanged(before, &self.check_regular(file)?)
            || !unchanged(before, &self.lstat(relative)?)
        {
            return Err(stale());
        }
        check_active(active)
    }

    pub fn digest_file(
        &self,
        relative: &Path,
        active: &dyn Fn() -> bool,
    ) -> io::Result<FileCapture> {
        self.read_file(relative, active, |_| Ok(()))
    }

    /// Ensure normal directory components, never traversing an existing link.
    /// mkdirat honors the current umask, like the existing Path adapter.
    /// Existing directory modes are preserved. No mutation of the root mode.
    pub fn ensure_directory(&self, relative: &Path, mode: u32) -> io::Result<()> {
        self.ensure_directory_open(relative, mode).map(drop)
    }

    fn ensure_directory_open(&self, relative: &Path, mode: u32) -> io::Result<File> {
        let mode = checked_mode(mode)?;
        let bytes = self.validate_path(relative, true)?;
        self.root_stat()?;
        let mut current = linux::directory(self.root, c".")?;
        for component in bytes
            .split(|byte| *byte == b'/')
            .filter(|name| !name.is_empty())
        {
            let name = Path::new(OsStr::from_bytes(component));
            let next = linux::ensure_directory(&current, name, mode)?;
            self.same_device(&linux::stat(&next)?)?;
            current = next;
        }
        Ok(current)
    }

    /// Prepare the parent and create the regular leaf under the caller's
    /// exclusive mutation lease, using the directory just opened by the walk.
    pub(super) fn create_regular_with_parents(
        &self,
        relative: &Path,
        parent_mode: u32,
    ) -> io::Result<File> {
        let (parent, name) = self.split_parent(relative)?;
        let parent = self.ensure_directory_open(parent, parent_mode)?;
        self.open_write_regular_at(&parent, name, WriteMode::CreateNew)
    }

    /// Streaming archive adapter: opens without O_TRUNC, verifies a single-link
    /// regular file, then truncates. The caller owns decoded/physical/write
    /// budgets, cancellation and FileTimes on the returned File; this method
    /// does not bound arbitrary subsequent writes performed by that caller.
    pub fn open_write_regular(&self, relative: &Path, mode: WriteMode) -> io::Result<File> {
        let (parent, name) = self.parent(relative)?;
        self.open_write_regular_at(&parent, name, mode)
    }

    /// Select the write strategy for an already admitted root FD. Filesystem
    /// type selects IO behavior only. Mount authority stays with the caller.
    pub(super) fn regular_replacement(&self) -> io::Result<RegularReplacement> {
        use nix::sys::statfs::OVERLAYFS_SUPER_MAGIC;
        use nix::sys::statfs::fstatfs;

        Ok(
            if fstatfs(self.root)?.filesystem_type() == OVERLAYFS_SUPER_MAGIC {
                RegularReplacement::Staged
            } else {
                RegularReplacement::InPlace
            },
        )
    }

    /// Finish a whole-file write before publishing a private overlay
    /// replacement. Opening the old overlay inode writable would copy up
    /// its entire body before the writer could truncate it.
    /// A parent mode creates missing directories and reuses the prepared
    /// parent for the initial leaf operation.
    pub(super) fn write_complete_regular<E>(
        &self,
        relative: &Path,
        replacement: RegularReplacement,
        parent_mode: Option<u32>,
        active: &dyn Fn() -> bool,
        io_error: impl Fn(io::Error) -> E,
        write: impl FnOnce(&mut File) -> Result<(), E>,
    ) -> Result<File, E> {
        check_active(active).map_err(&io_error)?;
        let (parent, name) = self.split_parent(relative).map_err(&io_error)?;
        let parent = match parent_mode {
            Some(mode) => {
                let parent = self
                    .ensure_directory_open(parent, mode)
                    .map_err(&io_error)?;
                check_active(active).map_err(&io_error)?;
                parent
            }
            None => self.directory(parent).map_err(&io_error)?,
        };
        let mode = if matches!(replacement, RegularReplacement::Staged) {
            match linux::lstat(&parent, name) {
                Ok(before) => {
                    self.check_regular_metadata(&before).map_err(&io_error)?;
                    drop(parent);
                    let (name, mut file) = self
                        .stage_regular_replacement(
                            relative,
                            ".slug-repository-write-",
                            || check_active(active).map_err(&io_error),
                            &io_error,
                        )?
                        .ok_or_else(|| io_error(limit()))?;
                    write(&mut file)?;
                    check_active(active).map_err(&io_error)?;
                    if !self
                        .replace_regular(&name, relative, &file, &before)
                        .map_err(&io_error)?
                    {
                        return Err(io_error(stale()));
                    }
                    return Ok(file);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => WriteMode::CreateNew,
                Err(error) => return Err(io_error(error)),
            }
        } else {
            WriteMode::ReplaceRegular
        };
        let mut file = self
            .open_write_regular_at(&parent, name, mode)
            .map_err(&io_error)?;
        drop(parent);
        write(&mut file)?;
        Ok(file)
    }

    fn open_write_regular_at(
        &self,
        parent: &File,
        name: &Path,
        mode: WriteMode,
    ) -> io::Result<File> {
        match linux::lstat(parent, name) {
            Ok(metadata) => self.check_regular_metadata(&metadata)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let file = linux::open_regular(parent, name, true, Some(mode))?;
        let opened = self.check_regular(&file)?;
        if !unchanged(&opened, &linux::lstat(parent, name)?) {
            return Err(stale());
        }
        file.set_len(0)?;
        Ok(file)
    }

    /// Change mode on an FD just opened by this adapter. This is an internal
    /// native helper, not a source/membership authority factory.
    pub fn chmod_regular(&self, file: &File, mode: u32) -> io::Result<()> {
        self.check_regular(file)?;
        linux::chmod(file, checked_mode(mode)?)
    }

    /// Convenience replacement for already captured file/template bytes. Errors
    /// can leave a partial mutation; the caller must discard that generation.
    /// Stream a preadmitted logical body without materializing a full file.
    /// Mode and size are checked before opening/truncation, as in write_file.
    pub fn write_file_chunks(
        &self,
        relative: &Path,
        length: u64,
        mode: u32,
        write_mode: WriteMode,
        active: &dyn Fn() -> bool,
        produce: impl FnOnce(&mut dyn FnMut(&[u8]) -> io::Result<()>) -> io::Result<()>,
    ) -> io::Result<()> {
        let mode = checked_mode(mode)?;
        self.admit_file_size(length)?;
        check_active(active)?;
        let write = |file: &mut File| -> io::Result<()> {
            let mut written = 0u64;
            produce(&mut |chunk| {
                if chunk.len() > 64 * 1024 {
                    return Err(limit());
                }
                let next = written
                    .checked_add(chunk.len() as u64)
                    .filter(|n| *n <= length)
                    .ok_or_else(limit)?;
                let mut remaining = chunk;
                while !remaining.is_empty() {
                    check_active(active)?;
                    let count = file.write(remaining)?;
                    if count == 0 {
                        return Err(io::Error::from(io::ErrorKind::WriteZero));
                    }
                    remaining = &remaining[count..];
                }
                written = next;
                Ok(())
            })?;
            check_active(active)?;
            if written != length {
                return Err(stale());
            }
            self.chmod_regular(file, mode)
        };
        let file = match write_mode {
            WriteMode::CreateNew => {
                let mut file = self.open_write_regular(relative, write_mode)?;
                write(&mut file)?;
                file
            }
            WriteMode::ReplaceRegular => self.write_complete_regular(
                relative,
                self.regular_replacement()?,
                None,
                active,
                io::Error::from,
                write,
            )?,
        };
        let opened = self.check_regular(&file)?;
        if opened.st_size < 0
            || opened.st_size as u64 != length
            || !unchanged(&opened, &self.lstat(relative)?)
        {
            return Err(stale());
        }
        Ok(())
    }

    pub fn write_file(
        &self,
        relative: &Path,
        bytes: &[u8],
        mode: u32,
        write_mode: WriteMode,
        active: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        self.write_file_chunks(
            relative,
            bytes.len() as u64,
            mode,
            write_mode,
            active,
            |put| bytes.chunks(FILE_READ_BUFFER_BYTES).try_for_each(put),
        )
    }

    /// Install a new literal relative link without following its destination.
    /// The caller owns complete-tree membership and immutable-source policy.
    /// Absolute or lexically escaping targets never reach the syscall.
    pub fn symlink_relative(&self, relative: &Path, target: &Path) -> io::Result<()> {
        self.validate_path(relative, false)?;
        let bytes = target.as_os_str().as_bytes();
        if bytes.is_empty()
            || bytes.len() > self.limits.max_link_bytes
            || bytes.contains(&0)
            || target.is_absolute()
        {
            return Err(invalid("invalid rooted literal link"));
        }
        let mut depth = relative.parent().map_or(0, |p| p.components().count());
        for component in target.components() {
            match component {
                std::path::Component::Normal(name)
                    if name.as_bytes().len() <= self.limits.max_name_bytes =>
                {
                    depth = depth.checked_add(1).ok_or_else(limit)?;
                    if depth > self.limits.max_depth {
                        return Err(limit());
                    }
                }
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    depth = depth
                        .checked_sub(1)
                        .ok_or_else(|| invalid("rooted link escapes root"))?;
                }
                _ => return Err(invalid("invalid rooted link component")),
            }
        }
        let (parent, name) = self.parent(relative)?;
        linux::symlink(&parent, name, target)?;
        let mut actual = [0u8; 4097];
        if self.read_link(relative, &mut actual)? != bytes {
            return Err(stale());
        }
        Ok(())
    }

    /// Install an absolute literal whose own/current-Source membership was
    /// admitted by the closed native prefix owner. Destination components stay
    /// nofollow; this creates no general absolute-link or traversal authority.
    pub fn symlink_validated_absolute(
        &self,
        relative: &Path,
        proof: &super::repository_physical_root::ValidatedAbsoluteLink<'_>,
    ) -> io::Result<()> {
        self.validate_path(relative, false)?;
        let target = proof.literal();
        let bytes = target.as_os_str().as_bytes();
        if !target.is_absolute()
            || bytes.is_empty()
            || bytes.len() > self.limits.max_link_bytes
            || bytes.contains(&0)
        {
            return Err(invalid("invalid admitted absolute link"));
        }
        let (parent, name) = self.parent(relative)?;
        linux::symlink(&parent, name, target)?;
        let mut actual = [0u8; 4097];
        if self.read_link(relative, &mut actual)? != bytes {
            return Err(stale());
        }
        Ok(())
    }

    /// Allocate a fresh inode in the private root. Root-level staging keeps
    /// the temporary name independent of the target's path length and depth.
    /// All existing node kinds occupy a slot. Failed callers discard the root.
    pub(super) fn stage_regular_replacement<E>(
        &self,
        target: &Path,
        prefix: &str,
        check: impl Fn() -> Result<(), E>,
        io_error: impl Fn(io::Error) -> E,
    ) -> Result<Option<(PathBuf, File)>, E> {
        for index in 0..8192 {
            check()?;
            let name = PathBuf::from(format!("{prefix}{index:04x}"));
            if name == target {
                continue;
            }
            match self.lstat(&name) {
                Ok(_) => continue,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_error(error)),
            }
            match self.open_write_regular(&name, WriteMode::CreateNew) {
                Ok(file) => return Ok(Some((name, file))),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(io_error(error)),
            }
        }
        Ok(None)
    }

    /// Commit the exact staged inode if the target still has its prior frame.
    /// Check both names relative to the same FDs used by the rename.
    pub(super) fn replace_regular(
        &self,
        staged: &Path,
        target: &Path,
        file: &File,
        expected: &libc::stat,
    ) -> io::Result<bool> {
        let opened = self.check_regular(file)?;
        let (from_parent, from) = self.parent(staged)?;
        let (to_parent, to) = self.parent(target)?;
        if !unchanged(&opened, &linux::lstat(&from_parent, from)?) {
            return Err(stale());
        }
        let current = linux::lstat(&to_parent, to)?;
        if !unchanged(expected, &current) {
            return Ok(false);
        }
        self.check_regular_metadata(&current)?;
        linux::rename(&from_parent, from, &to_parent, to)?;
        let moved = linux::stat(file)?;
        if opened.st_dev != moved.st_dev
            || opened.st_ino != moved.st_ino
            || opened.st_mode != moved.st_mode
            || opened.st_size != moved.st_size
            || !unchanged(&moved, &linux::lstat(&to_parent, to)?)
        {
            return Err(stale());
        }
        Ok(true)
    }

    /// Remove the named file/link itself; never follow its literal target.
    pub fn unlink(&self, relative: &Path) -> io::Result<()> {
        let (parent, name) = self.parent(relative)?;
        let metadata = linux::lstat(&parent, name)?;
        self.same_device(&metadata)?;
        match metadata.st_mode & libc::S_IFMT {
            libc::S_IFREG if metadata.st_nlink == 1 => {}
            libc::S_IFLNK => {}
            _ => return Err(invalid("unlink requires an admitted regular file or link")),
        }
        linux::unlink(&parent, name, false)
    }

    /// Remove one empty normal directory. Recursive deletion belongs to the
    /// caller's explicitly bounded traversal; an empty path can never remove root.
    pub fn remove_directory(&self, relative: &Path) -> io::Result<()> {
        let (parent, name) = self.parent(relative)?;
        let metadata = linux::lstat(&parent, name)?;
        self.same_device(&metadata)?;
        if metadata.st_mode & libc::S_IFMT != libc::S_IFDIR {
            return Err(invalid("rmdir target is not a directory"));
        }
        linux::unlink(&parent, name, true)
    }

    pub fn set_mode(&self, relative: &Path, mode: u32) -> io::Result<()> {
        let mode = checked_mode(mode)?;
        let metadata = self.lstat(relative)?;
        let file = match metadata.st_mode & libc::S_IFMT {
            libc::S_IFDIR => self.directory(relative)?,
            libc::S_IFREG => self.open_read_regular(relative)?,
            _ => return Err(invalid("mode change requires a real directory or file")),
        };
        if !unchanged(&metadata, &linux::stat(&file)?) {
            return Err(stale());
        }
        linux::chmod(&file, mode)
    }
}

pub(super) fn unchanged(before: &libc::stat, after: &libc::stat) -> bool {
    RootedFrame::from(before).matches(after)
}

fn checked_mode(mode: u32) -> io::Result<u32> {
    if mode & !0o777 != 0 {
        return Err(invalid("special repository mode bits are unsupported"));
    }
    Ok(mode)
}

fn check_active(active: &dyn Fn() -> bool) -> io::Result<()> {
    if !active() {
        return Err(io::Error::from(io::ErrorKind::Interrupted));
    }
    Ok(())
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn limit() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "rooted IO operation exceeds its bound",
    )
}

fn stale() -> io::Error {
    io::Error::from_raw_os_error(libc::ESTALE)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "repository_root_io/read_work_for_test.rs"]
pub(crate) mod read_work_for_test;

#[cfg(test)]
#[path = "repository_root_io/framed_stream_tests.rs"]
mod framed_stream_tests;
