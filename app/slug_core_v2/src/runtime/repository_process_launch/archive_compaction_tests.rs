//! Real, consuming General Archive finalization. No Process result or semantic
//! state is fabricated to obtain the smaller physical read-only quota.
use std::os::fd::AsRawFd;
use std::os::fd::BorrowedFd;
use std::os::fd::FromRawFd;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use sha2::Digest;

use super::*;
use crate::runtime::repository_physical_root::RepositoryWorkspaceRetirementObserver;
use crate::runtime::repository_physical_root::mount_lease::readonly_quota::FrozenArchiveQuota;

const MIN_ARCHIVE_BYTES: u64 = FrozenArchiveQuota::MINIMUM.bytes();

#[path = "archive_envelope_tests.rs"]
mod envelope;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Facts {
    bytes: u64,
    inodes: u64,
    allocated: u64,
    used_inodes: u64,
}
fn facts(fd: i32) -> Facts {
    let mut value = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    assert_eq!(unsafe { libc::fstatvfs(fd, value.as_mut_ptr()) }, 0);
    let value = unsafe { value.assume_init() };
    assert_eq!((value.f_bsize, value.f_frsize), (4096, 4096));
    assert!(value.f_bfree <= value.f_blocks && value.f_ffree <= value.f_files);
    Facts {
        bytes: value.f_blocks as u64 * 4096,
        inodes: value.f_files as u64,
        allocated: (value.f_blocks - value.f_bfree) as u64 * 4096,
        used_inodes: (value.f_files - value.f_ffree) as u64,
    }
}

fn open_archive_writer(fd: i32) -> io::Result<File> {
    let writer = unsafe {
        libc::openat(
            fd,
            c"data".as_ptr(),
            libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if writer < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(writer) })
}
fn initialized(
    id: u64,
) -> (
    tempfile::TempDir,
    Arc<RepositoryWorkspaceReservation>,
    Arc<RepositoryRootResources>,
    usize,
    Arc<SourceServiceScope>,
    tokio::runtime::Runtime,
    RepositoryWorkspaceCommand,
    i32,
    RootIdentity,
) {
    let temporary = tempfile::tempdir().unwrap();
    let selected = reservation(
        &Path::new(wire::RESERVED_PREFIX).join(temporary.path().file_name().unwrap()),
        id,
    );
    let bank = bank();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope(&selected);
    let runtime = runtime();
    let (command, fd, identity) = launch_archive(&selected, &bank, &scope, &runtime);
    (
        temporary, selected, bank, baseline, scope, runtime, command, fd, identity,
    )
}

fn launch_archive(
    selected: &Arc<RepositoryWorkspaceReservation>,
    bank: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    runtime: &tokio::runtime::Runtime,
) -> (RepositoryWorkspaceCommand, i32, RootIdentity) {
    let (builder, seed) = bootstrap_archive(selected, bank, scope, runtime);
    let fd = builder.file.as_raw_fd();
    let identity = builder.identity;
    let command = RepositoryWorkspaceCommand::new(
        selected.workspace().clone(),
        selected.lease(),
        selected.limits(),
        bank.clone(),
        scope.clone(),
        &|| true,
    )
    .unwrap()
    .reserve_root(builder, seed, scope, &|| true)
    .unwrap();
    (command, fd, identity)
}

fn bootstrap_archive(
    selected: &Arc<RepositoryWorkspaceReservation>,
    bank: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    runtime: &tokio::runtime::Runtime,
) -> (RepositoryPhysicalRootBuilder, InitialRepositoryMount) {
    let launch =
        BootstrapLaunch::new(selected.clone(), bank.clone(), scope.clone(), &|| true).unwrap();
    runtime
        .block_on(process_owner::run(launch, platform(), &|| true))
        .unwrap()
}
fn apply(
    command: RepositoryWorkspaceCommand,
    selected: &RepositoryWorkspaceReservation,
    operation: RepositoryWorkspaceOperation,
    runtime: &tokio::runtime::Runtime,
    scope: &Arc<SourceServiceScope>,
) -> RepositoryWorkspaceCommand {
    let request = command
        .request(selected, operation, scope, &|| true)
        .unwrap();
    command
        .apply(
            request,
            runtime,
            &crate::runtime::ArchiveDistdirPolicy::default(),
            scope,
            &|| true,
        )
        .unwrap()
}
struct CheckedFinalize {
    inner: FinalizeLaunch,
    original_fd: i32,
    before: Facts,
    verified: Arc<AtomicBool>,
    refuse_after_successor: bool,
    successor_headroom: Option<usize>,
    descriptors_before_reap: usize,
}
impl ProcessLaunch for CheckedFinalize {
    type Output = <FinalizeLaunch as ProcessLaunch>::Output;
    fn mode(&self) -> RunMode {
        self.inner.mode()
    }
    fn workspace(&self) -> &NormalizedAbsolutePath {
        self.inner.workspace()
    }
    fn display_root(&self) -> &NormalizedAbsolutePath {
        self.inner.display_root()
    }
    fn request(&self) -> Option<&RepositoryWorkspaceRequest> {
        self.inner.request()
    }
    fn covered_request_owner(&self) -> Option<Arc<CoveredWorkspaceRequest>> {
        self.inner.covered_request_owner()
    }
    fn root_identity(&self) -> Option<RootIdentity> {
        self.inner.root_identity()
    }
    fn scope(&self) -> &Arc<SourceServiceScope> {
        self.inner.scope()
    }
    fn resources(&self) -> &Arc<RepositoryRootResources> {
        self.inner.resources()
    }
    fn retirement_observer(&self) -> Option<RepositoryWorkspaceRetirementObserver> {
        self.inner.retirement_observer()
    }
    fn bind_attempt(&mut self, nonce: &[u8; 16]) -> Result<(), PhysicalRootError> {
        self.inner.bind_attempt(nonce)
    }
    fn namespace(&self) -> Result<Option<BorrowedFd<'_>>, PhysicalRootError> {
        self.inner.namespace()
    }
    fn transfer(
        &mut self,
        socket: BorrowedFd<'_>,
        nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        self.inner.transfer(socket, nonce)
    }
    fn verify_successor(
        &mut self,
        attached: File,
        token: File,
        userns: File,
        words: [u64; 8],
        quota: Option<[u64; 8]>,
    ) -> Result<(), PhysicalRootError> {
        let pressure = self
            .successor_headroom
            .map(|available| {
                let resources = self.resources();
                let budget = resources.retained_descriptor_budget();
                resources.reserve(budget.limit_bytes() - budget.used_bytes() - available, 0, 0)
            })
            .transpose()?;
        self.inner
            .verify_successor(attached, token, userns, words, quota)?;
        drop(pressure);
        // The helper has remounted, but it is blocked before ACK and has not
        // reaped. Physical observation alone MUST NOT refund the old debit.
        assert_eq!(
            self.resources().snapshot().backing_bytes,
            ARCHIVE_BYTES + self.mode().temporary_backing()
        );
        let after = facts(self.original_fd);
        assert_eq!((after.bytes, after.inodes), (MIN_ARCHIVE_BYTES, 8192));
        assert_eq!(
            (after.allocated, after.used_inodes),
            (self.before.allocated, self.before.used_inodes)
        );
        self.descriptors_before_reap = self.resources().snapshot().native_fds;
        self.verified.store(true, Ordering::Release);
        if self.refuse_after_successor {
            return Err(PhysicalRootError::Inactive);
        }
        Ok(())
    }
    fn finish_reaped(
        self,
        capture: ReapedCapture,
        active: &dyn Fn() -> bool,
    ) -> Result<Self::Output, PhysicalRootError> {
        let usage = self.resources().snapshot();
        assert!(
            usage.native_fds + process_owner::control_descriptors_for_test()
                <= self.descriptors_before_reap,
            "runner descriptor credits must return before same-root verification"
        );
        assert_eq!(
            usage.backing_bytes,
            ARCHIVE_BYTES + self.mode().temporary_backing()
        );
        self.inner.finish_reaped(capture, active)
    }
}

#[test]
#[ignore = "actual compiled CLI General Archive RO same-backing contraction and preACK debit proof"]
fn native_small_archive_finalization_contracts_same_original_root_only_after_reap() {
    let (_temporary, selected, bank, baseline, scope, runtime, command, fd, identity) =
        initialized(2401);
    let command = apply(
        command,
        &selected,
        RepositoryWorkspaceOperation::File {
            path: "data".into(),
            body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(
                &b"small archive"[..],
            )),
            mode: 0o644,
        },
        &runtime,
        &scope,
    );
    let before = facts(fd);
    assert_eq!((before.bytes, before.inodes), (ARCHIVE_BYTES, 262144));
    let request = final_request(&command, &selected);
    let control = bank.reserve(4096, 0, 0).unwrap();
    {
        let _writer_credit = bank.reserve(0, 1, 0).unwrap();
        // The ordinary parent caller can write through this original mount
        // before finalization, while the helper will remount a distinct alias.
        drop(open_archive_writer(fd).unwrap());
    }
    let verified = Arc::new(AtomicBool::new(false));
    let admission = command
        .admit_view_finalization_for_test(request, &scope, &|| true)
        .unwrap();
    let checked = CheckedFinalize {
        inner: FinalizeLaunch::new(admission, &|| true).unwrap(),
        original_fd: fd,
        before,
        verified: verified.clone(),
        refuse_after_successor: false,
        // Pre-successor headroom at most the retained Aquery backing allowance.
        successor_headroom: Some(91_837),
        descriptors_before_reap: 0,
    };
    let (command, sealed, view) = runtime
        .block_on(process_owner::run(checked, platform(), &|| true))
        .unwrap();
    assert!(verified.load(Ordering::Acquire));
    assert_eq!(sealed.root().read_view().unwrap().file().as_raw_fd(), fd);
    assert_eq!(sealed.root().identity, identity);
    {
        let _writer_credit = bank.reserve(0, 1, 0).unwrap();
        assert_eq!(
            open_archive_writer(fd).unwrap_err().raw_os_error(),
            Some(libc::EROFS)
        );
    }
    assert_eq!(
        sealed.root().frozen_archive_quota(),
        Some(FrozenArchiveQuota::MINIMUM)
    );
    assert_eq!(
        sealed.root().state().mode(),
        RepositoryWorkspaceMode::Archive
    );
    let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(realization) =
        &sealed.request().kind
    else {
        unreachable!()
    };
    assert_eq!(realization.transcript().records().len(), 1);
    assert!(matches!(
        realization.transcript().records()[0].request().operation(),
        RepositoryWorkspaceOperation::File { .. }
    ));
    assert_eq!(bank.snapshot().backing_bytes, MIN_ARCHIVE_BYTES);
    let image = sealed.root().image_source(&scope, &|| true).unwrap();
    drop(image);
    let mut reader = sealed.root().open_member("data", &scope, &|| true).unwrap();
    drop(command);
    drop(view);
    drop(sealed);
    assert_eq!(bank.snapshot().backing_bytes, MIN_ARCHIVE_BYTES);
    assert_eq!(
        bank.snapshot().native_fds,
        2,
        "only original data root and reader remain"
    );
    let mut body = Vec::new();
    reader.read_to_end(&mut body).unwrap();
    assert_eq!(body, b"small archive");
    drop(reader);
    drop(verified);
    drop(control);
    release(&bank, baseline);
}

#[test]
#[ignore = "actual compiled CLI Archive freeze refuses an outstanding original-mount writer"]
fn native_archive_global_freeze_refuses_a_live_original_writer() {
    let (_temporary, selected, bank, baseline, scope, runtime, command, fd, _) = initialized(2405);
    let command = apply(
        command,
        &selected,
        RepositoryWorkspaceOperation::File {
            path: "data".into(),
            body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(&b"active"[..])),
            mode: 0o644,
        },
        &runtime,
        &scope,
    );
    let request = final_request(&command, &selected);
    let admission = command
        .admit_view_finalization_for_test(request, &scope, &|| true)
        .unwrap();
    let backing = admission.builder().backing.clone();
    let writer_credit = bank.reserve(0, 1, 0).unwrap();
    let writer = open_archive_writer(fd).unwrap();
    let launch = FinalizeLaunch::new(admission, &|| true).unwrap();
    let retirement = launch.retirement_observer().unwrap();
    let result = runtime.block_on(process_owner::run(launch, platform(), &|| true));
    assert!(matches!(
        result,
        Err(PhysicalRootError::Io(error))
            if error.to_string() == format!("repository helper stage 6 errno {}", libc::EBUSY)
    ));
    assert!(retirement.wait_until(Instant::now() + Duration::from_secs(1)));
    assert_eq!(bank.snapshot().backing_bytes, ARCHIVE_BYTES);
    drop(writer);
    drop(writer_credit);
    drop(backing);
    drop(retirement);
    release(&bank, baseline);
}

#[test]
#[ignore = "actual compiled CLI compact Archive RO child read/execute/EROFS and last-reader lifetime"]
fn native_compact_archive_view_is_readonly_and_data_outlives_all_controllers() {
    let Fixture {
        probe,
        sealed,
        bank,
        baseline,
        scope,
        runtime,
        ..
    } = fixture(false);
    assert_eq!(
        sealed.root().frozen_archive_quota(),
        Some(FrozenArchiveQuota::MINIMUM)
    );
    assert_eq!(
        sealed.root().state().mode(),
        RepositoryWorkspaceMode::Archive
    );
    let observed = runtime
        .block_on(process_owner::run(probe, platform(), &|| true))
        .unwrap();
    assert_eq!(observed.capture.return_code(), 0);
    assert_eq!(observed.capture.stdout(), b"alpha|tool|x");
    assert!(observed.capture.stderr().is_empty());
    let mut reader = sealed.root().open_member("data", &scope, &|| true).unwrap();
    drop(observed);
    drop(sealed);
    assert_eq!(bank.snapshot().backing_bytes, MIN_ARCHIVE_BYTES);
    assert_eq!(
        bank.snapshot().native_fds,
        2,
        "only original data root and reader remain"
    );
    let mut body = Vec::new();
    reader.read_to_end(&mut body).unwrap();
    assert_eq!(body, b"alpha");
    drop(reader);
    release(&bank, baseline);
}

#[test]
#[ignore = "actual compiled CLI compact empty Archive preserves deleted65MiB non-Process history"]
fn native_archive_compaction_does_not_promote_deleted_large_history_to_process() {
    let (_temporary, selected, bank, baseline, scope, runtime, command, fd, identity) =
        initialized(2402);
    let producer = bank.reserve(2 * 65 * 1024 * 1024 + 4096, 0, 0).unwrap();
    let command = apply(
        command,
        &selected,
        RepositoryWorkspaceOperation::File {
            path: "large".into(),
            body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(vec![
                0x5a;
                65 * 1024
                    * 1024
            ])),
            mode: 0o644,
        },
        &runtime,
        &scope,
    );
    drop(producer);
    let command = apply(
        command,
        &selected,
        RepositoryWorkspaceOperation::Delete("large".into()),
        &runtime,
        &scope,
    );
    let before = facts(fd);
    assert!(before.allocated <= MIN_ARCHIVE_BYTES && before.used_inodes <= 8192);
    let request = final_request(&command, &selected);
    let (command, sealed, view) = runtime
        .block_on(command.finalize_read_view(request, &scope, &|| true))
        .unwrap();
    assert_eq!(sealed.root().read_view().unwrap().file().as_raw_fd(), fd);
    assert_eq!(sealed.root().identity, identity);
    assert_eq!(
        sealed.root().frozen_archive_quota(),
        Some(FrozenArchiveQuota::MINIMUM)
    );
    assert_eq!(
        sealed.root().state().mode(),
        RepositoryWorkspaceMode::Archive
    );
    let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(realization) =
        &sealed.request().kind
    else {
        unreachable!()
    };
    let transcript = realization.transcript();
    assert_eq!(transcript.records().len(), 2);
    assert_eq!(transcript.retention().body_bytes(), 65 * 1024 * 1024);
    assert!(transcript.records().iter().all(|record| !matches!(
        record.request().operation(),
        RepositoryWorkspaceOperation::Execute(_)
    )));
    assert!(matches!(
        transcript.request(execute(&selected, &["/bin/true"], "")),
        Err(slug_bzlmod_v2::RepositoryWorkspaceError::RetentionLimit)
    ));
    let after = facts(fd);
    assert_eq!((after.bytes, after.inodes), (MIN_ARCHIVE_BYTES, 8192));
    assert_eq!(bank.snapshot().backing_bytes, MIN_ARCHIVE_BYTES);
    drop(command);
    drop(view);
    drop(sealed);
    release(&bank, baseline);
}

#[test]
#[ignore = "actual compiled CLI Archive extraction and independent frozen byte and inode quotas"]
fn native_archive_measured_inode_crossing_keeps_wide_inode_quota_without_name_cost_assumption() {
    use std::io::Write;
    let (_temporary, selected, bank, baseline, scope, runtime, mut command, fd, identity) =
        initialized(2403);
    let directory = tempfile::tempdir().unwrap();
    let mut last_admitted = facts(fd);
    let mut crossing = None;
    let mut names = 0;
    // Existing archive decoder admits at most1024 entries per capture. Eight
    // independent genuine archives stay below128 state versions and64 source
    // attempts; directory entries avoid retaining file-body dedup scratch for
    // thousands of empty files. No cap or inode charging assumption changes.
    for batch in 0..8 {
        let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::default(),
        ));
        for index in 0..1024 {
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_entry_type(tar::EntryType::Directory);
            header.set_mode(0o755);
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            header.set_cksum();
            archive
                .append_data(
                    &mut header,
                    format!("inode-{batch:02}-{index:04}"),
                    std::io::empty(),
                )
                .unwrap();
        }
        let bytes = archive.into_inner().unwrap().finish().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
        file.write_all(&bytes).unwrap();
        file.flush().unwrap();
        let archive = slug_bzlmod_v2::GeneratedRepositoryArchiveEffect::new(
            Arc::from([url::Url::from_file_path(file.path())
                .unwrap()
                .to_string()
                .into()]),
            Some(sha2::Sha256::digest(&bytes).into()),
            "".into(),
            slug_bzlmod_v2::GeneratedRepositoryArchiveFormat::TarGz,
            "".into(),
            "".into(),
        )
        .unwrap();
        command = apply(
            command,
            &selected,
            RepositoryWorkspaceOperation::Archive(archive),
            &runtime,
            &scope,
        );
        names += 1024;
        let after = facts(fd);
        assert_eq!((after.bytes, after.inodes), (ARCHIVE_BYTES, 262144));
        assert!(
            after.used_inodes > last_admitted.used_inodes,
            "nonpositive charged-unit increase after archive batch {batch}"
        );
        assert!(
            after.allocated <= MIN_ARCHIVE_BYTES,
            "empty directories must fit the smallest byte quota"
        );
        if after.used_inodes > 8192 {
            crossing = Some(after);
            break;
        }
        last_admitted = after;
    }
    let crossed = crossing.expect("bounded complete extraction must cross8192 actual inode units");
    assert!(last_admitted.used_inodes <= 8192 && crossed.used_inodes > 8192);
    eprintln!(
        "Archive compaction inode facts: named_entries={names}, last_sample_fitting={last_admitted:?}, first_sample_crossed={crossed:?}"
    );
    let request = final_request(&command, &selected);
    let (command, sealed, view) = runtime
        .block_on(command.finalize_read_view(request, &scope, &|| true))
        .unwrap();
    assert_eq!(sealed.root().read_view().unwrap().file().as_raw_fd(), fd);
    assert_eq!(sealed.root().identity, identity);
    assert_eq!(
        sealed.root().frozen_archive_quota(),
        Some(FrozenArchiveQuota::MINIMUM_WIDE_INODES)
    );
    assert_eq!(
        sealed.root().state().mode(),
        RepositoryWorkspaceMode::Archive
    );
    assert_eq!(
        facts(fd),
        Facts {
            bytes: MIN_ARCHIVE_BYTES,
            ..crossed
        }
    );
    assert_eq!(bank.snapshot().backing_bytes, MIN_ARCHIVE_BYTES);
    let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(realization) =
        &sealed.request().kind
    else {
        unreachable!()
    };
    assert!(realization.transcript().records().len() <= 8);
    assert!(
        realization
            .transcript()
            .records()
            .iter()
            .all(|record| matches!(
                record.request().operation(),
                RepositoryWorkspaceOperation::Archive(_)
            ))
    );
    assert_eq!(realization.transcript().retention().body_bytes(), 0);
    drop(command);
    drop(view);
    drop(sealed);
    release(&bank, baseline);
}

#[test]
#[ignore = "actual compiled CLI refusal after physical Archive contraction/successor and beforeACK must reap before refund"]
fn native_archive_compaction_refusal_after_successor_reaps_without_publishing_or_early_refund() {
    let (_temporary, selected, bank, baseline, scope, runtime, command, fd, _identity) =
        initialized(2404);
    let command = apply(
        command,
        &selected,
        RepositoryWorkspaceOperation::File {
            path: "data".into(),
            body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(&b"unpublished"[..])),
            mode: 0o644,
        },
        &runtime,
        &scope,
    );
    let before = facts(fd);
    assert_eq!((before.bytes, before.inodes), (ARCHIVE_BYTES, 262144));
    let request = final_request(&command, &selected);
    let control = bank.reserve(4096, 0, 0).unwrap();
    let verified = Arc::new(AtomicBool::new(false));
    let admission = command
        .admit_view_finalization_for_test(request, &scope, &|| true)
        .unwrap();
    let checked = CheckedFinalize {
        inner: FinalizeLaunch::new(admission, &|| true).unwrap(),
        original_fd: fd,
        before,
        verified: verified.clone(),
        refuse_after_successor: true,
        successor_headroom: None,
        descriptors_before_reap: 0,
    };
    let retirement = checked.retirement_observer().unwrap();
    let result = runtime.block_on(process_owner::run(checked, platform(), &|| true));
    assert!(
        verified.load(Ordering::Acquire),
        "must observe actual compact quota and still-full old debit before refusing"
    );
    assert!(
        matches!(result, Err(PhysicalRootError::Inactive)),
        "a refused successor must publish no sealed/view tuple"
    );
    assert!(
        retirement.wait_until(Instant::now() + Duration::from_secs(1)),
        "owned worker must finish actual namespace cleanup/reap before generation retirement"
    );
    assert_eq!(
        (bank.snapshot().native_fds, bank.snapshot().backing_bytes),
        (0, 0)
    );
    scope.check().unwrap();
    drop(retirement);
    drop(verified);
    drop(control);
    release(&bank, baseline);
}
