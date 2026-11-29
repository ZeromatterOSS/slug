//! General omission observes bytes; these ordinary rooted kernels admit no mount.
use super::*;

fn unpinned(urls: Arc<[compact_str::CompactString]>, instance: u64) -> RepositoryWorkspaceRequest {
    RepositoryWorkspaceTranscript::new(
        reservation(Path::new("/absent/optional-archive-root"), instance),
        0o755,
    )
    .unwrap()
    .request(RepositoryWorkspaceOperation::Archive(
        GeneratedRepositoryArchiveEffect::new(
            urls,
            None,
            "prefix".into(),
            GeneratedRepositoryArchiveFormat::TarGz,
            "observed-archive".into(),
            "".into(),
        )
        .unwrap(),
    ))
    .unwrap()
}

#[test]
fn omitted_checksum_observes_same_file_url_a_b_a_and_bypasses_distdir() {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source.tar.gz");
    let distdir = fixture.path().join("distdir");
    fs::create_dir(&distdir).unwrap();
    fs::write(
        distdir.join("source.tar.gz"),
        compressed(b"wrong distdir body"),
    )
    .unwrap();
    let hints =
        ArchiveDistdirPolicy::from_request(fixture.path(), &[distdir.to_str().unwrap().to_owned()])
            .unwrap();
    let url = url::Url::from_file_path(&source).unwrap().to_string();
    let bank = resources(16, 2 * CAPTURE_BYTES);
    let baseline = bank.snapshot().retained_bytes;
    let runtime = runtime();
    let mut observed = Vec::new();
    let mut work_rows = Vec::new();
    for (index, body) in [b"A".as_slice(), b"B".as_slice(), b"A".as_slice()]
        .into_iter()
        .enumerate()
    {
        let bytes = compressed(body);
        let actual: [u8; 32] = Sha256::digest(&bytes).into();
        fs::write(&source, &bytes).unwrap();
        let request = unpinned(Arc::from([url.clone().into()]), 880 + index as u64);
        let scope = scope();
        let work = crate::runtime::repository_archive_checksum::work_for_test::begin();
        let capture = VerifiedWorkspaceArchiveCapture::capture(
            &request,
            &bank,
            &runtime,
            &hints,
            &scope,
            &|| true,
        )
        .unwrap();
        assert_eq!(capture.capture.digest(), actual);
        let file = capture.capture.verified_file(&scope, &|| true).unwrap();
        assert_eq!(file.metadata().unwrap().len(), bytes.len() as u64);
        assert_eq!(scope.snapshot().source_attempts, 1);
        work_rows.push((bytes.len() as u64, work.snapshot()));
        drop(work);
        let descriptor = CaptureDescriptor::of(file);
        // Exact captured bytes survive a later source mutation; a later command
        // still has to reopen the URL and observe that command's current bytes.
        fs::write(&source, b"changed after capture").unwrap();
        let destination = tempfile::tempdir_in(fixture.path()).unwrap();
        let root = File::open(destination.path()).unwrap();
        let io = RootIo::new(
            &root,
            io_limits(RepositoryWorkspaceMode::Archive, request.reservation()),
        )
        .unwrap();
        let mut decoded = 0;
        {
            let _decode = bank.reserve(IO_SCRATCH + DECODE_CONTROL, 4, 0).unwrap();
            assert_eq!(
                capture
                    .extract_at(&io, &mut decoded, &scope, &|| true, None, None)
                    .unwrap()
                    .0,
                RepositoryWorkspaceResult::Archive(actual)
            );
        }
        assert!(decoded > 0);
        assert_eq!(fs::read(destination.path().join("dir/body")).unwrap(), body);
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
        observed.push(actual);
    }
    assert_ne!(observed[0], observed[1]);
    assert_eq!(observed[0], observed[2]);
    // Finish every real A/B/A observation, extraction, FD and bank retirement
    // assertion before testing discarded acquisition work. Captured-FD SHA
    // remains mandatory even when the acquisition expectation is absent.
    assert_eq!(work_rows.len(), 3);
    for (length, work) in &work_rows {
        assert!(*length > 0);
        assert_eq!(work.copied, *length);
        assert_eq!(work.verified, *length);
    }
    for (_, work) in work_rows {
        assert_eq!(work.hashed, 0);
    }
}

#[test]
fn omitted_expectation_keeps_full_fd_hash_eof_frame_and_cancellation_checks() {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source.tar.gz");
    let bytes = compressed(b"data");
    fs::write(&source, &bytes).unwrap();
    let request = unpinned(
        Arc::from([url::Url::from_file_path(&source)
            .unwrap()
            .to_string()
            .into()]),
        884,
    );
    let bank = resources(16, 2 * CAPTURE_BYTES);
    let baseline = bank.snapshot().retained_bytes;
    let runtime = runtime();
    let live = scope();
    assert!(
        VerifiedWorkspaceArchiveCapture::capture(
            &request,
            &bank,
            &runtime,
            &ArchiveDistdirPolicy::default(),
            &live,
            &|| false,
        )
        .is_err()
    );
    assert_eq!(live.snapshot().source_attempts, 0);
    let capture = VerifiedWorkspaceArchiveCapture::capture(
        &request,
        &bank,
        &runtime,
        &ArchiveDistdirPolicy::default(),
        &live,
        &|| true,
    )
    .unwrap();
    let file = capture.capture.verified_file(&live, &|| true).unwrap();
    let actual: [u8; 32] = Sha256::digest(&bytes).into();
    assert_eq!(capture.capture.digest(), actual);
    let destination = tempfile::tempdir_in(fixture.path()).unwrap();
    let root = File::open(destination.path()).unwrap();
    let io = RootIo::new(
        &root,
        io_limits(RepositoryWorkspaceMode::Archive, request.reservation()),
    )
    .unwrap();
    let mut decoded = 0;
    assert!(
        capture
            .extract_at(&io, &mut decoded, &live, &|| false, None, None)
            .is_err()
    );
    assert_eq!(decoded, 0);
    // A reported capture has finished its full hash. Its original and
    // duplicate writers cannot change it after that point.
    let mut alias = file.try_clone().unwrap();
    assert_eq!(
        alias.write(b"x").unwrap_err().raw_os_error(),
        Some(libc::EPERM)
    );
    assert_eq!(
        file.set_len(1).unwrap_err().raw_os_error(),
        Some(libc::EPERM)
    );
    let descriptor = CaptureDescriptor::of(file);
    drop(alias);
    let foreign = scope();
    assert!(
        capture
            .extract_at(&io, &mut decoded, &foreign, &|| true, None, None)
            .is_err()
    );
    assert_eq!(decoded, 0);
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
}

#[test]
fn omitted_expectation_cannot_select_an_expected_hash_offline_backing() {
    use std::net::TcpListener;

    use crate::runtime::dice::source_service::OfflineArchiveBacking;
    // The existing backing API takes a static original URL. Reserve a bounded
    // choice of static loopback ports, then close the selected listener.
    let (url, listener) = [
        ("https://127.0.0.1:39761/archive.tar.gz", "127.0.0.1:39761"),
        ("https://127.0.0.1:39762/archive.tar.gz", "127.0.0.1:39762"),
        ("https://127.0.0.1:39763/archive.tar.gz", "127.0.0.1:39763"),
    ]
    .into_iter()
    .find_map(|(url, address)| {
        TcpListener::bind(address)
            .ok()
            .map(|listener| (url, listener))
    })
    .expect("one loopback test port available");
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("offline.tar.gz");
    let bytes = compressed(b"offline only with a declared digest");
    fs::write(&source, &bytes).unwrap();
    let actual: [u8; 32] = Sha256::digest(&bytes).into();
    let backing =
        OfflineArchiveBacking::new(url, actual, NormalizedAbsolutePath::new(source).unwrap());
    let fresh = || {
        let deadline = Instant::now() + Duration::from_secs(2);
        SourceServiceScope::new_for_test_with_offline_archive(
            NormalizedAbsolutePath::new(fixture.path()).unwrap(),
            deadline,
            deadline + Duration::from_secs(1),
            SourceServiceLimits::default(),
            None,
            Some(backing.clone()),
            false,
        )
        .unwrap()
    };
    let runtime = runtime();
    let urls = vec![url.to_owned()];
    let bank = resources(8, CAPTURE_BYTES);
    let capture = |expected, scope: &Arc<SourceServiceScope>| {
        let control = bank.reserve(CAPTURE_SCRATCH, 1, 0).unwrap();
        let storage = bank.reserve(0, 0, CAPTURE_BYTES).unwrap();
        SealedCompressedInput::acquire(
            &urls,
            expected,
            "generated archive",
            &runtime,
            &|| true,
            scope,
            &ArchiveDistdirPolicy::default(),
            #[cfg(all(test, feature = "native-probe-observer"))]
            None,
        )?
        .into_capture(&|| true, control, storage)
    };
    let pinned = fresh();
    let closed = capture(Some(actual), &pinned).unwrap();
    use std::os::unix::fs::FileExt;
    let mut received = vec![0; bytes.len()];
    closed
        .verified_file(&pinned, &|| true)
        .unwrap()
        .read_exact_at(&mut received, 0)
        .unwrap();
    assert_eq!(received, bytes);
    drop(closed);
    assert_eq!(pinned.snapshot().source_attempts, 1);
    drop(listener);
    let omitted = fresh();
    assert!(capture(None, &omitted).is_err());
    assert_eq!(omitted.snapshot().source_attempts, 1);
    assert_eq!(omitted.snapshot().transferred_bytes, 0);
    assert_eq!(omitted.snapshot().live_buffer_bytes, 0);
}

#[test]
fn direct_legacy_archive_request_refuses_omission_before_acquisition() {
    use slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan;
    use slug_bzlmod_v2::RepositoryFilesystemCallId;
    use slug_bzlmod_v2::RepositoryFilesystemOperation;
    use slug_bzlmod_v2::RepositoryFilesystemRequest;
    let owner = crate::runtime::dice::physical_root_owner_for_test();
    let request = Arc::new(RepositoryFilesystemRequest::new(
        RepositoryFilesystemCallId::new(owner, 0, 0),
        "legacy".into(),
        RepositoryFilesystemOperation::Archive(
            GeneratedRepositoryArchiveEffect::new(
                Arc::from(["file:///does-not-exist.tar.gz".into()]),
                None,
                "".into(),
                GeneratedRepositoryArchiveFormat::TarGz,
                "".into(),
                "".into(),
            )
            .unwrap(),
        ),
        GeneratedRepositoryFileEffectPlan::builder().finish(),
    ));
    let mut progress =
        crate::runtime::repository_filesystem_progress::RepositoryFilesystemProgress::default();
    let scope = scope();
    let error = progress
        .complete_call(
            &request,
            &runtime(),
            &|| true,
            Some(&scope),
            &ArchiveDistdirPolicy::default(),
        )
        .unwrap_err();
    assert!(error.message.contains("command-fresh General workspace"));
    assert_eq!(scope.snapshot().source_attempts, 0);
    assert!(progress.provisional_paths().is_empty());
}
