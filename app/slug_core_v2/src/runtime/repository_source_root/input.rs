//! Closed source acquisition. Only actual admitted producers create these
//! inputs; captured files, source descriptors and storage credits remain private.
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;

use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::RepositorySourceSnapshotKind as Kind;

use super::super::compressed_capture::CompressedCapture;
use super::super::compressed_capture::SealedCompressedInput;
use super::*;
use crate::runtime::ArchiveDistdirPolicy;
use crate::runtime::repository_archive::SelectedBcrArchive;
use crate::runtime::repository_archive_http::CAPTURE_LIMIT;

const OVERLAY_CAPTURE_LIMIT: u64 = 64 * 1024 * 1024;
const PATCH_CAPTURE_LIMIT: u64 = 8 * 1024 * 1024;
const MODULE_CAPTURE_LIMIT: u64 = 1024 * 1024;
const PAGE_BYTES: u64 = 4096;

fn compact_opening_fits(
    mut placements: impl Iterator<Item = u64>,
    mut patches: impl ExactSizeIterator<Item = u64>,
) -> bool {
    use crate::runtime::repository_archive_realize::DECOMPRESSED_LIMIT;
    use crate::runtime::repository_archive_realize::LOGICAL_LIMIT;
    // A TAR payload plus at most one page of rounding/allocation per logical
    // entry covers regular files and symlink bodies. Keep the original inode
    // quota for implicit directories and the one private replacement inode.
    let archive = DECOMPRESSED_LIMIT + LOGICAL_LIMIT as u64 * PAGE_BYTES;
    // A rooted patch only replaces existing files. Its raw bytes bound the
    // added text, and one complete staged file can coexist with the old one.
    let will_patch = patches.len() != 0;
    let staged_patch = if !will_patch {
        0
    } else {
        slug_bzlmod_v2::REPOSITORY_SOURCE_SNAPSHOT_FILE_BYTES
    };
    placements
        .try_fold(archive + staged_patch, |bytes, len| {
            let slack = len.checked_add(PAGE_BYTES - 1)?;
            // An overlay may itself be patched. Reserve its maximum final
            // rounding separately from the raw patch growth and staged copy.
            bytes.checked_add(if will_patch {
                slack
            } else {
                slack & !(PAGE_BYTES - 1)
            })
        })
        .and_then(|bytes| patches.try_fold(bytes, u64::checked_add))
        .is_some_and(|bytes| bytes <= COMPACT_SOURCE_ARCHIVE_BYTES)
}

fn ordinary_shmem_policy(row: &[u8]) -> bool {
    let mut selected = row
        .split(|byte| byte.is_ascii_whitespace())
        .filter(|field| field.starts_with(b"["));
    row.ends_with(b"\n")
        && selected
            .next()
            .is_some_and(|field| field == b"[never]" || field == b"[deny]")
        && selected.next().is_none()
}

fn compact_tmpfs_supported(resources: &Arc<RepositoryRootResources>) -> bool {
    if unsafe { libc::sysconf(libc::_SC_PAGESIZE) } != PAGE_BYTES as libc::c_long {
        return false;
    }
    let Ok(_fd) = resources.reserve_optional(0, 1, 0) else {
        return false;
    };
    // The compact helper mounts with huge=never. A trusted Host force policy
    // could override that mount choice. Select the original opening if this
    // fixed kernel control cannot establish ordinary page accounting.
    let Ok(mut file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open("/sys/kernel/mm/transparent_hugepage/shmem_enabled")
    else {
        return false;
    };
    let mut fs = std::mem::MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::fstatfs(file.as_raw_fd(), fs.as_mut_ptr()) } != 0
        || unsafe { fs.assume_init() }.f_type != libc::SYSFS_MAGIC
        || !file
            .metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.mode() & 0o022 == 0)
    {
        return false;
    }
    let mut row = [0; 128];
    file.read(&mut row)
        .is_ok_and(|len| len < row.len() && ordinary_shmem_policy(&row[..len]))
}

pub(in crate::runtime) struct SourceRootInput {
    request: Arc<Request>,
    input: Input,
    resources: Arc<RepositoryRootResources>,
    scope: Arc<SourceServiceScope>,
    #[cfg(test)]
    after_local_capture: Option<Box<dyn FnOnce() + Send>>,
    _credit: ResourceCredit,
    // LAST: acquisition inputs may outlive the outer command while its async
    // initializer is being cancelled or a worker result remains queued.
    retirement: Option<progress::command::RepositoryWorkspaceRetirementGuard>,
}
#[path = "input/placement.rs"]
mod placement;
use placement::place_capture;
#[cfg(test)]
#[path = "input/placement_tests.rs"]
mod placement_tests;

enum Input {
    Local(LocalInput),
    Builtin(slug_bzlmod_v2::BuiltinBazelToolsRouteIdentity),
    Archive(Archive),
}
struct LocalInput {
    file: File,
    anchor: Option<File>,
    anchor_name: Option<slug_workspace_v2::NormalizedAbsolutePath>,
    relative: std::path::PathBuf,
    named: std::path::PathBuf,
    logical: std::path::PathBuf,
}
impl LocalInput {
    fn validate_name(&self) -> Result<(), PhysicalRootError> {
        if self.logical.canonicalize()? != self.named {
            return Err(PhysicalRootError::Snapshot);
        }
        let current = if let Some(anchor) = &self.anchor {
            let named_anchor = crate::runtime::input_image::open_image_anchor(
                self.anchor_name
                    .as_ref()
                    .ok_or(PhysicalRootError::Reservation)?,
            )
            .map_err(|_| PhysicalRootError::Snapshot)?;
            if !same_metadata(&anchor.metadata()?, &named_anchor.metadata()?) {
                return Err(PhysicalRootError::Snapshot);
            }
            let base = RootIo::new(anchor, host_limits())?;
            base.open_directory(&self.relative)?
        } else {
            crate::runtime::input_image::open_image_anchor(
                &slug_workspace_v2::NormalizedAbsolutePath::new(&self.named)
                    .map_err(|_| PhysicalRootError::Reservation)?,
            )
            .map_err(|_| PhysicalRootError::Snapshot)?
        };
        if !same_metadata(&self.file.metadata()?, &current.metadata()?) {
            return Err(PhysicalRootError::Snapshot);
        }
        Ok(())
    }
}
fn host_limits() -> RootIoLimits {
    RootIoLimits {
        max_path_bytes: 4096,
        max_name_bytes: 255,
        max_depth: 2048,
        max_entries: 8192,
        max_directory_name_bytes: 1024 * 1024,
        max_file_bytes: 64 * 1024 * 1024,
        max_link_bytes: 256,
    }
}
struct Archive {
    plan: SelectedBcrArchive,
    archive: Option<CompressedCapture>,
    overlays: Vec<Capture>,
    patches: Vec<Capture>,
    module: Capture,
}
struct Capture {
    file: Option<tempfile::NamedTempFile>,
    frame: Option<std::fs::Metadata>,
    digest: [u8; 32],
    _credit: ResourceCredit,
    storage: Option<ResourceCredit>,
}
impl Capture {
    fn acquire(
        expected: [u8; 32],
        limit: u64,
        admission: &mut ResourceCredit,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        producer: impl FnOnce() -> Result<
            tempfile::NamedTempFile,
            crate::runtime::repository_io::ArchiveMaterializationError,
        >,
    ) -> Result<Self, PhysicalRootError> {
        check(scope, active)?;
        let (credit, storage) = admission
            .take_capture_credits(std::mem::size_of::<Self>() + 64 * 1024 + 8192, limit)?;
        let file = producer().map_err(PhysicalRootError::Mutation)?;
        // File is armed before metadata/SHA checks; every failure closes first.
        let mut owner = Self {
            file: Some(file),
            frame: None,
            digest: expected,
            _credit: credit,
            storage: Some(storage),
        };
        owner.frame = Some(owner.file().metadata()?);
        owner.verify(limit, scope, active)?;
        Ok(owner)
    }
    fn frame(&self) -> &std::fs::Metadata {
        self.frame.as_ref().expect("verified capture frame")
    }
    fn close(&mut self) -> Result<(), PhysicalRootError> {
        if let Some(file) = self.file.take() {
            if let Err(error) = file.close() {
                if let Some(storage) = self.storage.take() {
                    std::mem::forget(storage)
                }
                return Err(PhysicalRootError::Io(error));
            }
        }
        Ok(())
    }
    fn file(&self) -> &File {
        self.file.as_ref().expect("live source capture").as_file()
    }
    fn verify(
        &self,
        limit: u64,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        let before = self.file().metadata()?;
        if !before.is_file()
            || before.nlink() != 1
            || before.len() > limit
            || !same_metadata(&before, self.frame())
        {
            return Err(PhysicalRootError::Snapshot);
        }
        let mut hash = Sha256::new();
        self.read_chunks(scope, active, |chunk| {
            hash.update(chunk);
            Ok(())
        })?;
        if <[u8; 32]>::from(hash.finalize()) != self.digest {
            return Err(PhysicalRootError::Snapshot);
        }
        Ok(())
    }
    fn read_chunks(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        mut visit: impl FnMut(&[u8]) -> Result<(), PhysicalRootError>,
    ) -> Result<(), PhysicalRootError> {
        let mut buffer = [0u8; 64 * 1024];
        let mut offset = 0;
        while offset < self.frame().len() {
            check(scope, active)?;
            let count = self.file().read_at(
                &mut buffer[..((self.frame().len() - offset).min(64 * 1024)) as usize],
                offset,
            )?;
            if count == 0 {
                return Err(PhysicalRootError::Snapshot);
            }
            visit(&buffer[..count])?;
            offset += count as u64;
        }
        if self.file().read_at(&mut [0u8; 1], offset)? != 0
            || !same_metadata(self.frame(), &self.file().metadata()?)
        {
            return Err(PhysicalRootError::Snapshot);
        }
        check(scope, active)
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
fn same_metadata(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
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
impl SourceRootInput {
    #[cfg(all(test, feature = "native-probe-observer"))]
    pub(in crate::runtime::repository_physical_root) fn backing_bytes_for_probe(&self) -> u64 {
        let Input::Archive(archive) = &self.input else {
            return 0;
        };
        let compressed = archive
            .archive
            .as_ref()
            .map_or(0, CompressedCapture::backing_bytes_for_probe);
        let other: u64 = std::iter::once(&archive.module)
            .chain(&archive.overlays)
            .chain(&archive.patches)
            .filter_map(|capture| capture.storage.as_ref())
            .map(ResourceCredit::backing_bytes_for_probe)
            .sum();
        compressed + other
    }

    pub(in crate::runtime) fn capture(
        request: Arc<Request>,
        resources: &Arc<RepositoryRootResources>,
        runtime: &tokio::runtime::Runtime,
        distdirs: &ArchiveDistdirPolicy,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        check(scope, active)?;
        check_bank(scope, resources)?;
        if request.workspace() != scope.workspace() {
            return Err(PhysicalRootError::Reservation);
        }
        let retained = request
            .retained_storage_bytes()
            .map_err(PhysicalRootError::Protocol)?;
        let credit = resources.reserve(
            add(
                retained.checked_mul(4).ok_or(PhysicalRootError::Resource)?,
                8 * 1024 * 1024,
            )?,
            8,
            0,
        )?;
        let input = match request.kind() {
            Kind::Workspace | Kind::Local => {
                let path = if request.kind() == Kind::Workspace {
                    request.workspace()
                } else {
                    request.local_root().ok_or(PhysicalRootError::Reservation)?
                };
                if request.kind() == Kind::Local
                    && request.local_path_policy()
                        == Some(slug_bzlmod_v2::HostRepositoryLocalPathPolicy::LocalUnsupported)
                {
                    return Err(PhysicalRootError::UnsupportedOperation);
                }
                let actual = path.as_path().canonicalize()?;
                if request.kind() == Kind::Local
                    && request.local_path_policy()
                        == Some(slug_bzlmod_v2::HostRepositoryLocalPathPolicy::WorkspaceRelative)
                    && !actual.starts_with(request.workspace().as_path())
                {
                    return Err(PhysicalRootError::Reservation);
                }
                let relative_policy = request.kind() == Kind::Workspace
                    || request.local_path_policy()
                        == Some(slug_bzlmod_v2::HostRepositoryLocalPathPolicy::WorkspaceRelative);
                let (file, anchor, relative) = if relative_policy {
                    let anchor =
                        crate::runtime::input_image::open_image_anchor(request.workspace())
                            .map_err(|_| PhysicalRootError::Snapshot)?;
                    let relative = actual
                        .strip_prefix(request.workspace().as_path())
                        .map_err(|_| PhysicalRootError::Reservation)?
                        .to_path_buf();
                    let io = RootIo::new(&anchor, host_limits())?;
                    let file = io.open_directory(&relative)?;
                    (file, Some(anchor), relative)
                } else {
                    let file = crate::runtime::input_image::open_image_anchor(
                        &slug_workspace_v2::NormalizedAbsolutePath::new(&actual)
                            .map_err(|_| PhysicalRootError::Reservation)?,
                    )
                    .map_err(|_| PhysicalRootError::Snapshot)?;
                    (file, None, std::path::PathBuf::new())
                };
                let owner = LocalInput {
                    file,
                    anchor,
                    anchor_name: if relative_policy {
                        Some(request.workspace().clone())
                    } else {
                        None
                    },
                    relative,
                    named: actual,
                    logical: path.as_path().to_path_buf(),
                };
                owner.validate_name()?;
                Input::Local(owner)
            }
            Kind::Builtin => Input::Builtin(
                request
                    .builtin_identity()
                    .ok_or(PhysicalRootError::Reservation)?,
            ),
            Kind::Immutable => {
                let crate::runtime::repository_archive::ArchivePlan::SelectedBcrTarGz(plan) =
                    crate::runtime::repository_archive::parse_archive_plan(
                        request.repo_spec().ok_or(PhysicalRootError::Reservation)?,
                    )
                    .map_err(|_| PhysicalRootError::UnsupportedOperation)?
                else {
                    return Err(PhysicalRootError::UnsupportedOperation);
                };
                let count = plan
                    .overlays
                    .len()
                    .checked_add(plan.patches.len())
                    .and_then(|n| n.checked_add(2))
                    .ok_or(PhysicalRootError::Resource)?;
                let storage = (plan.overlays.len() as u64)
                    .checked_mul(OVERLAY_CAPTURE_LIMIT)
                    .and_then(|n| {
                        n.checked_add((plan.patches.len() as u64).checked_mul(PATCH_CAPTURE_LIMIT)?)
                    })
                    .and_then(|n| n.checked_add(CAPTURE_LIMIT + MODULE_CAPTURE_LIMIT))
                    .ok_or(PhysicalRootError::Resource)?;
                // Prepay the complete capture set before acquisition. Each
                // capture takes ownership of its descriptor and backing debit.
                let mut admission = resources.reserve(
                    count
                        .checked_sub(1)
                        .and_then(|n| n.checked_mul(std::mem::size_of::<Capture>() + 64))
                        .and_then(|n| n.checked_add(std::mem::size_of::<CompressedCapture>() + 64))
                        .ok_or(PhysicalRootError::Resource)?,
                    count,
                    storage,
                )?;
                let (archive_control, archive_storage) = admission.take_capture_credits(
                    std::mem::size_of::<CompressedCapture>() + 64 * 1024 + 8192,
                    CAPTURE_LIMIT,
                )?;
                let archive = SealedCompressedInput::acquire(
                    &plan.urls,
                    Some(plan.integrity),
                    "archive",
                    runtime,
                    active,
                    scope,
                    distdirs,
                    #[cfg(all(test, feature = "native-probe-observer"))]
                    None,
                )?
                .into_capture(active, archive_control, archive_storage)?;
                let mut overlays = Vec::new();
                let mut patches = Vec::new();
                overlays
                    .try_reserve_exact(plan.overlays.len())
                    .map_err(|_| PhysicalRootError::Resource)?;
                patches
                    .try_reserve_exact(plan.patches.len())
                    .map_err(|_| PhysicalRootError::Resource)?;
                for overlay in &plan.overlays {
                    overlays.push(Capture::acquire(
                        overlay.integrity,
                        OVERLAY_CAPTURE_LIMIT,
                        &mut admission,
                        scope,
                        active,
                        || {
                            crate::runtime::repository_archive_http::capture_selected_bcr_overlay(
                                overlay,
                                runtime,
                                active,
                                Some(scope),
                            )
                        },
                    )?);
                }
                for patch in &plan.patches {
                    patches.push(Capture::acquire(
                        patch.integrity,
                        PATCH_CAPTURE_LIMIT,
                        &mut admission,
                        scope,
                        active,
                        || {
                            crate::runtime::repository_archive_http::capture_selected_bcr_patch(
                                patch,
                                runtime,
                                active,
                                Some(scope),
                            )
                        },
                    )?);
                }
                let module = Capture::acquire(
                    plan.module_integrity,
                    MODULE_CAPTURE_LIMIT,
                    &mut admission,
                    scope,
                    active,
                    || {
                        crate::runtime::repository_archive_http::capture_selected_bcr_module(
                            &plan,
                            runtime,
                            active,
                            Some(scope),
                        )
                    },
                )?;
                Input::Archive(Archive {
                    plan,
                    archive: Some(archive),
                    overlays,
                    patches,
                    module,
                })
            }
        };
        check(scope, active)?;
        Ok(Self {
            request,
            input,
            resources: resources.clone(),
            scope: scope.clone(),
            #[cfg(test)]
            after_local_capture: None,
            _credit: credit,
            retirement: None,
        })
    }
    pub(in crate::runtime::repository_physical_root) fn check_binding(
        &self,
        reservation: &Reservation,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        super::super::check_origin(&self.scope, scope, active)?;
        if !Arc::ptr_eq(&self.resources, resources)
            || self.request.as_ref() != reservation.request().as_ref()
        {
            return Err(PhysicalRootError::Reservation);
        }
        check(scope, active)
    }
    pub(in crate::runtime::repository_physical_root) fn opening(&self) -> SourceArchiveOpening {
        if let Input::Archive(archive) = &self.input
            && compact_opening_fits(
                archive
                    .overlays
                    .iter()
                    .chain(std::iter::once(&archive.module))
                    .map(|capture| capture.frame().len()),
                archive.patches.iter().map(|capture| capture.frame().len()),
            )
            && compact_tmpfs_supported(&self.resources)
        {
            SourceArchiveOpening::Compact
        } else {
            SourceArchiveOpening::Full
        }
    }

    pub(in crate::runtime::repository_physical_root) fn with_retirement(
        mut self,
        observer: progress::command::RepositoryWorkspaceRetirementObserver,
    ) -> Self {
        assert!(self.retirement.is_none());
        self.retirement = Some(observer.worker_guard());
        self
    }
    #[cfg(test)]
    pub(super) fn after_local_capture_for_test(
        mut self,
        hook: impl FnOnce() + Send + 'static,
    ) -> Self {
        self.after_local_capture = Some(Box::new(hook));
        self
    }
    pub(in crate::runtime::repository_physical_root) fn populate(
        mut self,
        builder: &SourceRootBuilder,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<tree::CapturedTree, PhysicalRootError> {
        builder.check(scope, active)?;
        if !Arc::ptr_eq(&self.scope, scope)
            || !Arc::ptr_eq(&self.resources, &builder.resources)
            || self.request.as_ref() != builder.reservation.request().as_ref()
        {
            return Err(PhysicalRootError::Reservation);
        }
        let io = RootIo::new(&builder.file, limits(&builder.reservation)?)?;
        let _scratch = builder.resources.reserve(2 * IO_SCRATCH, 8, 0)?;
        let running = || active() && scope.check().is_ok();
        let captured = match &self.input {
            Input::Local(input) => {
                input.validate_name()?;
                let source = RootIo::new(&input.file, limits(&builder.reservation)?)?;
                let first = tree::capture(
                    &source,
                    &builder.reservation,
                    Some(&io),
                    &self.resources,
                    scope,
                    active,
                )?;
                #[cfg(test)]
                if let Some(hook) = self.after_local_capture.take() {
                    hook();
                }
                let second = tree::capture(
                    &source,
                    &builder.reservation,
                    None,
                    &self.resources,
                    scope,
                    active,
                )?;
                if !first.same_host_capture(&second) {
                    return Err(PhysicalRootError::Snapshot);
                }
                drop(second);
                input.validate_name()?;
                let output = builder.capture(scope, active)?;
                if first.entries() != output.entries() {
                    return Err(PhysicalRootError::Snapshot);
                }
                Ok(output)
            }
            Input::Builtin(identity) => {
                identity.snapshot().visit_validated_catalog(
                    *identity,
                    |path, body, executable, _digest| -> Result<(), PhysicalRootError> {
                        check(scope, active)?;
                        if body.len() > 64 * 1024 * 1024 {
                            return Err(PhysicalRootError::Resource);
                        }
                        if let Some(parent) = Path::new(path).parent() {
                            io.ensure_directory(parent, 0o755)?;
                        }
                        scope.charge(
                            crate::runtime::dice::source_service::SourceCounter::WrittenBytes,
                            body.len() as u64,
                        )?;
                        io.write_file(
                            Path::new(path),
                            body,
                            if executable { 0o755 } else { 0o644 },
                            crate::runtime::repository_root_io::WriteMode::CreateNew,
                            &running,
                        )?;
                        Ok(())
                    },
                )?;
                builder.capture(scope, active)
            }
            Input::Archive(archive) => {
                #[cfg(all(test, feature = "native-probe-observer"))]
                let probe = crate::runtime::probe_observer::capture();
                #[cfg(all(test, feature = "native-probe-observer"))]
                let populate_span = probe.as_ref().and_then(|probe| {
                    use crate::runtime::probe_observer::workspace_progress::Stage;
                    probe.workspace_progress_span(Stage::SourceArchivePopulate)
                });
                let compressed = archive.archive.as_ref().expect("live compressed capture");
                let file = compressed.verified_file(scope, active)?;
                use crate::runtime::repository_archive_realize as realize;
                let prefix = archive.plan.strip_prefix.as_deref();
                let replay = self.resources.archive_replay();
                let digest = compressed.digest();
                let mut recorded = None;
                let parsed = if let Some(packed) = replay
                    .as_ref()
                    .and_then(|owner| owner.packed_source(&digest))
                {
                    realize::extract_selected_bcr_stream_at(
                        packed.reader(scope)?,
                        &io,
                        prefix,
                        &running,
                        Some(scope),
                    )
                } else if let Some(attempt) = replay
                    .as_ref()
                    .and_then(|owner| owner.record_source(digest, compressed.len()))
                {
                    let decoder = realize::open_bcr_decoder(file, Some(scope))
                        .map_err(PhysicalRootError::Mutation)?;
                    let (result, packed) = attempt.read(decoder, &running, |reader| {
                        realize::extract_selected_bcr_stream_at(
                            reader,
                            &io,
                            prefix,
                            &running,
                            Some(scope),
                        )
                    });
                    recorded = packed.map(|tar| (attempt, tar));
                    result
                } else {
                    realize::extract_selected_bcr_at(file, &io, prefix, &running, Some(scope))
                };
                parsed.map_err(PhysicalRootError::Mutation)?;
                compressed.verified_file(scope, active)?;
                for (entry, capture) in archive.plan.overlays.iter().zip(&archive.overlays) {
                    place_capture(capture, &io, &entry.destination, 0o755, scope, active)?;
                }
                for capture in &archive.patches {
                    let _buffer = scope.reserve_buffer(capture.frame().len() as usize)?;
                    let mut bytes = Vec::new();
                    bytes
                        .try_reserve_exact(capture.frame().len() as usize)
                        .map_err(|_| PhysicalRootError::Resource)?;
                    capture.read_chunks(scope, active, |chunk| {
                        bytes.extend_from_slice(chunk);
                        Ok(())
                    })?;
                    crate::runtime::repository_archive_patch::apply_selected_bcr_patch_at(
                        &io,
                        &bytes,
                        archive.plan.patch_strip,
                        &running,
                        Some(scope),
                    )
                    .map_err(PhysicalRootError::Mutation)?;
                }
                place_capture(&archive.module, &io, "MODULE.bazel", 0o644, scope, active)?;
                #[cfg(all(test, feature = "native-probe-observer"))]
                if let Some(span) = populate_span {
                    span.finish();
                }
                let captured = builder.capture(scope, active)?;
                if let Some((attempt, tar)) = recorded {
                    attempt.publish(tar);
                }
                Ok(captured)
            }
        }?;
        if let Input::Archive(archive) = &mut self.input {
            let mut failure = None;
            drop(archive.archive.take());
            for capture in archive
                .overlays
                .iter_mut()
                .chain(archive.patches.iter_mut())
                .chain(std::iter::once(&mut archive.module))
            {
                if let Err(error) = capture.close() {
                    if failure.is_none() {
                        failure = Some(error)
                    }
                }
            }
            if let Some(error) = failure {
                return Err(error);
            }
        }
        check(scope, active)?;
        Ok(captured)
    }
}
#[test]
fn compact_immutable_opening_covers_page_rounding_patch_staging_and_full_fallback() {
    let overhead = crate::runtime::repository_archive_realize::DECOMPRESSED_LIMIT
        + crate::runtime::repository_archive_realize::LOGICAL_LIMIT as u64 * PAGE_BYTES;
    let remainder = COMPACT_SOURCE_ARCHIVE_BYTES - overhead;
    assert!(compact_opening_fits(
        [remainder].into_iter(),
        [].into_iter()
    ));
    assert!(!compact_opening_fits(
        [remainder + 1].into_iter(),
        [].into_iter()
    ));
    assert!(!compact_opening_fits(
        [u64::MAX].into_iter(),
        [].into_iter()
    ));
    let patch = slug_bzlmod_v2::REPOSITORY_SOURCE_SNAPSHOT_FILE_BYTES;
    assert!(compact_opening_fits(
        [remainder - patch - 2 * PAGE_BYTES + 1].into_iter(),
        [PAGE_BYTES].into_iter(),
    ));
    assert!(!compact_opening_fits(
        [remainder - patch - 2 * PAGE_BYTES + 1].into_iter(),
        [PAGE_BYTES + 1].into_iter(),
    ));
    // Pre-rounding an aligned overlay allowed positive growth to escape the
    // per-file rounding hold when two files independently gained a page.
    assert!(!compact_opening_fits(
        [PAGE_BYTES, remainder - patch - 2 * PAGE_BYTES].into_iter(),
        [128].into_iter(),
    ));
    assert!(ordinary_shmem_policy(
        b"always within_size advise [never] deny force\n"
    ));
    assert!(!ordinary_shmem_policy(
        b"always within_size advise never deny [force]\n"
    ));
    assert!(!ordinary_shmem_policy(b"[never] [force]\n"));
    assert!(!ordinary_shmem_policy(b"[never]"));
}

impl From<slug_bzlmod_v2::BuiltinBazelToolsSourceFileError> for PhysicalRootError {
    fn from(_: slug_bzlmod_v2::BuiltinBazelToolsSourceFileError) -> Self {
        Self::Snapshot
    }
}
