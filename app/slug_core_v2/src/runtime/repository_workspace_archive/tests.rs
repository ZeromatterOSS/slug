//! Actual file-URL acquisition and private rooted decoder controls. Ordinary
//! directory destinations do not pass physical-root admission or activate one.
use std::cell::Cell;
use std::fs;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;
use std::time::Instant;

use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
use slug_workspace_v2::NormalizedAbsolutePath;

use super::super::native_tests::reservation;
use super::*;
use crate::runtime::dice::source_service::SourceServiceLimits;

fn scope() -> Arc<SourceServiceScope> {
    let deadline = Instant::now() + Duration::from_secs(5);
    SourceServiceScope::new_for_test(
        NormalizedAbsolutePath::new("/archive-capture-test").unwrap(),
        deadline,
        deadline + Duration::from_secs(1),
        SourceServiceLimits::default(),
    )
    .unwrap()
}
fn resources(fds: usize, backing: u64) -> Arc<RepositoryRootResources> {
    RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(8 * 1024 * 1024, fds, backing).unwrap(),
    )
    .unwrap()
}
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}
fn archive_tar(body: &[u8]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_path("prefix/dir/body").unwrap();
    header.set_size(body.len() as u64);
    header.set_mode(0o755);
    header.set_mtime(1_600_000_000);
    header.set_cksum();
    tar.append(&header, body).unwrap();
    tar.into_inner().unwrap()
}
fn compressed(body: &[u8]) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&archive_tar(body)).unwrap();
    gz.finish().unwrap()
}
fn request(path: &Path, expected: [u8; 32]) -> RepositoryWorkspaceRequest {
    request_with_format(path, expected, GeneratedRepositoryArchiveFormat::TarGz)
}
fn request_with_format(
    path: &Path,
    expected: [u8; 32],
    format: GeneratedRepositoryArchiveFormat,
) -> RepositoryWorkspaceRequest {
    let initial = RepositoryWorkspaceTranscript::new(
        reservation(Path::new("/absent/archive-root"), 801),
        0o755,
    )
    .unwrap();
    initial
        .request(RepositoryWorkspaceOperation::Archive(
            GeneratedRepositoryArchiveEffect::new(
                Arc::from([url::Url::from_file_path(path).unwrap().to_string().into()]),
                Some(expected),
                "prefix".into(),
                format,
                "actual-archive-capture".into(),
                "".into(),
            )
            .unwrap(),
        ))
        .unwrap()
}

#[test]
fn pinned_candidates_hash_only_sealed_bytes_and_continue_after_checksum_misses() {
    use crate::runtime::repository_archive_checksum::work_for_test;

    let runtime = runtime();
    let fixture = tempfile::tempdir().unwrap();
    let wrong = vec![0x71; 64 * 1024 + 1];
    let right = vec![0x34; 128 * 1024 + 17];
    let expected = Sha256::digest(&right).into();
    let bank = resources(16, 2 * CAPTURE_BYTES);
    let baseline = bank.snapshot().retained_bytes;

    for distdir in [false, true] {
        let first = fixture.path().join("first");
        let second = fixture.path().join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let first_file = first.join("archive.tar.gz");
        let second_file = second.join("archive.tar.gz");
        fs::write(&first_file, &wrong).unwrap();
        fs::write(&second_file, &right).unwrap();
        let (urls, hints) = if distdir {
            (
                vec!["https://lookup.invalid/archive.tar.gz".to_owned()],
                ArchiveDistdirPolicy::from_request(
                    fixture.path(),
                    &["first".to_owned(), "second".to_owned()],
                )
                .unwrap(),
            )
        } else {
            (
                [&first_file, &second_file]
                    .map(|path| url::Url::from_file_path(path).unwrap().to_string())
                    .to_vec(),
                ArchiveDistdirPolicy::default(),
            )
        };
        let scope = scope();
        let control = bank.reserve(CAPTURE_SCRATCH, 1, 0).unwrap();
        let storage = bank.reserve(0, 0, CAPTURE_BYTES).unwrap();
        let work = work_for_test::begin();
        let capture = SealedCompressedInput::acquire(
            &urls,
            Some(expected),
            "archive",
            &runtime,
            &|| true,
            &scope,
            &hints,
            #[cfg(all(test, feature = "native-probe-observer"))]
            None,
        )
        .unwrap()
        .into_capture(&|| true, control, storage)
        .unwrap();
        assert_eq!(scope.snapshot().source_attempts, 2);
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        assert_eq!(capture.digest(), expected);
        assert_eq!(capture.len(), right.len() as u64);
        let file = capture.verified_file(&scope, &|| true).unwrap();
        let descriptor = CaptureDescriptor::of(file);
        drop(capture);
        descriptor.assert_closed();
        let bank = bank.snapshot();
        assert_eq!(
            (bank.retained_bytes, bank.native_fds, bank.backing_bytes),
            (baseline, 0, 0)
        );
        let bytes = (wrong.len() + right.len()) as u64;
        assert_eq!(
            work.snapshot(),
            work_for_test::Snapshot {
                copied: bytes,
                hashed: 0,
                verified: bytes
            }
        );
    }
}

#[test]
fn generated_archive_capture_refunds_acquisition_scratch_before_native_handoff() {
    use std::os::unix::fs::FileExt;

    const BANK: usize = 2 * 1024 * 1024;
    let runtime = runtime();
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source.tar.gz");
    let bytes = compressed(b"only the sealed capture is still live");
    fs::write(&source, &bytes).unwrap();
    let digest = Sha256::digest(&bytes).into();
    let request = request(&source, digest);
    let scope = scope();
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(BANK, 8, CAPTURE_BYTES).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let retained = std::mem::size_of::<VerifiedWorkspaceArchiveCapture<'_>>();
    let other = bank
        .reserve(BANK - baseline - retained - CAPTURE_SCRATCH, 0, 0)
        .unwrap();

    let captured = VerifiedWorkspaceArchiveCapture::capture(
        &request,
        &bank,
        &runtime,
        &ArchiveDistdirPolicy::default(),
        &scope,
        &|| true,
    )
    .unwrap();
    let usage = bank.snapshot();
    assert_eq!(usage.peak_retained_bytes, BANK);
    assert_eq!(usage.retained_bytes, BANK - CAPTURE_SCRATCH);
    assert_eq!(usage.native_fds, 1);
    assert!(usage.backing_bytes > 0);

    // Reuse exactly the released credit while the authenticated file stays
    // live. One additional byte must still fail in the original bank.
    let reused = bank.reserve(CAPTURE_SCRATCH, 0, 0).unwrap();
    assert!(matches!(
        bank.reserve(1, 0, 0),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used,
            requested: 1,
            limit,
        }) if used == BANK as u64 && limit == BANK as u64
    ));
    assert_eq!(captured.capture.digest(), digest);
    let file = captured.capture.verified_file(&scope, &|| true).unwrap();
    let descriptor = CaptureDescriptor::of(file);
    let mut read = vec![0; bytes.len()];
    file.read_exact_at(&mut read, 0).unwrap();
    assert_eq!(read, bytes);
    drop(captured);
    descriptor.assert_closed();
    drop((reused, other));
    let usage = bank.snapshot();
    assert_eq!(
        (usage.retained_bytes, usage.native_fds, usage.backing_bytes),
        (baseline, 0, 0)
    );
}

#[test]
fn pinned_xz_replay_verifies_the_fresh_source_without_copying_it() {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source.tar.xz");
    let mut xz = xz2::write::XzEncoder::new(Vec::new(), 1);
    xz.write_all(&archive_tar(b"expected body")).unwrap();
    let original = xz.finish().unwrap();
    let digest = Sha256::digest(&original).into();
    fs::write(&source, &original).unwrap();
    let request = request_with_format(&source, digest, GeneratedRepositoryArchiveFormat::TarXz);
    let bank = resources(32, 2 * CAPTURE_BYTES);
    let replay = bank.enable_archive_replay(2).unwrap();
    let runtime = runtime();
    let acquire = |scope: &Arc<SourceServiceScope>| {
        VerifiedWorkspaceArchiveCapture::capture(
            &request,
            &bank,
            &runtime,
            &ArchiveDistdirPolicy::default(),
            scope,
            &|| true,
        )
    };
    let write = |capture: &VerifiedWorkspaceArchiveCapture<'_>, scope: &Arc<SourceServiceScope>| {
        let destination = tempfile::tempdir().unwrap();
        let fd = File::open(destination.path()).unwrap();
        let root = RootIo::new(
            &fd,
            io_limits(RepositoryWorkspaceMode::Archive, request.reservation()),
        )
        .unwrap();
        let mut decoded = 0;
        let owner = capture.replay_owner().unwrap();
        let (result, writer) = capture
            .extract_at(&root, &mut decoded, scope, &|| true, None, Some(&owner))
            .unwrap();
        assert_eq!(result, RepositoryWorkspaceResult::Archive(digest));
        assert_eq!(
            fs::read(destination.path().join("dir/body")).unwrap(),
            b"expected body"
        );
        let recorded = writer.is_some();
        if let Some(writer) = writer {
            writer.publish(digest);
        }
        (decoded, recorded)
    };
    let projected_scope = || {
        let deadline = Instant::now() + Duration::from_secs(5);
        SourceServiceScope::new_for_test(
            request.reservation().workspace().clone(),
            deadline,
            deadline + Duration::from_secs(1),
            SourceServiceLimits::default(),
        )
        .unwrap()
    };
    let project = |scope: &Arc<SourceServiceScope>| {
        let destination = tempfile::tempdir().unwrap();
        fs::set_permissions(destination.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let root = File::open(destination.path()).unwrap();
        let input = acquire(scope).unwrap().for_first_projection().unwrap();
        let seed = LayerSeedIo::admit(
            &root,
            &bank,
            scope,
            resources::SelectedLayerRole::ProjectedArchiveLower,
        )
        .unwrap();
        let projected = input
            .project_first_archive(&seed, Some(&replay), scope, &|| true)
            .unwrap();
        assert_eq!(
            fs::read(destination.path().join("dir/body")).unwrap(),
            b"expected body"
        );
        assert!(replay.get(&digest).is_none());
        projected
    };
    drop(project(&projected_scope()));
    assert!(replay.get(&digest).is_none());
    assert_eq!(bank.snapshot().backing_bytes, 0);
    assert_eq!(bank.snapshot().native_fds, 0);
    let first = projected_scope();
    let projection = project(&first).finish();
    let decoded = projection.outcome().decoded_bytes;
    assert_eq!(projection.outcome().sha256, digest);
    assert!(replay.get(&digest).is_some());
    assert_eq!(
        first.snapshot().written_bytes,
        original.len() as u64 + b"expected body".len() as u64
    );
    let changed = b"modified capture";
    fs::write(&source, changed).unwrap();
    let mismatch = scope();
    assert!(acquire(&mismatch).is_err());
    assert_eq!(mismatch.snapshot().source_attempts, 1);
    assert_eq!(mismatch.snapshot().transferred_bytes, changed.len() as u64);
    assert_eq!(mismatch.snapshot().written_bytes, 0);
    fs::write(&source, &original).unwrap();
    let next = scope();
    let parked = bank.snapshot().backing_bytes;
    let capture = acquire(&next).unwrap();
    assert_eq!(next.snapshot().source_attempts, 1);
    assert_eq!(next.snapshot().transferred_bytes, original.len() as u64);
    assert_eq!(next.snapshot().written_bytes, 0);
    assert_eq!(bank.snapshot().backing_bytes, parked);
    assert!(replay.evict(NativeResourceBank::BackingBytes));
    assert_eq!(bank.snapshot().backing_bytes, parked);
    assert_eq!(write(&capture, &next), (decoded, false));
    assert_eq!(next.snapshot().decoded_bytes, decoded);
    assert_eq!(next.snapshot().written_bytes, b"expected body".len() as u64);
    drop(capture);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(bank.snapshot().backing_bytes, 0);
}
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[test]
fn packed_replay_refunds_capture_credit_before_admitting_the_reader() {
    use std::cell::RefCell;

    const BANK: usize = 8 * 1024 * 1024;
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source.tar.xz");
    let body = b"retained packed TAR";
    let tar = archive_tar(body);
    let mut xz = xz2::write::XzEncoder::new(Vec::new(), 1);
    xz.write_all(&tar).unwrap();
    let mut bytes = xz.finish().unwrap();
    // Legal four-byte-aligned XZ stream padding supplies the real packed
    // recording input threshold without a large decoded fixture.
    bytes.resize(bytes.len() + 4 * 1024 * 1024, 0);
    let digest = Sha256::digest(&bytes).into();
    fs::write(&source, &bytes).unwrap();
    let request = request_with_format(&source, digest, GeneratedRepositoryArchiveFormat::TarXz);
    let runtime = runtime();
    let bank = resources(16, 2 * CAPTURE_BYTES);
    let replay = bank.enable_archive_replay(2).unwrap();
    let acquire = |scope: &Arc<SourceServiceScope>, active: &dyn Fn() -> bool| {
        VerifiedWorkspaceArchiveCapture::capture(
            &request,
            &bank,
            &runtime,
            &ArchiveDistdirPolicy::default(),
            scope,
            active,
        )
    };
    let extract = |capture: &VerifiedWorkspaceArchiveCapture<'_>,
                   scope: &Arc<SourceServiceScope>| {
        let destination = tempfile::tempdir().unwrap();
        let fd = File::open(destination.path()).unwrap();
        let root = RootIo::new(
            &fd,
            io_limits(RepositoryWorkspaceMode::Archive, request.reservation()),
        )
        .unwrap();
        let mut decoded = 0;
        let (result, writer) = capture
            .extract_at(&root, &mut decoded, scope, &|| true, None, Some(&replay))
            .unwrap();
        assert_eq!(result, RepositoryWorkspaceResult::Archive(digest));
        assert_eq!(decoded, tar.len() as u64);
        assert_eq!(fs::read(destination.path().join("dir/body")).unwrap(), body);
        writer
    };
    let cold = scope();
    let captured = acquire(&cold, &|| true).unwrap();
    extract(&captured, &cold)
        .expect("cold read records actual TAR")
        .publish(digest);
    drop(captured);
    let parked = bank.snapshot();

    for competing_reader in [false, true] {
        let work = Instant::now() + Duration::from_secs(5);
        let scope = SourceServiceScope::new_command(
            request.reservation().workspace().clone(),
            work,
            work + Duration::from_secs(1),
            SourceServiceLimits::default(),
            bank.clone(),
        )
        .unwrap();
        let baseline = bank.snapshot().retained_bytes;
        let (stored, _) = replay.get(&digest).unwrap();
        assert!(matches!(
            stored.as_ref(),
            replay::StoredDecodedTar::Packed(_)
        ));
        let probe = stored.admit_reader(&bank, &scope).unwrap();
        let reader_bytes = bank.snapshot().retained_bytes - baseline;
        drop((probe, stored));
        let owner = size_of::<VerifiedWorkspaceArchiveCapture<'_>>();
        let decode = IO_SCRATCH + DECODE_CONTROL + owner;
        let occupied = BANK - baseline - decode - reader_bytes;

        // Leave verification its entire quote. At the handoff its transport
        // buffer has retired, while acquisition still owns its fixed credit.
        let pressure = RefCell::new(None);
        let active = || {
            let source = scope.snapshot();
            if source.transferred_bytes == bytes.len() as u64 && source.live_buffer_bytes == 0 {
                let mut hold = pressure.borrow_mut();
                if hold.is_none() {
                    let competing = if competing_reader { 48 * 1024 } else { 0 };
                    *hold = Some(bank.reserve(occupied + competing, 0, 0).unwrap());
                }
            }
            true
        };
        let captured = acquire(&scope, &active).unwrap();
        assert!(pressure.borrow().is_some());
        let usage = bank.snapshot();
        let source = scope.snapshot();
        if competing_reader {
            assert!(matches!(&captured.capture, ArchiveInput::Compressed(_)));
            assert_eq!(source.source_attempts, 2);
            assert_eq!(source.transferred_bytes, 2 * bytes.len() as u64);
            assert_eq!(source.written_bytes, bytes.len() as u64);
            assert_eq!(scope.snapshot().live_buffer_bytes, 0);
            assert_eq!(usage.native_fds, parked.native_fds + 1);
            assert!(usage.backing_bytes > parked.backing_bytes);
        } else {
            assert!(matches!(
                &captured.capture,
                ArchiveInput::Replayed {
                    read: replay::ReplayReadAdmission::Packed { .. },
                    ..
                }
            ));
            assert_eq!(source.source_attempts, 1);
            assert_eq!(source.transferred_bytes, bytes.len() as u64);
            assert_eq!(source.written_bytes, 0);
            assert_eq!(usage.retained_bytes, BANK);
            assert_eq!(usage.native_fds, parked.native_fds + 4);
            assert_eq!(usage.backing_bytes, parked.backing_bytes);
            assert!(extract(&captured, &scope).is_none());
        }
        assert_eq!(captured.capture.digest(), digest);
        drop(captured);
        drop(pressure);
        let after = bank.snapshot();
        assert_eq!(after.retained_bytes, baseline);
        assert_eq!(after.native_fds, parked.native_fds);
        assert_eq!(after.backing_bytes, parked.backing_bytes);
        assert_eq!(scope.first_error(), None);
    }

    // Reproduce the observed initializer shortage while an authenticated
    // packed replay is pinned. Only the later root seeding uses decode scratch.
    const INITIALIZER: usize = 1_589_248;
    const SHORTAGE: usize = 19_251;
    let mode = crate::runtime::repository_process_wire::RunMode::InitializeSelectedRuntime;
    let scratch = IO_SCRATCH + DECODE_CONTROL;
    // Genuine e773 projected seed left this exact headroom before the old
    // 1,282,048-byte blanket decoder debit. Exercise the same occupancy.
    const OBSERVED_SEED_HEADROOM: usize = 536_870_912 - 535_614_047;
    for seed_headroom in [DECODE_CONTROL - 1, DECODE_CONTROL, OBSERVED_SEED_HEADROOM] {
        let work = Instant::now() + Duration::from_secs(5);
        let scope = SourceServiceScope::new_command(
            request.reservation().workspace().clone(),
            work,
            work + Duration::from_secs(1),
            SourceServiceLimits::default(),
            bank.clone(),
        )
        .unwrap();
        let baseline = bank.snapshot();
        let input = acquire(&scope, &|| true).unwrap();
        assert!(matches!(
            &input.capture,
            ArchiveInput::Replayed {
                read: replay::ReplayReadAdmission::Packed { .. },
                ..
            }
        ));
        let reader_bytes = scope.snapshot().live_buffer_bytes;
        let used = bank.snapshot().retained_bytes;
        let pressure = bank
            .reserve_optional(BANK - used - INITIALIZER + SHORTAGE, 0, 0)
            .unwrap();
        let held = bank.snapshot();
        assert!(matches!(
            bank.reserve_process_temporary(INITIALIZER, 0, mode),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes, used, requested, limit,
            }) if used + requested == limit + SHORTAGE as u64
        ));

        let input = input.for_first_projection().unwrap();
        let prepared = bank.snapshot();
        assert_eq!(prepared.retained_bytes + scratch, held.retained_bytes);
        assert_eq!(prepared.native_fds + 4, held.native_fds);
        assert_eq!(prepared.backing_bytes, held.backing_bytes);
        assert_eq!(scope.snapshot().live_buffer_bytes, reader_bytes);
        let initializer = bank
            .reserve_process_temporary(INITIALIZER, 0, mode)
            .unwrap();
        drop(initializer);

        let destination = tempfile::tempdir().unwrap();
        fs::set_permissions(destination.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let root = File::open(destination.path()).unwrap();
        let seed = LayerSeedIo::admit(
            &root, &bank, &scope, resources::SelectedLayerRole::ProjectedArchiveLower,
        )
        .unwrap();
        let projection_bytes = size_of::<FirstArchiveProjection>()
            + first_pinned_archive(&request).unwrap().strip_prefix().len();
        let seed_pressure = bank
            .reserve_optional(
                BANK - bank.snapshot().retained_bytes - seed_headroom - projection_bytes,
                0,
                0,
            )
            .unwrap();
        let result = input.project_first_archive(&seed, Some(&replay), &scope, &|| true);
        if seed_headroom < DECODE_CONTROL {
            assert!(matches!(
                result,
                Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes, used, requested, limit,
                }) if requested == DECODE_CONTROL as u64 && used + requested == limit + 1
            ));
            assert!(fs::read_dir(destination.path()).unwrap().next().is_none());
        } else {
            let projected = result.unwrap().finish();
            assert_eq!(projected.outcome().sha256, digest);
            assert_eq!(projected.outcome().decoded_bytes, tar.len() as u64);
            assert_eq!(fs::read(destination.path().join("dir/body")).unwrap(), body);
            assert_eq!(scope.snapshot().source_attempts, 1);
        }
        assert_eq!(scope.first_error(), None);
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        drop((seed_pressure, seed, pressure));
        let retired = bank.snapshot();
        assert_eq!(retired.retained_bytes, baseline.retained_bytes);
        assert_eq!(retired.native_fds, baseline.native_fds);
        assert_eq!(retired.backing_bytes, baseline.backing_bytes);
    }
}

struct CaptureDescriptor {
    fd: i32,
    identity: (u64, u64),
}

impl CaptureDescriptor {
    fn of(file: &File) -> Self {
        let frame = file.metadata().unwrap();
        Self {
            fd: file.as_raw_fd(),
            identity: (frame.dev(), frame.ino()),
        }
    }

    fn assert_closed(self) {
        // Parallel tests may already have reused the descriptor number.
        match fs::metadata(format!("/proc/self/fd/{}", self.fd)) {
            Ok(current) => assert_ne!((current.dev(), current.ino()), self.identity),
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::NotFound),
        }
    }
}

#[test]
fn archive_capture_moves_actual_verified_file_into_rooted_extract_without_host_alias() {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source.tar.gz");
    let compressed = compressed(b"actual\0\xff");
    let sha: [u8; 32] = Sha256::digest(&compressed).into();
    fs::write(&source, &compressed).unwrap();
    let request = request(&source, sha);
    let bank = resources(16, 2 * CAPTURE_BYTES);
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let runtime = runtime();
    let capture = VerifiedWorkspaceArchiveCapture::capture(
        &request,
        &bank,
        &runtime,
        &ArchiveDistdirPolicy::default(),
        &scope,
        &|| true,
    )
    .unwrap();
    let file = capture.capture.verified_file(&scope, &|| true).unwrap();
    let descriptor = CaptureDescriptor::of(file);
    assert_eq!(capture.capture.digest(), sha);
    let frame = file.metadata().unwrap();
    assert_eq!(frame.len(), compressed.len() as u64);
    assert_eq!(frame.nlink(), 0);
    assert_eq!(bank.snapshot().peak_native_fds, 8);
    assert_eq!(bank.snapshot().native_fds, 1);
    {
        let _descriptors = bank.reserve(0, 15, 0).unwrap();
        assert!(matches!(
            bank.reserve(0, 1, 0),
            Err(error) if error.is_resource()
        ));
    }
    assert_eq!(bank.snapshot().peak_backing_bytes, CAPTURE_BYTES);
    let page_bytes = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap();
    let occupied = frame
        .len()
        .next_multiple_of(page_bytes)
        .max(frame.blocks() * 512);
    assert!(occupied < CAPTURE_BYTES);
    assert_eq!(bank.snapshot().backing_bytes, occupied);
    {
        let available = 2 * CAPTURE_BYTES - occupied;
        let _credit = bank.reserve(0, 0, available).unwrap();
        assert!(matches!(
            bank.reserve(0, 0, 1),
            Err(error) if error.is_resource()
        ));
    }
    // The original source may change after capture. Extraction retains the
    // verified actual capture; it never returns to that source pathname.
    fs::write(&source, b"changed after actual capture").unwrap();
    let display = fixture.path().join("display");
    let backing = fixture.path().join("backing");
    fs::create_dir(&display).unwrap();
    let fd = File::open(&display).unwrap();
    fs::rename(&display, &backing).unwrap();
    fs::create_dir(&display).unwrap();
    fs::write(display.join("untouched"), b"foreign").unwrap();
    let root = RootIo::new(
        &fd,
        io_limits(RepositoryWorkspaceMode::Archive, request.reservation()),
    )
    .unwrap();
    let mut decoded = 0;
    {
        let _decode = bank.reserve(IO_SCRATCH + DECODE_CONTROL, 4, 0).unwrap();
        assert_eq!(
            capture
                .extract_at(&root, &mut decoded, &scope, &|| true, None, None)
                .unwrap()
                .0,
            RepositoryWorkspaceResult::Archive(sha)
        );
    }
    assert!(decoded > 0);
    assert_eq!(fs::read(backing.join("dir/body")).unwrap(), b"actual\0\xff");
    assert_eq!(
        fs::metadata(backing.join("dir/body"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    assert_eq!(
        fs::metadata(backing.join("dir/body")).unwrap().mtime(),
        1_600_000_000
    );
    assert_eq!(fs::read(display.join("untouched")).unwrap(), b"foreign");
    drop(capture);
    descriptor.assert_closed();
    assert_eq!(
        (
            bank.snapshot().retained_bytes,
            bank.snapshot().native_fds,
            bank.snapshot().backing_bytes
        ),
        (baseline, 0, 0)
    );
    assert_eq!(scope.snapshot().live_buffer_bytes, 0);
    assert_eq!(scope.snapshot().live_decoder_bytes, 0);
}

#[test]
fn archive_capture_wrong_sha_and_non_archive_never_mint_a_verified_owner() {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source.tar.gz");
    fs::write(&source, compressed(b"body")).unwrap();
    let wrong = request(&source, [0; 32]);
    let bank = resources(16, CAPTURE_BYTES);
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let runtime = runtime();
    assert!(
        VerifiedWorkspaceArchiveCapture::capture(
            &wrong,
            &bank,
            &runtime,
            &ArchiveDistdirPolicy::default(),
            &scope,
            &|| true
        )
        .is_err()
    );
    assert_eq!(scope.snapshot().source_attempts, 1);
    assert_eq!(
        (
            bank.snapshot().retained_bytes,
            bank.snapshot().native_fds,
            bank.snapshot().backing_bytes
        ),
        (baseline, 0, 0)
    );
    let initial = RepositoryWorkspaceTranscript::new(wrong.reservation().clone(), 0o755).unwrap();
    let ordinary = initial
        .request(RepositoryWorkspaceOperation::Exists("".into()))
        .unwrap();
    let fresh = super::tests::scope();
    assert!(matches!(
        VerifiedWorkspaceArchiveCapture::capture(
            &ordinary,
            &bank,
            &runtime,
            &ArchiveDistdirPolicy::default(),
            &fresh,
            &|| true
        ),
        Err(PhysicalRootError::UnsupportedOperation)
    ));
    assert_eq!(fresh.snapshot().source_attempts, 0);
    assert_eq!(bank.snapshot().native_fds, 0);
}

#[test]
fn archive_capture_fd_and_backing_refusals_precede_source_io() {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source.tar.gz");
    let bytes = compressed(b"body");
    fs::write(&source, &bytes).unwrap();
    let request = request(&source, Sha256::digest(&bytes).into());
    let runtime = runtime();
    for (bank, receipt) in [
        (
            resources(7, CAPTURE_BYTES),
            (NativeResourceBank::NativeDescriptors, 8, 7),
        ),
        (
            resources(8, CAPTURE_BYTES - 1),
            (
                NativeResourceBank::BackingBytes,
                CAPTURE_BYTES,
                CAPTURE_BYTES - 1,
            ),
        ),
    ] {
        let baseline = bank.snapshot().retained_bytes;
        let scope = scope();
        assert!(matches!(
            VerifiedWorkspaceArchiveCapture::capture(
                &request,
                &bank,
                &runtime,
                &ArchiveDistdirPolicy::default(),
                &scope,
                &|| true
            ),
            Err(PhysicalRootError::ResourceLimit { bank, used: 0, requested, limit })
                if (bank, requested, limit) == receipt
        ));
        assert_eq!(scope.snapshot().source_attempts, 0);
        assert_eq!(scope.snapshot().transferred_bytes, 0);
        assert_eq!(
            (
                bank.snapshot().retained_bytes,
                bank.snapshot().native_fds,
                bank.snapshot().backing_bytes
            ),
            (baseline, 0, 0)
        );
    }
}

#[test]
fn archive_capture_verifier_rejects_bad_body_bounds_and_unsealable_inputs() {
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path().join("capture");
    let bytes = b"original";
    let limit = bytes.len() as u64;
    let actual = <[u8; 32]>::from(Sha256::digest(bytes));
    let scope = scope();
    let bank = resources(4, 4 * limit);
    let verify = |file, expected| {
        CompressedCapture::finish(
            file,
            expected,
            limit,
            &scope,
            &|| true,
            bank.reserve(64 * 1024, 1, 0).unwrap(),
            bank.reserve(0, 0, limit).unwrap(),
        )
    };
    let credit_before = bank.snapshot().retained_bytes;
    for changed in [b"short".as_slice(), b"original plus one", b"ORIGINAL"] {
        let mut file = CompressedCapture::open_writer().unwrap();
        file.write_all(changed).unwrap();
        let descriptor = CaptureDescriptor::of(&file);
        assert!(verify(file, Some(actual)).is_err());
        descriptor.assert_closed();
        assert_eq!(bank.snapshot().backing_bytes, 0);
    }
    let mut too_large = CompressedCapture::open_writer().unwrap();
    too_large.write_all(b"original!").unwrap();
    assert!(verify(too_large, None).is_err());

    fs::write(&path, bytes).unwrap();
    fs::hard_link(&path, fixture.path().join("alias")).unwrap();
    assert!(verify(File::open(&path).unwrap(), Some(actual)).is_err());
    assert!(verify(File::open(fixture.path()).unwrap(), None).is_err());

    let writer = CompressedCapture::open_writer().unwrap();
    assert_eq!(
        unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_ADD_SEALS, libc::F_SEAL_SEAL) },
        0
    );
    assert!(verify(writer, None).is_err());

    let mut exact = CompressedCapture::open_writer().unwrap();
    exact.write_all(bytes).unwrap();
    let verified = verify(exact, Some(actual)).unwrap();
    assert_eq!(verified.digest(), actual);
    drop(verified);
    assert_eq!(bank.snapshot().retained_bytes, credit_before);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(bank.snapshot().backing_bytes, 0);
}

#[test]
fn archive_capture_verifier_accepts_exact_bytes_above_filebytes_cap_and_refuses_metadata_oversize()
{
    let bytes = vec![0xab; 1024 * 1024 + 1];
    let expected = <[u8; 32]>::from(Sha256::digest(&bytes));
    let bank = resources(4, CAPTURE_BYTES);
    let scope = scope();
    let finish = |file, digest, active: &dyn Fn() -> bool| {
        CompressedCapture::finish(
            file,
            digest,
            CAPTURE_BYTES,
            &scope,
            active,
            bank.reserve(64 * 1024, 1, 0).unwrap(),
            bank.reserve(0, 0, CAPTURE_BYTES).unwrap(),
        )
    };
    let mut file = CompressedCapture::open_writer().unwrap();
    file.write_all(&bytes).unwrap();
    let verified = finish(file, Some(expected), &|| true).unwrap();
    assert_eq!(verified.digest(), expected);
    drop(verified);

    let large = CompressedCapture::open_writer().unwrap();
    large.set_len(CAPTURE_BYTES + 1).unwrap();
    let calls = Cell::new(0);
    let active = || {
        calls.set(calls.get() + 1);
        true
    };
    assert!(finish(large, None, &active).is_err());
    assert_eq!(calls.get(), 1);
    assert_eq!(bank.snapshot().backing_bytes, 0);
}

#[test]
fn archive_capture_seals_block_mutation_and_foreign_scope_refuses_before_root_writes() {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source.tar.gz");
    let bytes = compressed(b"body");
    fs::write(&source, &bytes).unwrap();
    let request = request(&source, Sha256::digest(&bytes).into());
    let bank = resources(16, CAPTURE_BYTES);
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let runtime = runtime();
    let capture = VerifiedWorkspaceArchiveCapture::capture(
        &request,
        &bank,
        &runtime,
        &ArchiveDistdirPolicy::default(),
        &scope,
        &|| true,
    )
    .unwrap();
    let destination = fixture.path().join("destination");
    fs::create_dir(&destination).unwrap();
    let fd = File::open(&destination).unwrap();
    let root = RootIo::new(
        &fd,
        io_limits(RepositoryWorkspaceMode::Archive, request.reservation()),
    )
    .unwrap();
    assert!(matches!(
        capture.extract_at(&root, &mut 0, &super::tests::scope(), &|| true, None, None),
        Err(PhysicalRootError::SourceService(
            SourceServiceError::ForeignScope
        ))
    ));
    let mut file = capture.capture.verified_file(&scope, &|| true).unwrap();
    assert_eq!(
        file.write(b"mutation").unwrap_err().raw_os_error(),
        Some(libc::EPERM)
    );
    assert_eq!(fs::read_dir(&destination).unwrap().count(), 0);
    drop(capture);
    assert_eq!(
        (
            bank.snapshot().retained_bytes,
            bank.snapshot().native_fds,
            bank.snapshot().backing_bytes
        ),
        (baseline, 0, 0)
    );
}

#[test]
fn archive_capture_cancellation_at_acquisition_verification_and_decode_retires_owners() {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source.tar.gz");
    let bytes = compressed(b"body");
    fs::write(&source, &bytes).unwrap();
    let request = request(&source, Sha256::digest(&bytes).into());
    let bank = resources(16, CAPTURE_BYTES);
    let baseline = bank.snapshot().retained_bytes;
    let runtime = runtime();
    let canceled = scope();
    canceled.cancel();
    assert!(
        VerifiedWorkspaceArchiveCapture::capture(
            &request,
            &bank,
            &runtime,
            &ArchiveDistdirPolicy::default(),
            &canceled,
            &|| true
        )
        .is_err()
    );
    let scope = scope();
    assert!(
        VerifiedWorkspaceArchiveCapture::capture(
            &request,
            &bank,
            &runtime,
            &ArchiveDistdirPolicy::default(),
            &scope,
            &|| false
        )
        .is_err()
    );
    let capture = VerifiedWorkspaceArchiveCapture::capture(
        &request,
        &bank,
        &runtime,
        &ArchiveDistdirPolicy::default(),
        &scope,
        &|| true,
    )
    .unwrap();
    let descriptor =
        CaptureDescriptor::of(capture.capture.verified_file(&scope, &|| true).unwrap());
    let fd = File::open(fixture.path()).unwrap();
    let root = RootIo::new(
        &fd,
        io_limits(RepositoryWorkspaceMode::Archive, request.reservation()),
    )
    .unwrap();
    assert_eq!(scope.snapshot().decoded_bytes, 0);
    let cancel_during_decode = || {
        if scope.snapshot().decoded_bytes > 0 {
            scope.cancel();
        }
        true
    };
    assert!(matches!(
        capture.extract_at(&root, &mut 0, &scope, &cancel_during_decode, None, None),
        Err(PhysicalRootError::SourceService(
            SourceServiceError::Cancelled
        ))
    ));
    let counters = scope.snapshot();
    assert!(counters.decoded_bytes > 0);
    assert_eq!(
        (counters.live_buffer_bytes, counters.live_decoder_bytes),
        (0, 0)
    );
    drop(capture);
    descriptor.assert_closed();
    assert_eq!(
        (
            bank.snapshot().retained_bytes,
            bank.snapshot().native_fds,
            bank.snapshot().backing_bytes
        ),
        (baseline, 0, 0)
    );
    let mut file = CompressedCapture::open_writer().unwrap();
    file.write_all(&bytes).unwrap();
    let descriptor = CaptureDescriptor::of(&file);
    let live = super::tests::scope();
    let calls = Cell::new(0);
    let active = || {
        let n = calls.get();
        calls.set(n + 1);
        if n == 1 {
            live.cancel();
        }
        true
    };
    assert!(
        CompressedCapture::finish(
            file,
            Some(Sha256::digest(&bytes).into()),
            CAPTURE_BYTES,
            &live,
            &active,
            bank.reserve(64 * 1024, 1, 0).unwrap(),
            bank.reserve(0, 0, CAPTURE_BYTES).unwrap(),
        )
        .is_err()
    );
    descriptor.assert_closed();
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(bank.snapshot().backing_bytes, 0);
}

#[path = "tests/optional_checksum_tests.rs"]
mod optional_checksum_tests;
