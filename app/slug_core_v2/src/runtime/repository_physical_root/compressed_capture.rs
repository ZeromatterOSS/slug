//! One command's verified compressed archive, with backing paid until FD drop.
use std::fs::Metadata;
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::os::unix::fs::MetadataExt;

use sha2::Digest;
use sha2::Sha256;

use super::*;

const CHUNK_BYTES: usize = 64 * 1024;
const SEALS: libc::c_int =
    libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;

struct Backing {
    // The anonymous file closes before its native descriptor and storage credit.
    file: File,
    _control: ResourceCredit,
    _storage: ResourceCredit,
}

pub(super) struct CompressedCapture {
    backing: Backing,
    frame: Metadata,
    digest: [u8; 32],
    scope: Arc<SourceServiceScope>,
}

impl CompressedCapture {
    // The caller already holds the existing full compressed capture allowance.
    pub(super) fn open_writer() -> io::Result<File> {
        let fd = unsafe {
            libc::memfd_create(
                c"slug-compressed-archive".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: memfd_create returned a new owned descriptor.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    pub(super) fn finish(
        file: File,
        expected: Option<[u8; 32]>,
        limit: u64,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        control: ResourceCredit,
        storage: ResourceCredit,
    ) -> Result<Self, PhysicalRootError> {
        let backing = Backing {
            file,
            _control: control,
            _storage: storage,
        };
        check(scope, active)?;
        let fd = backing.file.as_raw_fd();
        if unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, SEALS) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        let frame = sealed_frame(&backing.file)?;
        if frame.len() > limit {
            return Err(PhysicalRootError::Snapshot);
        }
        let digest = hash_frame(&backing.file, &frame, scope, active)?;
        if expected.is_some_and(|expected| expected != digest) {
            return Err(PhysicalRootError::Snapshot);
        }
        Ok(Self {
            backing,
            frame,
            digest,
            scope: scope.clone(),
        })
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(super) fn verified_file(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<&File, PhysicalRootError> {
        if !Arc::ptr_eq(&self.scope, scope) {
            return Err(PhysicalRootError::SourceService(
                SourceServiceError::ForeignScope,
            ));
        }
        check(scope, active)?;
        let file = &self.backing.file;
        if !same_frame(&self.frame, &sealed_frame(file)?) {
            return Err(PhysicalRootError::Snapshot);
        }
        check(scope, active)?;
        Ok(file)
    }
}

fn sealed_frame(file: &File) -> Result<Metadata, PhysicalRootError> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 0 {
        return Err(PhysicalRootError::Snapshot);
    }
    let seals = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GET_SEALS) };
    if seals < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if seals & SEALS != SEALS {
        return Err(PhysicalRootError::Snapshot);
    }
    Ok(metadata)
}

fn same_frame(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.mode() == b.mode()
        && a.nlink() == b.nlink()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

fn hash_frame(
    file: &File,
    frame: &Metadata,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<[u8; 32], PhysicalRootError> {
    let mut buffer = [0u8; CHUNK_BYTES];
    let mut offset = 0u64;
    let mut hash = Sha256::new();
    loop {
        check(scope, active)?;
        let remaining = frame.len() - offset;
        let requested = remaining.min(CHUNK_BYTES as u64).max(1) as usize;
        let count = match file.read_at(&mut buffer[..requested], offset) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        check(scope, active)?;
        if count == 0 {
            if offset != frame.len() {
                return Err(PhysicalRootError::Snapshot);
            }
            break;
        }
        if count as u64 > remaining {
            return Err(PhysicalRootError::Snapshot);
        }
        offset += count as u64;
        hash.update(&buffer[..count]);
        #[cfg(test)]
        crate::runtime::repository_archive_checksum::work_for_test::record_verified(count);
    }
    if !same_frame(frame, &sealed_frame(file)?) {
        return Err(PhysicalRootError::Snapshot);
    }
    check(scope, active)?;
    Ok(hash.finalize().into())
}
