//! Installed mount qualification. Its raw descriptors remain test-owned.
use std::io::Read;
use std::io::Write;
use std::time::Duration;
use std::time::Instant;

use sha2::Digest;
use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;

use super::*;
use crate::runtime::repository_physical_root::native_tests::reservation;
use crate::runtime::repository_physical_root::snapshot::retained_pressure_test;
use crate::runtime::repository_root_io::WriteMode;

#[path = "archive_mount_group_tests.rs"]
mod mount_group;

fn archive_request(
    reservation: Arc<RepositoryWorkspaceReservation>,
    source: &Path,
    digest: [u8; 32],
    strip_prefix: &str,
    format: GeneratedRepositoryArchiveFormat,
) -> RepositoryWorkspaceRequest {
    let url = url::Url::from_file_path(source).unwrap();
    let archive = GeneratedRepositoryArchiveEffect::new(
        Arc::from([url.as_str().into()]),
        Some(digest),
        strip_prefix.into(),
        format,
        "".into(),
        "".into(),
    )
    .unwrap();
    RepositoryWorkspaceTranscript::new(reservation, 0o755)
        .unwrap()
        .request(RepositoryWorkspaceOperation::Archive(archive))
        .unwrap()
}

fn tiny_archive(body: &[u8]) -> (tempfile::NamedTempFile, [u8; 32]){
    tiny_archive_rows(body, 0)
}

fn tiny_archive_rows(body: &[u8], extra_rows: usize) -> (tempfile::NamedTempFile, [u8; 32]) {
    let mut tar = tar::Builder::new(Vec::new());
    let mut append = |path: &str, bytes: &[u8]| {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o755);
        header.set_size(bytes.len() as u64);
        header.set_mtime(1_600_000_000);
        tar.append_data(&mut header, path, bytes).unwrap();
    };
    append("package/data", body);
    for index in 0..extra_rows {
        append(&format!("package/empty-{index:02}"), b"");
    }
    let bytes = tar.into_inner().unwrap();
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(&bytes).unwrap();
    let bytes = gzip.finish().unwrap();
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&bytes).unwrap();
    file.flush().unwrap();
    (file, sha2::Sha256::digest(&bytes).into())
}

fn archive_fixture<'a>(
    fixture: &'a tempfile::NamedTempFile,
    fixture_digest: [u8; 32],
    rustc: Option<&'a Path>,
) -> (
    &'a Path,
    [u8; 32],
    &'static str,
    GeneratedRepositoryArchiveFormat,
    &'static Path,
) {
    if let Some(file) = rustc {
        let digest =
            hex::decode("0aa143cf401827874af7114f6466c0c87d4e31dfd6a2355c50db2e0c71bd45c7")
                .unwrap();
        (
            file,
            digest.try_into().unwrap(),
            "rustc-nightly-x86_64-unknown-linux-gnu/rustc",
            GeneratedRepositoryArchiveFormat::TarXz,
            Path::new("bin/rustc"),
        )
    } else {
        (
            fixture.path(),
            fixture_digest,
            "package",
            GeneratedRepositoryArchiveFormat::TarGz,
            Path::new("data"),
        )
    }
}

#[test]
#[ignore = "requires the installed repository helper and unprivileged overlayfs"]
fn installed_archive_overlay_hands_off_and_seals_both_backings() {
    let path = "/__slug_repositories__/archive_overlay_fixture";
    let peer_reservation =
        reservation(Path::new("/__slug_repositories__/archive_overlay_peer"), 32);
    let reservation = reservation(Path::new(path), 31);
    let limits = io_limits(RepositoryWorkspaceMode::Archive, &reservation);
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(512 << 20, 512, 8 << 30).unwrap(),
    )
    .unwrap();
    let work = Instant::now() + Duration::from_secs(27);
    let scope = SourceServiceScope::new_command(
        reservation.workspace().clone(),
        work,
        work + Duration::from_secs(2),
        Default::default(),
        resources.clone(),
    )
    .unwrap();
    let command = RepositoryWorkspaceCommand::new(
        reservation.workspace().clone(),
        reservation.lease(),
        reservation.limits(),
        resources.clone(),
        scope.clone(),
        &|| true,
    )
    .unwrap();
    let retirement = command.retirement_observer();
    let launcher = command.launcher();
    let baseline = resources.snapshot();
    let baseline_owners = retirement.owner_count_for_test();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let fixture_body = [b'L'; 8192];
    let (fixture, fixture_digest) = tiny_archive(&fixture_body);
    let rustc = std::env::var_os("SLUG_PINNED_RUSTC_LAYER").map(std::path::PathBuf::from);
    let (file, digest, prefix, format, entry) =
        archive_fixture(&fixture, fixture_digest, rustc.as_deref());
    let replay = (format == GeneratedRepositoryArchiveFormat::TarXz)
        .then(|| resources.enable_archive_replay(2).unwrap());
    let request = archive_request(reservation.clone(), file, digest, prefix, format);
    let distdirs = ArchiveDistdirPolicy::default();
    let bootstrap =
        launch::BootstrapLaunch::new(reservation, resources.clone(), scope.clone(), &|| true)
            .unwrap();
    let (seed, initial) = runtime
        .block_on(process_owner::run(
            bootstrap,
            launcher.platform().unwrap(),
            &|| true,
        ))
        .unwrap();
    let domain = NativeMountDomain::from_initial(&seed, &initial, &scope, &|| true).unwrap();
    drop((seed, initial));
    let pre_projection = scope.snapshot();
    let (mut lower, first) = SealedArchiveLower::initialize(
        &request,
        &domain,
        &scope,
        &resources,
        retirement.clone(),
        launcher,
        &runtime,
        &distdirs,
        &|| true,
    )
    .unwrap();
    drop(domain);
    let retained_control = arc_bytes::<ResourceCredit>().unwrap()
        + std::mem::size_of::<SealedLower>();
    assert!(retained_control < super::super::runtime_control_bytes().unwrap());
    assert_eq!(lower.mount._credit.bytes.charged_bytes(), retained_control);
    let shared = lower.mount._credit.replay_slots();
    assert_eq!(shared.fds, 0);
    assert_eq!(shared.backing, lower.usage.bytes);
    let descriptors = lower.mount._root_credit.as_ref().unwrap().replay_slots();
    assert_eq!(descriptors.fds, 1);
    assert_eq!(descriptors.backing, 0);
    let after_projection = scope.snapshot();
    assert_eq!(first.reservation, *request.reservation());
    assert_eq!(first.outcome.unwrap().sha256, digest);
    let decoded = first.outcome.unwrap().decoded_bytes;
    let compressed = file.metadata().unwrap().len();
    assert_eq!(
        after_projection.source_attempts,
        pre_projection.source_attempts + 1
    );
    assert_eq!(
        after_projection.transferred_bytes - pre_projection.transferred_bytes,
        compressed
    );
    assert_eq!(
        after_projection.decoded_bytes - pre_projection.decoded_bytes,
        decoded
    );
    let extracted = if rustc.is_some() {
        388_931_931
    } else {
        fixture_body.len() as u64
    };
    assert_eq!(
        after_projection.written_bytes - pre_projection.written_bytes,
        compressed + extracted
    );
    let next = archive_request(peer_reservation.clone(), file, digest, prefix, format);
    let other_format = if format == GeneratedRepositoryArchiveFormat::TarXz {
        GeneratedRepositoryArchiveFormat::TarGz
    } else {
        GeneratedRepositoryArchiveFormat::TarXz
    };
    let mut other_digest = digest;
    other_digest[0] ^= 1;
    for (selected_digest, selected_prefix, selected_format) in [
        (digest, "", format),
        (digest, prefix, other_format),
        (other_digest, prefix, format),
    ] {
        let mismatched = archive_request(
            peer_reservation.clone(),
            file,
            selected_digest,
            selected_prefix,
            selected_format,
        );
        let (returned, view) = lower
            .reuse(&mismatched, &runtime, &distdirs, &scope, launcher, &|| true)
            .unwrap();
        assert!(view.is_none());
        lower = returned;
    }
    let projection = &lower.projection;
    let foreign = Arc::new(
        RepositoryWorkspaceReservation::new(
            peer_reservation.workspace().clone(),
            peer_reservation.owner().clone(),
            peer_reservation.repository().clone(),
            peer_reservation.ordinal(),
            peer_reservation.expected_repo_spec().clone(),
            peer_reservation.display_root().clone(),
            peer_reservation.instance(),
            peer_reservation.lease() + 1,
            peer_reservation.limits(),
        )
        .unwrap(),
    );
    let foreign = archive_request(foreign, file, digest, prefix, format);
    assert!(matches!(
        projection.verify_current(&foreign, &runtime, &distdirs, &scope, &|| true),
        Err(PhysicalRootError::Reservation)
    ));
    let different_mode = RepositoryWorkspaceTranscript::new(peer_reservation.clone(), 0o700)
        .unwrap()
        .request(next.operation().clone())
        .unwrap();
    assert!(matches!(
        projection.verify_current(&different_mode, &runtime, &distdirs, &scope, &|| true),
        Err(PhysicalRootError::Reservation)
    ));
    assert_eq!(
        scope.snapshot().source_attempts,
        after_projection.source_attempts
    );
    let (lower, peer) = lower
        .reuse(&next, &runtime, &distdirs, &scope, launcher, &|| true)
        .unwrap();
    let peer = peer.unwrap();
    assert_eq!(peer.reservation, *next.reservation());
    assert_eq!(peer.outcome.unwrap().sha256, digest);
    assert_eq!(peer.outcome.unwrap().decoded_bytes, decoded);
    let after_current = scope.snapshot();
    assert_eq!(
        after_current.source_attempts,
        after_projection.source_attempts + 1
    );
    assert_eq!(
        after_current.transferred_bytes - after_projection.transferred_bytes,
        compressed
    );
    assert_eq!(after_current.written_bytes, after_projection.written_bytes);
    assert_eq!(after_current.decoded_bytes, after_projection.decoded_bytes);
    if let Some(replay) = replay {
        // A separate acquisition can use the verified TAR after the real
        // lower setup has reaped. The fresh pin still charges source transfer.
        let capture = archive::VerifiedWorkspaceArchiveCapture::capture(
            &next,
            &resources,
            &runtime,
            &distdirs,
            &scope,
            &|| true,
        )
        .unwrap();
        let after_capture = scope.snapshot();
        assert_eq!(
            after_capture.source_attempts,
            after_current.source_attempts + 1
        );
        assert_eq!(
            after_capture.transferred_bytes - after_current.transferred_bytes,
            compressed,
        );
        assert_eq!(after_capture.written_bytes, after_current.written_bytes);
        drop((capture, replay));
    }
    let mut different_source = tempfile::NamedTempFile::new().unwrap();
    different_source
        .write_all(b"changed current source")
        .unwrap();
    different_source.flush().unwrap();
    let drift = archive_request(
        peer_reservation,
        different_source.path(),
        digest,
        prefix,
        format,
    );
    let lower_debit = if rustc.is_some() {
        512 << 20
    } else {
        FrozenArchiveQuota::MINIMUM.bytes()
    };
    assert_eq!(lower.usage.bytes, lower_debit);
    let sealed_io = RootIo::new(&lower.mount.root.file, limits).unwrap();
    let metadata = sealed_io.lstat(entry).unwrap();
    assert!(metadata.st_size > 0 && metadata.st_size <= 1024 * 1024);
    // Read only the selected executable. The decoder above streamed the complete tree.
    let mut body = Vec::new();
    sealed_io
        .open_read_regular(entry)
        .unwrap()
        .read_to_end(&mut body)
        .unwrap();
    if rustc.is_some() {
        assert!(body.starts_with(b"\x7fELF"));
    } else {
        assert_eq!(body, fixture_body);
    }
    assert_eq!(metadata.st_mode & 0o777, 0o755);
    assert!(matches!(
        lower.reuse(&drift, &runtime, &distdirs, &scope, launcher, &|| true),
        Err(PhysicalRootError::Mutation(_))
    ));
    let verified = after_current.transferred_bytes - after_projection.transferred_bytes;
    println!(
        "ARCHIVE_LOWER decoded={decoded} projected={extracted} verified={verified} warm_decoded=0 warm_writes=0"
    );
    runtime.block_on(async {
        let pin = first.view.mount.owner.clone();
        assert!(Arc::ptr_eq(&pin, &first.upper.mount.owner));
        {
            let _received = resources.reserve(0, 2, 0).unwrap();
            let owner = File::open("/proc/self/ns/user").unwrap();
            let foreign = namespace_identity(&owner).unwrap();
            let mount = &first.view.mount;
            assert_ne!(foreign, mount.namespace);
            let words = [
                mount.attached.device,
                mount.attached.inode,
                mount.attached.mount,
                mount.detached.device,
                mount.detached.inode,
                mount.detached.mount,
                foreign.device,
                foreign.inode,
            ];
            assert!(matches!(
                attest_successor_mount(
                    &first.view.file,
                    mount.token.try_clone().unwrap(),
                    owner,
                    words,
                    &resources,
                    MountRootKind::ArchiveOverlay,
                    Some(mount),
                ),
                Err(PhysicalRootError::Backing)
            ));
        }
        assert_ne!(
            first.view.mount.attached.device,
            peer.view.mount.attached.device
        );
        // The blank uppers still have the same capacity and usage.
        assert!(
            check_archive_overlay_quota(
                &first.view.file,
                &peer.upper.file,
                PROJECTED_ARCHIVE_UPPER_QUOTA,
                false,
            )
            .is_err()
        );
        assert_eq!(
            resources.snapshot().backing_bytes,
            lower_debit + 2 * PROJECTED_ARCHIVE_UPPER_QUOTA.0
        );
        let file = entry;
        let before = quota::facts_for_quota(&first.upper.file, first.upper_quota).unwrap();
        assert!(before.used_inodes <= FrozenArchiveQuota::MINIMUM.inodes());
        assert!(
            quota::ArchiveUpperGrowth::for_operation(
                before,
                &RepositoryWorkspaceOperation::File {
                    path: file.to_str().unwrap().into(),
                    body: RepositoryWorkspaceBody::from_arc(Arc::from(&b"private"[..])),
                    mode: 0o640,
                },
            )
            .unwrap()
            .is_none()
        );
        RootIo::new(&first.view.file, limits)
            .unwrap()
            .write_file(file, b"private", 0o640, WriteMode::ReplaceRegular, &|| true)
            .unwrap();
        let read = |root: &File| {
            let mut bytes = Vec::new();
            RootIo::new(root, limits)
                .unwrap()
                .open_read_regular(file)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            bytes
        };
        assert_eq!(read(&peer.view.file), body);
        let aliases = resources.reserve(0, 2, 0).unwrap();
        let old_view = first.view.file.try_clone().unwrap();
        let old_upper = first.upper.file.try_clone().unwrap();
        let id = first.view.mount.attached;
        let SealedArchiveOverlay(sealed) = first.seal(launcher, &|| true).await.unwrap();
        assert!(same_backing(id, sealed.view.mount.attached));
        assert!(Arc::ptr_eq(&pin, &sealed.view.mount.owner));
        assert!(Arc::ptr_eq(&pin, &sealed.upper.mount.owner));
        assert_eq!(sealed.frozen_upper, Some(FrozenArchiveQuota::MINIMUM));
        assert_eq!(read(&sealed.view.file), b"private");
        for file in [&old_view, &old_upper] {
            readonly::check_readonly(file).unwrap();
            let error = RootIo::new(file, limits)
                .unwrap()
                .write_file(
                    Path::new("late"),
                    b"refused",
                    0o644,
                    WriteMode::CreateNew,
                    &|| true,
                )
                .unwrap_err();
            assert_eq!(error.raw_os_error(), Some(libc::EROFS));
        }
        drop((old_view, old_upper, aliases, sealed, pin));
        assert_eq!(
            resources.snapshot().backing_bytes,
            lower_debit + PROJECTED_ARCHIVE_UPPER_QUOTA.0
        );
        readonly::check_writable(&peer.view.file).unwrap();
        assert_eq!(read(&peer.view.file), body);

        // A raw upper writer is outside the view. Its existence must still
        // prevent the pair from being published as sealed.
        let backing = peer.backing.clone();
        let writer_credit = resources.reserve(0, 1, 0).unwrap();
        let writer = RootIo::new(&peer.upper.file, limits)
            .unwrap()
            .open_write_regular(Path::new("held-writer"), WriteMode::CreateNew)
            .unwrap();
        let result = peer.seal(launcher, &|| true).await;
        assert!(matches!(result, Err(PhysicalRootError::Io(error))
            if error.to_string() == format!("repository helper stage 24 errno {}", libc::EBUSY)));
        assert_eq!(
            resources.snapshot().backing_bytes,
            lower_debit + PROJECTED_ARCHIVE_UPPER_QUOTA.0
        );
        drop((writer, writer_credit, backing));
    });
    let _drained = runtime
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(2), retirement.close_process_jobs()).await
        })
        .unwrap()
        .unwrap();
    let final_state = resources.snapshot();
    assert_eq!(final_state.retained_bytes, baseline.retained_bytes);
    assert_eq!(final_state.native_fds, baseline.native_fds);
    assert_eq!(final_state.backing_bytes, baseline.backing_bytes);
    assert_eq!(retirement.owner_count_for_test(), baseline_owners);
}

#[test]
#[ignore = "requires the installed helper, a claimed repository and unprivileged overlayfs"]
fn installed_archive_projection_publishes_complete_command_successors() {
    run_archive_projection_command(None);
}

#[test]
#[ignore = "requires the pinned installed repository helper and unprivileged overlayfs"]
fn installed_archive_snapshot_retained_reuses_command_comparison_credit() {
    run_archive_projection_command(Some(retained_pressure_test::Checkpoint::Retained));
}

#[test]
#[ignore = "requires the pinned installed repository helper and unprivileged overlayfs"]
fn installed_archive_completion_uses_retired_capture_control() {
    run_archive_projection_command(Some(
        retained_pressure_test::Checkpoint::CompletionScratch { prior_room: 813 },
    ));
}

#[test]
#[ignore = "requires the pinned installed repository helper and unprivileged overlayfs"]
fn installed_archive_retires_shared_request_owners_before_snapshot_retention() {
    run_archive_projection_command(Some(retained_pressure_test::Checkpoint::ProjectedArchive));
}

fn run_archive_projection_command(checkpoint: Option<retained_pressure_test::Checkpoint>) {
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::RepositoryMaterializationGeneration;
    use slug_bzlmod_v2::RepositoryMaterializationKind;
    use slug_bzlmod_v2::RepositoryMaterializationRequest;
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;
    use slug_bzlmod_v2::RepositoryWorkspaceNode;
    use slug_bzlmod_v2::RepositoryWorkspaceResult;
    use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
    use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;
    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::CanonicalRepoName;
    use starlark_map::small_map::SmallMap;

    use crate::runtime::dice::source_service::InstalledCommandClock;
    use crate::runtime::dice::source_service::SourceServiceLimits;
    use crate::runtime::dice::source_service::SourceWorkBudget;
    use crate::runtime::repository_io::RepositoryMaterializer;
    let directory = tempfile::tempdir().unwrap();
    let workspace = NormalizedAbsolutePath::new(directory.path()).unwrap();
    const FD_LIMIT: usize = 512;
    const RETAINED_LIMIT: usize = 512 << 20;
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(RETAINED_LIMIT, FD_LIMIT, (2 << 30) + (768 << 20))
            .unwrap(),
    )
    .unwrap();
    let scope = if checkpoint.is_some() {
        let limits = SourceServiceLimits {
            allow_network: false,
            ..Default::default()
        };
        SourceServiceScope::new_installed_command(
            workspace.clone(),
            limits,
            SourceWorkBudget::from(limits),
            resources.clone(),
            InstalledCommandClock::BootstrapBuild,
        )
    } else {
        let work = Instant::now() + Duration::from_secs(27);
        SourceServiceScope::new_command(
            workspace.clone(),
            work,
            work + Duration::from_secs(3),
            Default::default(),
            resources.clone(),
        )
    }
    .unwrap();
    let baseline = resources.snapshot();
    let materializer = RepositoryMaterializer::new(workspace.clone());
    let token = materializer
        .begin_with_command_scope(Some(scope.clone()))
        .unwrap();
    materializer.preflight_native(token, []).unwrap();
    let limits = RepositoryWorkspaceRetentionLimits::new(128, 16 << 20, ARCHIVE_BYTES).unwrap();
    let lease = materializer
        .begin_general_workspace(token, resources.clone(), limits, &scope)
        .unwrap();
    let spec = Arc::new(RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@//:repo.bzl").unwrap(),
            rule_name: "generic".into(),
        },
        attributes: Arc::new(SmallMap::new()),
    });
    let ticket = |name| {
        let key = RepositoryWorkspaceStableKey::new(
            workspace.clone(),
            crate::runtime::dice::physical_root_owner_for_test(),
            CanonicalRepoName::new(name).unwrap(),
            0,
        )
        .unwrap();
        materializer
            .reserve_workspace(token, Arc::new(key), spec.clone(), &scope)
            .unwrap()
    };
    let seed = ticket("seed_namespace");
    let first = ticket("first_projection");
    let peer = ticket("peer_projection");
    let rejected = ticket("foreign_initial");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let launcher = if checkpoint.is_some() {
        let mut helper = Vec::new();
        File::open(std::env::var_os("SLUG_INSTALLED_BUILD_HELPER").unwrap())
            .unwrap()
            .take((1 << 20) + 1)
            .read_to_end(&mut helper)
            .unwrap();
        assert!((1..=1 << 20).contains(&helper.len()));
        assert_eq!(
            format!("{:x}/{}", sha2::Sha256::digest(&helper), helper.len()),
            std::env::var("SLUG_INSTALLED_BUILD_HELPER_DIGEST").unwrap(),
        );
        RepositoryWorkspaceLauncher::Installed(
            InstalledProcessPlatform::acquire(resources.clone(), &helper).unwrap(),
        )
    } else {
        RepositoryWorkspaceLauncher::TestFixture
    };
    // The installed launcher retains its sealed helper backing while the
    // command remains live. The finalized seed must retire only its own root.
    let launcher_backing = resources.snapshot().backing_bytes;
    let command = RepositoryWorkspaceCommand::new_with_launcher(
        workspace.clone(),
        lease,
        limits,
        resources.clone(),
        scope.clone(),
        launcher,
        None,
        &|| true,
    )
    .unwrap();
    let retirement = command.retirement_observer();
    let command = runtime
        .block_on(command.initialize_claimed_root(
            seed.reservation().clone(),
            seed.claim().clone(),
            resources.clone(),
            scope.clone(),
            &|| true,
        ))
        .unwrap();
    let seed_transcript = command
        .epoch()
        .transcripts()
        .unwrap()
        .iter()
        .find(|transcript| transcript.reservation() == seed.reservation())
        .unwrap();
    let terminal = Arc::new(RepositoryMaterializationRequest {
        id: RepositoryMaterializationRequestId {
            workspace: workspace.clone(),
            canonical_repo: seed.reservation().repository().clone(),
        },
        repo_spec: spec.as_ref().clone(),
        kind: RepositoryMaterializationKind::GeneralWorkspace(seed_transcript.realize(0).unwrap()),
    });
    let (mut command, sealed, view) = runtime
        .block_on(command.finalize_read_view(terminal, &scope, &|| true))
        .unwrap();
    drop((view, sealed));
    for ticket in [&first, &peer, &rejected] {
        command = command
            .reserve_claimed_root(
                ticket.reservation().clone(),
                ticket.claim().clone(),
                &scope,
                &|| true,
            )
            .unwrap();
    }
    assert_eq!(resources.snapshot().backing_bytes, launcher_backing);

    let body = [b'L'; 8192];
    let extra_rows = match checkpoint {
        Some(retained_pressure_test::Checkpoint::Retained) => 32,
        Some(retained_pressure_test::Checkpoint::CompletionScratch { .. }
             | retained_pressure_test::Checkpoint::ProjectedArchive) => 7,
        None => 0,
    };
    let (fixture, fixture_digest) = tiny_archive_rows(&body, extra_rows);
    let rustc = if checkpoint.is_some() {
        None
    } else {
        std::env::var_os("SLUG_PINNED_RUSTC_LAYER").map(std::path::PathBuf::from)
    };
    let (input, digest, prefix, format, entry) =
        archive_fixture(&fixture, fixture_digest, rustc.as_deref());
    let requests = |reservation: &Arc<RepositoryWorkspaceReservation>| {
        archive_request(reservation.clone(), input, digest, prefix, format)
    };
    let sources = || SourceLinkSet::empty(&resources, &scope, &|| true).unwrap();
    let distdirs = ArchiveDistdirPolicy::default();
    let apply = |command: RepositoryWorkspaceCommand,
                 request,
                 pressure: Option<&mut Option<ResourceCredit>>| {
        command.apply_projected_first_archive(
            request,
            sources(),
            &runtime,
            &distdirs,
            &scope,
            &|| true,
            |_| {
                if let Some(pressure) = pressure {
                    // The real overlay helper has reaped and the command's
                    // comparison workspace is armed. Leave the installed
                    // headroom, plus the progress control admitted before
                    // the initial verification quote.
                    const VERIFICATION_ROOM: usize = 9_135;
                    let progress_control =
                        std::mem::size_of::<progress::RepositoryWorkspaceProgress>();
                    let remaining = VERIFICATION_ROOM + progress_control;
                    let used = resources.snapshot().retained_bytes;
                    *pressure = Some(resources.reserve(RETAINED_LIMIT - used - remaining, 0, 0)?);
                    assert_eq!(
                        resources.snapshot().retained_bytes + progress_control,
                        RETAINED_LIMIT - VERIFICATION_ROOM
                    );
                    assert!(VERIFICATION_ROOM < IO_METADATA_SCRATCH);
                }
                Ok(None)
            },
        )
    };
    let phase = scope.snapshot();
    let request = requests(first.reservation());
    if let Some(checkpoint) = checkpoint {
        let (result, samples) =
            retained_pressure_test::run(checkpoint, || apply(command, request.clone(), None));
        let (marker, [used, requested, limit]) = match checkpoint {
            retained_pressure_test::Checkpoint::Retained => {
                let [used, requested, limit] = samples.retained.unwrap();
                assert_eq!(used + requested, limit + 926);
                ("ARCHIVE_SNAPSHOT_RETAINED", [used, requested, limit])
            }
            retained_pressure_test::Checkpoint::CompletionScratch { prior_room } => {
                let [used, requested, limit] = samples.scratch.unwrap();
                assert_eq!(requested, 1_472);
                assert_eq!(limit - used, prior_room + 1_024);
                ("ARCHIVE_COMPLETION_SCRATCH", [used, requested, limit])
            }
            retained_pressure_test::Checkpoint::ProjectedArchive => {
                let [scratch_used, scratch, scratch_limit] = samples.scratch.unwrap();
                assert_eq!((scratch_limit - scratch_used, scratch), (1_837, 1_472));
                let [used, requested, limit] = samples.retained.unwrap();
                assert!(samples.request_retired > 178);
                assert_eq!(limit - used, requested - 178 + samples.request_retired);
                ("ARCHIVE_PROJECTED_REQUEST", [used, requested, limit])
            }
        };
        assert_eq!(limit, RETAINED_LIMIT);
        println!(
            "{marker} input={} used={used} requested={requested} limit={limit} request_retired={}",
            hex::encode(digest),
            samples.request_retired,
        );
        let command = result.unwrap();
        let transcript = command
            .epoch()
            .transcripts()
            .unwrap()
            .iter()
            .find(|item| item.reservation() == first.reservation())
            .unwrap();
        let [record] = transcript.records() else {
            panic!("expected one Archive operation")
        };
        assert_eq!(record.result(), &RepositoryWorkspaceResult::Archive(digest));
        assert_eq!(transcript.current().entries().len(), extra_rows + 2);
        let output = transcript.current().entry("data").unwrap();
        assert!(
            matches!(output.node(), RepositoryWorkspaceNode::File(data) if data.equals_slice(&body))
        );
        assert_eq!(output.mode(), 0o755);
        let after = scope.snapshot();
        assert_eq!(after.source_attempts, phase.source_attempts + 1);
        let size = input.metadata().unwrap().len();
        assert_eq!(after.transferred_bytes - phase.transferred_bytes, size);
        assert!(after.decoded_bytes > phase.decoded_bytes);
        assert_eq!(
            after.written_bytes - phase.written_bytes,
            size + body.len() as u64
        );
        let command = command
            .apply(request, &runtime, &distdirs, &scope, &|| true)
            .unwrap();
        let replay = scope.snapshot();
        assert_eq!(replay.source_attempts, after.source_attempts);
        assert_eq!(replay.decoded_bytes, after.decoded_bytes);
        assert_eq!(replay.written_bytes, after.written_bytes);
        drop(command);
        assert!(retirement.wait_until(Instant::now() + Duration::from_secs(3)));
        drop((seed, first, peer, rejected));
        materializer.discard(token).unwrap();
        drop((retirement, materializer));
        let retired = resources.snapshot();
        assert_eq!(retired.retained_bytes, baseline.retained_bytes);
        assert_eq!(retired.native_fds, baseline.native_fds);
        assert_eq!(retired.backing_bytes, baseline.backing_bytes);
        assert_eq!(scope.first_error(), None);
        return;
    }
    let mut pressure = None;
    // Keep the existing optional large-layer workload at its ordinary budget.
    let command = apply(
        command,
        request.clone(),
        rustc.is_none().then_some(&mut pressure),
    )
    .unwrap();
    assert_eq!(pressure.is_some(), rustc.is_none());
    drop(pressure);
    assert!(!command.root_binding_needed(first.reservation()).unwrap());
    assert!(command.root_binding_needed(peer.reservation()).unwrap());

    let first_counters = scope.snapshot();
    let command = command
        .apply(request, &runtime, &distdirs, &scope, &|| true)
        .unwrap();
    let replay_counters = scope.snapshot();
    assert_eq!(first_counters.source_attempts, phase.source_attempts + 1);
    assert_eq!(
        replay_counters.source_attempts,
        first_counters.source_attempts
    );
    assert_eq!(replay_counters.decoded_bytes, first_counters.decoded_bytes);
    assert_eq!(replay_counters.written_bytes, first_counters.written_bytes);
    let command = apply(command, requests(peer.reservation()), None).unwrap();
    let peer_counters = scope.snapshot();
    assert_eq!(
        peer_counters.source_attempts,
        first_counters.source_attempts + 1
    );
    assert_eq!(
        peer_counters.transferred_bytes - first_counters.transferred_bytes,
        input.metadata().unwrap().len()
    );
    assert_eq!(peer_counters.decoded_bytes, first_counters.decoded_bytes);
    assert_eq!(peer_counters.written_bytes, first_counters.written_bytes);

    let entry = entry.to_str().unwrap();
    let record = |command: &RepositoryWorkspaceCommand,
                  reservation: &Arc<RepositoryWorkspaceReservation>,
                  count| {
        let transcript = command
            .epoch()
            .transcripts()
            .unwrap()
            .iter()
            .find(|item| item.reservation() == reservation)
            .unwrap();
        assert_eq!(transcript.records().len(), count);
        assert_eq!(
            transcript.records()[0].result(),
            &RepositoryWorkspaceResult::Archive(digest)
        );
        let entry = transcript.current().entry(entry).unwrap();
        assert_eq!(entry.mode(), 0o755);
        let RepositoryWorkspaceNode::File(data) = entry.node() else {
            panic!("missing file")
        };
        let mut check = Vec::new();
        data.try_for_each_chunk(&mut |chunk| {
            check.extend_from_slice(chunk);
            Ok::<(), ()>(())
        })
        .unwrap();
        if rustc.is_some() {
            assert!(check.starts_with(b"\x7fELF"));
        } else {
            assert_eq!(check, body);
        }
    };
    record(&command, first.reservation(), 1);
    record(&command, peer.reservation(), 1);
    let mut bodies = command
        .epoch()
        .transcripts()
        .unwrap()
        .iter()
        .filter(|transcript| {
            [first.reservation(), peer.reservation()].contains(&transcript.reservation())
        })
        .map(|transcript| {
            let RepositoryWorkspaceNode::File(body) =
                transcript.current().entry(entry).unwrap().node()
            else {
                panic!("missing file")
            };
            body
        });
    let first_body = bodies.next().unwrap();
    assert!(first_body.ptr_eq(bodies.next().unwrap()));
    assert!(bodies.next().is_none());
    let projected_debit = resources.snapshot().backing_bytes;
    let exists = command
        .request(
            peer.reservation(),
            RepositoryWorkspaceOperation::Exists(entry.into()),
            &scope,
            &|| true,
        )
        .unwrap();
    let command = command
        .apply(exists, &runtime, &distdirs, &scope, &|| true)
        .unwrap();
    assert_eq!(resources.snapshot().backing_bytes, projected_debit);
    let write = command
        .request(
            first.reservation(),
            RepositoryWorkspaceOperation::File {
                path: entry.into(),
                body: RepositoryWorkspaceBody::from_arc(Arc::from(&b"private"[..])),
                mode: 0o640,
            },
            &scope,
            &|| true,
        )
        .unwrap();
    let untouched_raw_bytes: u64 = write
        .predecessor()
        .entries()
        .iter()
        .filter_map(|row| match row.node() {
            RepositoryWorkspaceNode::File(body)
                if row.path() != entry && body.raw_arc().is_some() =>
            {
                Some(body.len() as u64)
            }
            _ => None,
        })
        .sum();
    let command = {
        let comparisons = crate::runtime::repository_workspace_comparison_work_for_test::begin();
        let command = command
            .apply(write, &runtime, &distdirs, &scope, &|| true)
            .unwrap();
        assert_eq!(comparisons.snapshot().comparison_bytes, untouched_raw_bytes);
        command
    };
    assert_eq!(resources.snapshot().backing_bytes, projected_debit);
    let mut command = command;
    for (path, len, debit) in [
        ("upper-page-fill", PROJECTED_ARCHIVE_UPPER_QUOTA.0 - 4096, 0),
        (
            "upper-page-growth",
            1,
            FrozenArchiveQuota::ONE_MIB.bytes() - PROJECTED_ARCHIVE_UPPER_QUOTA.0,
        ),
    ] {
        let write = command
            .request(
                first.reservation(),
                RepositoryWorkspaceOperation::File {
                    path: path.into(),
                    body: RepositoryWorkspaceBody::from_arc(vec![0xb6; len as usize].into()),
                    mode: 0o644,
                },
                &scope,
                &|| true,
            )
            .unwrap();
        command = command
            .apply(write, &runtime, &distdirs, &scope, &|| true)
            .unwrap();
        assert_eq!(resources.snapshot().backing_bytes, projected_debit + debit);
    }
    let transcript = command
        .epoch()
        .transcripts()
        .unwrap()
        .iter()
        .find(|item| item.reservation() == first.reservation())
        .unwrap();
    assert_eq!(transcript.records().len(), 4);
    assert_eq!(transcript.current().entry(entry).unwrap().mode(), 0o640);
    record(&command, peer.reservation(), 2);
    let terminal = Arc::new(RepositoryMaterializationRequest {
        id: RepositoryMaterializationRequestId {
            workspace: first.reservation().workspace().clone(),
            canonical_repo: first.reservation().repository().clone(),
        },
        repo_spec: spec.as_ref().clone(),
        kind: RepositoryMaterializationKind::GeneralWorkspace(transcript.realize(4).unwrap()),
    });
    if rustc.is_none() {
        use slug_bzlmod_v2::RepositoryWorkspaceTranscript;

        let shared = [first.reservation(), peer.reservation()]
            .into_iter()
            .map(|reservation| {
                let row = command
                    .epoch()
                    .transcripts()
                    .unwrap()
                    .iter()
                    .find(|row| Arc::ptr_eq(row.reservation(), reservation))
                    .unwrap();
                row.retention().metadata_bytes()
                    - std::mem::size_of::<RepositoryWorkspaceTranscript>()
            })
            .sum();
        command.check_archive_epoch_pressure_for_test(RETAINED_LIMIT, shared);
    }
    let before_seal = command.epoch_debit_for_test();
    let first_history = command
        .epoch()
        .transcripts()
        .unwrap()
        .iter()
        .find(|row| Arc::ptr_eq(row.reservation(), first.reservation()))
        .unwrap()
        .retention()
        .metadata_bytes()
        - std::mem::size_of::<slug_bzlmod_v2::RepositoryWorkspaceTranscript>();
    let (command, sealed, view) = runtime
        .block_on(command.finalize_read_view(terminal.clone(), &scope, &|| true))
        .unwrap();
    assert_eq!(command.epoch_debit_for_test() + first_history, before_seal);
    assert_eq!(sealed.request().as_ref(), terminal.as_ref());
    assert_eq!(sealed.root().reservation(), first.reservation());
    assert_eq!(
        sealed.root().frozen_archive_quota(),
        Some(FrozenArchiveQuota::ONE_MIB)
    );
    use slug_workspace_v2::FileContentDigest;
    use slug_workspace_v2::ImageChargedPath;
    use slug_workspace_v2::ImageDescriptorBudget;
    use slug_workspace_v2::ImageObservationData;
    use slug_workspace_v2::ImageObservationOperation;
    use slug_workspace_v2::ImageObservationRequest;
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationResult;
    use slug_workspace_v2::PathOperationResult;

    let root = sealed.root();
    assert_ne!(root.file_identity().mount, root.identity.mount);
    assert!(same_backing(root.file_identity(), root.identity));
    assert_eq!(root.file_identity(), view.attachment_identity());
    assert_eq!(
        mount_identity(
            root.read_view().unwrap().file(),
            MountRootKind::ArchiveOverlay
        )
        .unwrap(),
        root.file_identity()
    );
    let before_image = resources.snapshot().native_fds;
    let image = root.image_source(&scope, &|| true).unwrap();
    let idle_image = resources.snapshot().native_fds;
    assert_eq!(idle_image, before_image + 1);
    let budget = ImageDescriptorBudget::new(1 << 20);
    let digest_demand = |relative: &Path, max_bytes| {
        let anchor = root.anchor();
        PathObservationDemand::input_image(
            anchor.namespace(),
            ImageChargedPath::pin_existing(
                NormalizedAbsolutePath::new(anchor.root().as_path().join(relative)).unwrap(),
                &budget,
            )
            .unwrap(),
            ImageObservationRequest::new(
                ImageChargedPath::pin_existing(anchor.root().clone(), &budget).unwrap(),
                ImageObservationOperation::BoundedDigest { max_bytes },
            ),
        )
        .unwrap()
    };
    let observe_digest = |relative, max_bytes| {
        let demand = digest_demand(relative, max_bytes);
        let work = crate::runtime::repository_root_io::read_work_for_test::begin();
        let PathObservationResult::InputImage(result) =
            image.observe(&demand, &budget, &|| true).unwrap()
        else {
            panic!("expected scoped image observation");
        };
        (result, work.image_digest_sha())
    };
    let blocker = resources.reserve(0, FD_LIMIT - idle_image - 6, 0).unwrap();
    assert!(matches!(
        image.observe(&digest_demand(Path::new(entry), 7), &budget, &|| true),
        Err(crate::runtime::input_image::InputImageCaptureError::LimitExceeded)
    ));
    assert_eq!(resources.snapshot().native_fds, FD_LIMIT - 6);
    drop(blocker);
    let blocker = resources.reserve(0, FD_LIMIT - idle_image - 7, 0).unwrap();
    let (raw, hashed) = observe_digest(Path::new(entry), 7);
    assert_eq!(resources.snapshot().native_fds, FD_LIMIT - 7);
    assert_eq!(resources.snapshot().peak_native_fds, FD_LIMIT);
    drop(blocker);
    assert_eq!(hashed, 7);
    let raw_expected = FileContentDigest::new(sha2::Sha256::digest(b"private").into(), 7).unwrap();
    assert_eq!(
        raw.data(),
        &ImageObservationData::Digest(PathOperationResult::Present(raw_expected)),
    );
    if rustc.is_some() {
        let (index, member, body) = root
            .state()
            .entries()
            .iter()
            .enumerate()
            .find_map(|(index, member)| match member.node() {
                slug_bzlmod_v2::RepositoryWorkspaceNode::File(body)
                    if body.raw_arc().is_none()
                        && (64 * 1024..=8 * 1024 * 1024).contains(&body.len()) =>
                {
                    Some((index, Path::new(member.path()), body))
                }
                _ => None,
            })
            .expect("pinned archive has a packed member");
        // The first image lookup uses the seal frame before a normal FileDigest
        // observation has had a chance to earn a receipt.
        assert!(root.archive_digest_receipt(index).is_none());
        let mut sha = sha2::Sha256::new();
        body.for_each_chunk(&mut |chunk| sha.update(chunk));
        let bytes = body.len() as u64;
        let expected = FileContentDigest::new(sha.finalize().into(), bytes).unwrap();
        for _ in 0..2 {
            let (result, hashed) = observe_digest(member, bytes);
            assert_eq!(hashed, 0);
            assert_eq!(
                result.data(),
                &ImageObservationData::Digest(PathOperationResult::Present(expected)),
            );
        }
        let (result, hashed) = observe_digest(member, bytes - 1);
        assert_eq!(hashed, 0);
        assert_eq!(result.data(), &ImageObservationData::LimitExceeded);

        use crate::runtime::input_image::AuthorizedObservedInputImage;
        use crate::runtime::input_image::WorkspaceImageResources;
        use crate::runtime::input_image::capture_prepared_input_file;
        use crate::runtime::input_image::observe_certificate_from;
        use crate::runtime::input_image::prepare_input_image_stage;
        let image_resources = WorkspaceImageResources::new(budget.clone(), bytes);
        let stage = prepare_input_image_stage(&image_resources).unwrap();
        let source = root.image_source(&scope, &|| true).unwrap();
        let certificate = runtime.block_on(observe_certificate_from(
            &source,
            member,
            &image_resources,
            slug_workspace_v2::InputImagePolicy::plain(),
            true,
        ));
        let work = crate::runtime::repository_root_io::read_work_for_test::begin();
        let copied = capture_prepared_input_file(
            AuthorizedObservedInputImage::new(source, certificate),
            &image_resources,
            &|| true,
            stage,
        )
        .unwrap();
        assert_eq!(work.image_copy_sha(), 0);
        assert_eq!(work.image_digest_sha(), 0);
        let path = copied.test_path();
        use std::os::unix::fs::PermissionsExt;
        let metadata = std::fs::metadata(&path).unwrap();
        assert_eq!(metadata.len(), bytes);
        assert_eq!(
            metadata.permissions().mode() & 0o7777,
            u32::from(root.state().entries()[index].mode())
        );
        assert_eq!(
            sha2::Sha256::digest(std::fs::read(path).unwrap()).as_slice(),
            expected.sha256()
        );
    }
    drop(image);
    assert_eq!(resources.snapshot().native_fds, before_image);
    let foreign_directory = File::open(directory.path()).unwrap();
    assert!(matches!(
        sealed
            .root()
            .validate_image_directory(&foreign_directory, &scope, &|| true),
        Err(crate::runtime::input_image::InputImageCaptureError::StaleSource)
    ));
    let mut reader = sealed.root().open_member(entry, &scope, &|| true).unwrap();
    let history = Arc::downgrade(sealed.history_credit());
    let history_owners = history.strong_count();
    let before_install = command.epoch_debit_for_test();
    let mut command = command
        .install_process_view(&sealed, view, &scope, &|| true)
        .unwrap();
    assert_eq!(command.epoch_debit_for_test(), before_install);
    assert_eq!(history.strong_count(), history_owners);
    materializer
        .adopt_workspace(
            token,
            &first,
            RepositoryMaterializationGeneration(1),
            sealed,
            &scope,
            None,
        )
        .unwrap();
    assert!(
        materializer
            .selected_epoch(token, std::slice::from_ref(&terminal))
            .is_ok()
    );
    drop(terminal);

    if rustc.is_none() {
        let epoch_debits = |command: &RepositoryWorkspaceCommand| {
            let nominal = command
                .epoch()
                .body_covered_storage_partition()
                .unwrap()
                .owned_bytes();
            (nominal, command.epoch_debit_for_test())
        };
        let installed = epoch_debits(&command);
        let after_seal = ticket("after_seal");
        command = command
            .reserve_claimed_root(
                after_seal.reservation().clone(),
                after_seal.claim().clone(),
                &scope,
                &|| true,
            )
            .unwrap();
        let reserved = epoch_debits(&command);
        assert_eq!(reserved.0 - installed.0, reserved.1 - installed.1);
        let exists = command
            .request(
                peer.reservation(),
                RepositoryWorkspaceOperation::Exists(entry.into()),
                &scope,
                &|| true,
            )
            .unwrap();
        command = command
            .apply(exists, &runtime, &distdirs, &scope, &|| true)
            .unwrap();
        let published = epoch_debits(&command);
        assert_eq!(published.0 - reserved.0, published.1 - reserved.1);
        record(&command, peer.reservation(), 3);
        assert_eq!(history.strong_count(), 2);
    }

    let before_refusal = scope.snapshot();
    let foreign = RepositoryWorkspaceTranscript::new(rejected.reservation().clone(), 0o700)
        .unwrap()
        .request(requests(rejected.reservation()).operation().clone())
        .unwrap();
    assert!(matches!(
        apply(command, foreign, None),
        Err(PhysicalRootError::Reservation)
    ));
    assert_eq!(
        scope.snapshot().source_attempts,
        before_refusal.source_attempts
    );
    assert!(retirement.wait_until(scope.cleanup_deadline()));
    assert_eq!(history.strong_count(), 1);
    drop((seed, first, peer, rejected));
    materializer.discard(token).unwrap();
    assert_eq!(history.strong_count(), 0);
    drop(history);
    drop((retirement, materializer));
    let lower_debit = if rustc.is_some() {
        512 << 20
    } else {
        FrozenArchiveQuota::MINIMUM.bytes()
    };
    let upper_debit = FrozenArchiveQuota::ONE_MIB.bytes();
    assert_eq!(
        resources.snapshot().backing_bytes,
        lower_debit + upper_debit
    );
    assert_eq!(resources.snapshot().native_fds, baseline.native_fds + 2);
    let mut content = Vec::new();
    reader.read_to_end(&mut content).unwrap();
    assert_eq!(content, b"private");
    drop(reader);
    let after = resources.snapshot();
    assert_eq!(after.backing_bytes, baseline.backing_bytes);
    assert_eq!(after.native_fds, baseline.native_fds);
    assert_eq!(after.retained_bytes, baseline.retained_bytes);
    println!(
        "ARCHIVE_COMMAND peer_decoded=0 peer_writes=0 adopted_reader=private lower_debit={lower_debit} upper_debit={upper_debit}"
    );
}

#[test]
#[ignore = "requires the installed helper and unprivileged overlayfs"]
fn installed_archive_overlay_partitions_process_quota_on_same_view() {
    let reservation = reservation(Path::new("/__slug_repositories__/archive_process"), 51);
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(512 << 20, 512, 8 << 30).unwrap(),
    )
    .unwrap();
    let work = Instant::now() + Duration::from_secs(27);
    let scope = SourceServiceScope::new_command(
        reservation.workspace().clone(),
        work,
        work + Duration::from_secs(2),
        Default::default(),
        resources.clone(),
    )
    .unwrap();
    let command = RepositoryWorkspaceCommand::new(
        reservation.workspace().clone(),
        reservation.lease(),
        reservation.limits(),
        resources.clone(),
        scope.clone(),
        &|| true,
    )
    .unwrap();
    let baseline = resources.snapshot();
    let retirement = command.retirement_observer();
    let launcher = command.launcher();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let bootstrap = launch::BootstrapLaunch::new(
        reservation.clone(),
        resources.clone(),
        scope.clone(),
        &|| true,
    )
    .unwrap();
    let (seed, initial) = runtime
        .block_on(process_owner::run(
            bootstrap,
            launcher.platform().unwrap(),
            &|| true,
        ))
        .unwrap();
    let domain = NativeMountDomain::from_initial(&seed, &initial, &scope, &|| true).unwrap();
    drop((seed, initial));
    let (tiny, tiny_digest) = tiny_archive(b"layered process");
    let rustc = std::env::var_os("SLUG_PINNED_RUSTC_LAYER").map(std::path::PathBuf::from);
    let (input, digest, prefix, format, _) = archive_fixture(&tiny, tiny_digest, rustc.as_deref());
    let request = archive_request(reservation.clone(), input, digest, prefix, format);
    let (lower, pair) = SealedArchiveLower::initialize(
        &request,
        &domain,
        &scope,
        &resources,
        retirement.clone(),
        launcher,
        &runtime,
        &ArchiveDistdirPolicy::default(),
        &|| true,
    )
    .unwrap();
    let aliases = resources.reserve(0, 2, 0).unwrap();
    let view = pair.view.file.try_clone().unwrap();
    let upper = pair.upper.file.try_clone().unwrap();
    let original = pair.view.mount.attached;
    let lower_usage = pair.lower_usage;
    let backing = pair.backing.clone();
    let result = runtime.block_on(pair.prepare_process(launcher, &|| true));
    if rustc.is_some() {
        assert!(lower_usage.allocated > PROCESS_BYTES);
        assert!(matches!(result, Err(PhysicalRootError::Backing)));
        assert_eq!(
            check_archive_overlay_quota(&view, &upper, PROJECTED_ARCHIVE_UPPER_QUOTA, false)
                .unwrap()
                .0,
            original
        );
        println!("ARCHIVE_PROCESS oversized_lower_refused=1");
    } else {
        let prepared = result.unwrap();
        let quota = prepared.quota;
        let target = (quota.after.bytes, quota.after.inodes);
        assert_eq!(
            (
                target.0 + lower_usage.allocated,
                target.1 + lower_usage.used_inodes
            ),
            super::super::quota(RepositoryWorkspaceMode::Process)
        );
        assert_eq!(
            check_archive_overlay_quota(&view, &upper, target, false)
                .unwrap()
                .0,
            original
        );
        assert!(same_backing(prepared.overlay.view.mount.attached, original));
        // The installed namespace has reaped. Only its successor keeps the
        // mount. Verify on the original alias that the kernel enforces the
        // exact remaining upper capacity, including the work filesystem.
        let io = RootIo::new(
            &view,
            io_limits(RepositoryWorkspaceMode::Process, &reservation),
        )
        .unwrap();
        let file = io
            .open_write_regular(Path::new("capacity"), WriteMode::CreateNew)
            .unwrap();
        let available = (target.0 - quota.after.allocated) as libc::off_t;
        assert!(available > 0);
        assert_eq!(
            unsafe { libc::posix_fallocate(file.as_raw_fd(), 0, available) },
            0
        );
        assert_eq!(
            unsafe { libc::posix_fallocate(file.as_raw_fd(), available, 4096) },
            libc::ENOSPC
        );
        drop(file);
        assert_eq!(
            quota::facts_for_quota(&upper, target).unwrap().allocated,
            target.0
        );
        let mut bytes = Vec::new();
        io.open_read_regular(Path::new("data"))
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"layered process");
        assert_eq!(
            resources.snapshot().backing_bytes,
            lower_usage.bytes + target.0
        );
        println!("ARCHIVE_PROCESS same_root=1 bytes_exact=1 extra_page=ENOSPC");
    }
    drop((view, upper, aliases, backing, lower, domain));
    let _drained = runtime
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(2), retirement.close_process_jobs()).await
        })
        .unwrap()
        .unwrap();
    let after = resources.snapshot();
    assert_eq!(after.backing_bytes, baseline.backing_bytes);
    assert_eq!(after.native_fds, baseline.native_fds);
    assert_eq!(after.retained_bytes, baseline.retained_bytes);
}
