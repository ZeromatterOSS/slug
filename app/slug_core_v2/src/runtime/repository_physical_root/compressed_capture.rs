//! One command's verified compressed archive, with backing paid until FD drop.
use std::fs::Metadata;
use std::num::NonZeroU64;
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::os::unix::fs::MetadataExt;

use sha2::Digest;
use sha2::Sha256;

use super::*;
use crate::runtime::ArchiveDistdirPolicy;
#[cfg(all(test, feature = "native-probe-observer"))]
use crate::runtime::probe_observer::Observer;
#[cfg(all(test, feature = "native-probe-observer"))]
use crate::runtime::probe_observer::workspace_progress::Stage;
use crate::runtime::repository_archive_checksum::ArchiveChecksum;
use crate::runtime::repository_archive_http::ArchiveDestination;
use crate::runtime::repository_archive_http::CAPTURE_LIMIT;
use crate::runtime::repository_archive_http::capture_scoped_archive_into;

const CHUNK_BYTES: usize = 64 * 1024;
const SEALS: libc::c_int =
    libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;

struct Backing {
    // The anonymous file closes before its native descriptor and storage credit.
    file: File,
    control: ResourceCredit,
    storage: ResourceCredit,
}

pub(super) struct CompressedCapture {
    backing: Backing,
    frame: Metadata,
    digest: [u8; 32],
    scope: Arc<SourceServiceScope>,
}

/// A candidate whose bytes, EOF, and descriptor frame were checked after sealing.
/// The caller's full admission covers it until the final owner takes the credits.
pub(super) struct SealedCompressedInput<'scope> {
    file: File,
    frame: Metadata,
    digest: [u8; 32],
    scope: &'scope Arc<SourceServiceScope>,
}

impl<'scope> SealedCompressedInput<'scope> {
    pub(super) fn acquire(
        urls: &[impl AsRef<str>],
        expected: Option<[u8; 32]>,
        subject: &'static str,
        runtime: &tokio::runtime::Runtime,
        active: &dyn Fn() -> bool,
        scope: &'scope Arc<SourceServiceScope>,
        distdirs: &ArchiveDistdirPolicy,
        #[cfg(all(test, feature = "native-probe-observer"))] observer: Option<&Observer>,
    ) -> Result<Self, PhysicalRootError> {
        capture_scoped_archive_into(
            urls,
            subject,
            runtime,
            active,
            scope,
            distdirs,
            &ArchiveDestination {
                checksum: expected.map_or(ArchiveChecksum::Omitted, ArchiveChecksum::Sealed),
                open: CompressedCapture::open_writer,
                accept: &|file| {
                    #[cfg(all(test, feature = "native-probe-observer"))]
                    let verification = observer.and_then(|observer| {
                        observer.workspace_progress_span(Stage::ArchiveVerifyCapture)
                    });
                    let result = Self::verify(file, expected, CAPTURE_LIMIT, scope, active);
                    #[cfg(all(test, feature = "native-probe-observer"))]
                    if let Some(verification) = verification
                        && result.is_ok()
                    {
                        verification.finish();
                    }
                    result
                },
            },
        )
    }

    fn verify(
        file: File,
        expected: Option<[u8; 32]>,
        limit: u64,
        scope: &'scope Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<Self>, PhysicalRootError> {
        check(scope, active)?;
        let fd = file.as_raw_fd();
        if unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, SEALS) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        let frame = sealed_frame(&file)?;
        if frame.len() > limit {
            return Err(PhysicalRootError::Snapshot);
        }
        let digest = hash_frame(&file, &frame, scope, active)?;
        if expected.is_some_and(|expected| expected != digest) {
            return Ok(None);
        }
        Ok(Some(Self {
            file,
            frame,
            digest,
            scope,
        }))
    }

    pub(super) fn into_capture(
        self,
        active: &dyn Fn() -> bool,
        control: ResourceCredit,
        storage: ResourceCredit,
    ) -> Result<CompressedCapture, PhysicalRootError> {
        let Self {
            file,
            frame,
            digest,
            scope,
        } = self;
        let mut backing = Backing {
            file,
            control,
            storage,
        };
        // Cover every file page and any larger reported allocation. Keep the
        // original credit when an allocation bound is unavailable.
        // SAFETY: _SC_PAGESIZE is a valid, read-only sysconf selector.
        let page_bytes = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if let Some(page_bytes) = u64::try_from(page_bytes).ok().and_then(NonZeroU64::new)
            && let Some(rounded) = frame.len().checked_next_multiple_of(page_bytes.get())
        {
            let allocated = frame.blocks().saturating_mul(512);
            backing
                .storage
                .refund_backing_above(rounded.max(allocated))?;
        }
        check(scope, active)?;
        // Acquisition has returned and only the sealed capture FD survives.
        backing.control.retain_descriptor_slots(1)?;
        Ok(CompressedCapture {
            backing,
            frame,
            digest,
            scope: scope.clone(),
        })
    }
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

    #[cfg(test)]
    pub(super) fn finish(
        file: File,
        expected: Option<[u8; 32]>,
        limit: u64,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        control: ResourceCredit,
        storage: ResourceCredit,
    ) -> Result<Self, PhysicalRootError> {
        SealedCompressedInput::verify(file, expected, limit, scope, active)?
            .ok_or(PhysicalRootError::Snapshot)?
            .into_capture(active, control, storage)
    }

    pub(super) fn retain_control_bytes(mut self, bytes: usize) -> Result<Self, PhysicalRootError> {
        self.backing.control.shrink_retained_to(bytes)?;
        Ok(self)
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(super) fn len(&self) -> u64 {
        self.frame.len()
    }

    #[cfg(all(test, feature = "native-probe-observer"))]
    pub(super) fn backing_bytes_for_probe(&self) -> u64 {
        self.backing.storage.backing_bytes_for_probe()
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
