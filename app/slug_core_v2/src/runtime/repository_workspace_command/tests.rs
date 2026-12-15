use std::os::fd::AsRawFd;

use slug_bzlmod_v2::HostRepositoryLabelPathValue;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_bzlmod_v2::RepositoryWorkspaceArgument;
use slug_bzlmod_v2::RepositoryWorkspaceExecute;
use starlark_map::small_map::SmallMap;

use super::*;

#[path = "tests/body_coverage_tests.rs"]
mod body_coverage_tests;
use crate::runtime::repository_physical_root::mount_lease::quota::initialized_archive_for_test;
use crate::runtime::repository_physical_root::native_tests::reservation;
use crate::runtime::repository_physical_root::tests::resources;
use crate::runtime::repository_physical_root::tests::scope;

#[test]
fn epoch_transition_admits_exact_overlap_and_preserves_prior_on_refusal() {
    use slug_bzlmod_v2::RepositoryWorkspaceResult;

    let reservation = reservation(Path::new("/__slug_repositories__/epoch_budget"), 31);
    let mut epoch = RepositoryWorkspaceEpoch::fresh(
        reservation.workspace().clone(),
        reservation.lease(),
        reservation.limits(),
    )
    .unwrap()
    .reserve(reservation, 0o755)
    .unwrap();
    let append = |transcript: &RepositoryWorkspaceTranscript| {
        let request = transcript
            .request(RepositoryWorkspaceOperation::Exists("".into()))
            .unwrap();
        transcript
            .complete(
                request,
                RepositoryWorkspaceResult::Exists(true),
                RepositoryWorkspaceMode::Archive,
                transcript.current().entries().to_vec(),
            )
            .unwrap()
    };
    for _ in 0..7 {
        epoch = epoch
            .publish_completed(append(&epoch.transcripts().unwrap()[0]))
            .unwrap();
    }
    let transcript = append(&epoch.transcripts().unwrap()[0]);
    let prior = epoch
        .body_covered_storage_partition()
        .unwrap()
        .owned_bytes()
        + std::mem::size_of::<CreditedEpoch>();
    let plan = epoch
        .publish_body_covered_epoch_transition(&transcript, 0, &|| true)
        .unwrap();
    let next = plan.0 + std::mem::size_of::<CreditedEpoch>();
    assert!(plan.1 < prior);
    const LIMIT: usize = 64 * 1024;
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(LIMIT, 1, 1).unwrap())
            .unwrap();
    let baseline = resources.snapshot().retained_bytes;
    let mut owner = CreditedEpoch::new(epoch, resources.reserve(prior, 0, 0).unwrap());
    let exact = resources
        .reserve(LIMIT - baseline - next - plan.1, 0, 0)
        .unwrap();
    let extra = resources.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        owner.replace(&resources, plan, |_| panic!("must refuse before building")),
        Err(error) if error.is_resource()
    ));
    assert_eq!(owner.epoch.transcripts().unwrap()[0].records().len(), 7);
    assert_eq!(owner.credit.bytes.charged_bytes(), prior);
    drop(extra);
    let prior_live = resources.snapshot().retained_bytes;
    assert!(matches!(
        owner.replace(&resources, plan, |_| Err(
            slug_bzlmod_v2::RepositoryWorkspaceError::ReplayConflict
        )),
        Err(PhysicalRootError::Protocol(
            slug_bzlmod_v2::RepositoryWorkspaceError::ReplayConflict
        ))
    ));
    assert_eq!(resources.snapshot().retained_bytes, prior_live);
    assert_eq!(owner.epoch.transcripts().unwrap()[0].records().len(), 7);
    owner
        .replace(&resources, plan, |epoch| {
            epoch.publish_completed(transcript)
        })
        .unwrap();
    assert_eq!(resources.snapshot().peak_retained_bytes, LIMIT);
    assert_eq!(owner.credit.bytes.charged_bytes(), next);
    assert_eq!(owner.epoch.transcripts().unwrap()[0].records().len(), 8);
    drop(owner);
    drop(exact);
    assert_eq!(resources.snapshot().retained_bytes, baseline);
}

#[test]
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
fn projected_archive_retires_shared_request_owners_before_initialization() {
    use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
    use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;

    let reservation = reservation(Path::new("/__slug_repositories__/first_archive"), 32);
    let separate = RepositoryWorkspaceTranscript::new(reservation.clone(), 0o755).unwrap();
    let epoch = RepositoryWorkspaceEpoch::fresh(
        reservation.workspace().clone(),
        reservation.lease(),
        reservation.limits(),
    )
    .unwrap()
    .reserve(reservation, 0o755)
    .unwrap();
    let operation = RepositoryWorkspaceOperation::Archive(
        GeneratedRepositoryArchiveEffect::new(
            Arc::from(["file:///tmp/first-archive.tar.gz".into()]),
            Some([17; 32]),
            "package".into(),
            GeneratedRepositoryArchiveFormat::TarGz,
            "".into(),
            "".into(),
        )
        .unwrap(),
    );
    let request = separate.request(operation).unwrap();
    archive::first_pinned_archive(&request).unwrap();
    let quote = request.body_covered_storage_partition().unwrap().total_bytes().unwrap()
        + std::mem::size_of::<RepositoryWorkspaceRequest>();
    const LIMIT: usize = 64 * 1024;
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(LIMIT, 1, 1).unwrap())
            .unwrap();
    let baseline = resources.snapshot().retained_bytes;
    let epoch_charge = epoch
        .body_covered_storage_partition()
        .unwrap()
        .owned_bytes()
        + std::mem::size_of::<CreditedEpoch>();
    let epoch = CreditedEpoch::new(epoch, resources.reserve(epoch_charge, 0, 0).unwrap());
    let canonical = &epoch.epoch.transcripts().unwrap()[0];
    assert!(!Arc::ptr_eq(canonical.current(), request.predecessor()));
    let shared = canonical.reservation().retained_storage_bytes().unwrap()
        + canonical.current().retained_metadata_bytes().unwrap();
    assert!(shared > 178);
    let foreign =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(LIMIT, 1, 1).unwrap())
            .unwrap();
    assert!(matches!(
        RepositoryWorkspaceCommand::admit_projected_archive_request(
            &epoch,
            &foreign,
            request.clone()
        ),
        Err(PhysicalRootError::Reservation)
    ));
    let pressure = resources
        .reserve(LIMIT - baseline - epoch_charge - 2 * quote, 0, 0)
        .unwrap();
    let extra = resources.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        RepositoryWorkspaceCommand::admit_projected_archive_request(
            &epoch, &resources, request.clone(),
        ),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if used + requested == limit + 1 && requested == (2 * quote) as u64
    ));
    drop(extra);
    let (credit, expected) = RepositoryWorkspaceCommand::admit_projected_archive_request(
        &epoch, &resources, request,
    )
    .unwrap();
    assert!(canonical.is_exact_next_request(&expected));
    assert_eq!(credit.retained_bytes_for_test(), quote - shared);
    assert_eq!(resources.snapshot().retained_bytes, LIMIT - quote - shared);
    let initializer = resources.reserve(quote + shared, 0, 0).unwrap();
    assert_eq!(resources.snapshot().retained_bytes, LIMIT);
    assert!(resources.reserve(1, 0, 0).is_err());
    drop((initializer, expected, credit, pressure));
    drop(epoch);
    assert_eq!(resources.snapshot().retained_bytes, baseline);
}

#[test]
fn following_archive_file_snapshot_does_not_retain_compared_request_credit() {
    use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
    use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;
    use slug_bzlmod_v2::RepositoryWorkspaceBody;
    use slug_bzlmod_v2::RepositoryWorkspaceEntry;
    use slug_bzlmod_v2::RepositoryWorkspaceResult;

    let reservation = reservation(Path::new("/__slug_repositories__/file_after_archive"), 33);
    let sampled = || {
        let history = RepositoryWorkspaceTranscript::new(reservation.clone(), 0o755).unwrap();
        let archive = RepositoryWorkspaceOperation::Archive(
            GeneratedRepositoryArchiveEffect::new(
                Arc::from(["file:///tmp/retained-fixture.tar.gz".into()]),
                Some([17; 32]),
                "".into(),
                GeneratedRepositoryArchiveFormat::TarGz,
                "".into(),
                "".into(),
            )
            .unwrap(),
        );
        let mut entries = history.current().entries().to_vec();
        entries.push(
            RepositoryWorkspaceEntry::new(
                "subdir".into(),
                0o755,
                RepositoryWorkspaceNode::Directory,
            )
            .unwrap(),
        );
        history
            .complete(
                history.request(archive).unwrap(),
                RepositoryWorkspaceResult::Archive([17; 32]),
                RepositoryWorkspaceMode::Archive,
                entries,
            )
            .unwrap()
            .request(RepositoryWorkspaceOperation::File {
                path: "BUILD.bazel".into(),
                body: RepositoryWorkspaceBody::from_arc(Arc::from(b"fixture".as_slice())),
                mode: 0o644,
            })
            .unwrap()
    };
    let expected = sampled();
    let foreign = sampled();
    assert_eq!(expected.index(), 1);
    assert!(!Arc::ptr_eq(expected.predecessor(), foreign.predecessor()));
    let weak = Arc::downgrade(foreign.predecessor());
    let quote = |request: &RepositoryWorkspaceRequest| {
        request.body_covered_storage_partition().unwrap().owned_bytes()
            + std::mem::size_of::<RepositoryWorkspaceRequest>()
    };
    let foreign_bytes = quote(&foreign);
    const LIMIT: usize = 2 * 1024 * 1024;
    const SNAPSHOT_RETAINED: usize = 22_332;
    const SHORT: usize = 161;
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(LIMIT, 1, 1).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let expected_credit = bank.reserve(quote(&expected), 0, 0).unwrap();
    let incoming = CreditedIncomingWorkspaceRequest {
        _credit: bank.reserve(foreign_bytes, 0, 0).unwrap(),
        request: foreign,
    };
    let mut workspace = CommandComparisonWorkspace::new(&bank).unwrap();
    let working_bytes = 2 * RepositoryWorkspaceBody::decode_scratch_bytes();
    let pressure = bank
        .reserve(
            LIMIT - bank.snapshot().retained_bytes - working_bytes - SNAPSHOT_RETAINED + SHORT,
            0,
            0,
        )
        .unwrap();
    // The later decoder allowance is independent. Reproduce the refusal if
    // the compared request and its charge overlap the continuation.
    let working = bank.reserve(working_bytes, 0, 0).unwrap();
    assert!(matches!(
        bank.reserve(SNAPSHOT_RETAINED, 0, 0),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if used + requested == limit + SHORT as u64 && requested == SNAPSHOT_RETAINED as u64
    ));
    drop(working);

    incoming
        .compare_and_retire(&expected, &bank, &scope(), &|| true, &mut workspace)
        .unwrap();
    assert!(weak.upgrade().is_none());
    assert_eq!(expected_credit.retained_bytes_for_test(), quote(&expected));

    let working = bank.reserve(working_bytes, 0, 0).unwrap();
    let exact = bank.reserve(foreign_bytes - SHORT, 0, 0).unwrap();
    let extra = bank.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        bank.reserve(SNAPSHOT_RETAINED, 0, 0),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if used + requested == limit + 1
    ));
    drop(extra);
    let next = bank.reserve(SNAPSHOT_RETAINED, 0, 0).unwrap();
    assert_eq!(bank.snapshot().retained_bytes, LIMIT);
    drop((next, exact, working, expected, expected_credit, pressure, workspace));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn trusted_delete_request_reuses_the_exact_epoch_predecessor_under_pressure() {
    use compact_str::CompactString;
    use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
    use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;
    use slug_bzlmod_v2::RepositoryWorkspaceEntry;
    use slug_bzlmod_v2::RepositoryWorkspaceResult;

    use crate::runtime::dice::source_service::InstalledCommandClock;
    use crate::runtime::dice::source_service::SourceServiceLimits;
    use crate::runtime::dice::source_service::SourceWorkBudget;

    const LIMIT: usize = 8 * 1024 * 1024;
    const ROOM: usize = 12_219;
    const REQUEST_BYTES: usize = 14_326;
    let selected = reservation(
        Path::new("/__slug_repositories__/trusted_delete_credit"),
        36,
    );
    let bank = resources();
    let scope = SourceServiceScope::new_installed_command(
        selected.workspace().clone(),
        SourceServiceLimits::default(),
        SourceWorkBudget::staged_cquery_qualification(),
        bank.clone(),
        InstalledCommandClock::BootstrapConfiguredGraph,
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    // The independently constructed Bzlmod input has its own fixture credit.
    let producer = bank.reserve(128 * 1024, 0, 0).unwrap();
    let mut command = RepositoryWorkspaceCommand::new(
        selected.workspace().clone(),
        selected.lease(),
        selected.limits(),
        bank.clone(),
        scope.clone(),
        &|| true,
    )
    .unwrap()
    .register_root_slot(selected.clone(), 0o755, None, &scope, &|| true)
    .unwrap();
    let archive = RepositoryWorkspaceOperation::Archive(
        GeneratedRepositoryArchiveEffect::new(
            Arc::from(["file:///tmp/trusted-delete-fixture.tar.gz".into()]),
            Some([17; 32]),
            "".into(),
            GeneratedRepositoryArchiveFormat::TarGz,
            "".into(),
            "".into(),
        )
        .unwrap(),
    );
    let complete = |history: &RepositoryWorkspaceTranscript, operation, result, entries| {
        history
            .complete(
                history.request(operation).unwrap(),
                result,
                RepositoryWorkspaceMode::Archive,
                entries,
            )
            .unwrap()
    };
    let seed = |history: &RepositoryWorkspaceTranscript| {
        let mut entries = history.current().entries().to_vec();
        entries.extend((0..40).map(|index| {
            RepositoryWorkspaceEntry::new(
                format!("d{index:02}{}", "x".repeat(217)).into(),
                0o755,
                RepositoryWorkspaceNode::Directory,
            )
            .unwrap()
        }));
        complete(
            history,
            archive.clone(),
            RepositoryWorkspaceResult::Archive([17; 32]),
            entries,
        )
    };
    let native = seed(&command.epoch().transcripts().unwrap()[0]);
    let owned = |request: &RepositoryWorkspaceRequest| {
        request
            .body_covered_storage_partition()
            .unwrap()
            .owned_bytes()
    };
    let control = std::mem::size_of::<RepositoryWorkspaceRequest>();
    let absent = CompactString::new("absent");
    let start_bytes = owned(
        &native
            .request(RepositoryWorkspaceOperation::Delete(absent.clone()))
            .unwrap(),
    );
    // Only the Delete spelling's owned capacity changes. Keep each component
    // below NAME_MAX while matching the installed request allocation quote.
    let path_bytes = REQUEST_BYTES - (start_bytes + control) + absent.capacity();
    let mut delete = vec![b'x'; path_bytes];
    for separator in (240..delete.len() - 1).step_by(241) {
        delete[separator] = b'/';
    }
    let delete = String::from_utf8(delete).unwrap();
    let operation = RepositoryWorkspaceOperation::Delete(delete.into());
    let deleted = |history: &RepositoryWorkspaceTranscript| {
        complete(
            history,
            operation.clone(),
            RepositoryWorkspaceResult::Delete(false),
            history.current().entries().to_vec(),
        )
    };
    let native_next = deleted(&native);
    let foreign = deleted(&seed(
        &RepositoryWorkspaceTranscript::new(selected, 0o755).unwrap(),
    ));
    for transcript in [native, native_next] {
        let forecast = command
            .epoch()
            .publish_body_covered_epoch_transition(&transcript, 0, &|| true)
            .unwrap();
        command
            .epoch
            .replace(&bank, forecast, |epoch| epoch.publish_completed(transcript))
            .unwrap();
    }

    let current = &command.epoch().transcripts().unwrap()[0];
    let fresh = current.request(operation.clone()).unwrap();
    let foreign = foreign.request(operation).unwrap();
    let replay = current.records()[1].request().clone();
    let canonical = current.current().clone();
    assert_eq!(fresh.index(), 2);
    assert_eq!(fresh, foreign);
    assert!(Arc::ptr_eq(&canonical, fresh.predecessor()));
    assert!(!Arc::ptr_eq(&canonical, foreign.predecessor()));

    for (request, room, extra_credit, exact) in [
        (fresh.clone(), ROOM, 1, false),
        (fresh, ROOM, 0, true),
        (foreign, REQUEST_BYTES - 1, 0, false),
        (replay, REQUEST_BYTES - 1, 0, false),
    ] {
        assert_eq!(owned(&request) + control, REQUEST_BYTES);
        let incoming = CreditedIncomingWorkspaceRequest {
            request,
            _credit: bank.reserve(REQUEST_BYTES + extra_credit, 0, 0).unwrap(),
        };
        let pressure = bank
            .reserve(LIMIT - bank.snapshot().retained_bytes - room, 0, 0)
            .unwrap();
        let result =
            command.admit_trusted_request(incoming, REQUEST_BYTES - control, &scope, &|| true);
        if exact {
            let admitted = result.as_ref().ok().unwrap();
            assert!(Arc::ptr_eq(&canonical, admitted.request.predecessor()));
            assert_eq!(admitted._credit.retained_bytes_for_test(), REQUEST_BYTES);
            assert_eq!(bank.snapshot().retained_bytes, LIMIT - ROOM);
        } else {
            assert!(matches!(result, Err(PhysicalRootError::ResourceLimitAt {
                phase: WorkspaceAllocationPhase::ExpectedRequest,
                bank: NativeResourceBank::RetainedBytes,
                used, requested, limit, ..
            }) if requested == REQUEST_BYTES as u64 && used + room as u64 == limit));
        }
        drop(result);
        drop(pressure);
    }
    drop((canonical, command, producer));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn later_archive_write_receipt_only_reserves_its_owned_footprint() {
    use slug_bzlmod_v2::RepositoryWorkspaceBody;
    use slug_bzlmod_v2::RepositoryWorkspaceEntry;
    use slug_bzlmod_v2::RepositoryWorkspaceResult;

    use crate::runtime::repository_generated_archive::RootedArchiveWrites;

    const LIMIT: usize = 2 * 1024 * 1024;
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(LIMIT, 1, ARCHIVE_BYTES).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let backing = RepositoryRootBacking::new(&bank, RepositoryWorkspaceMode::Archive).unwrap();
    let reservation = reservation(Path::new("/__slug_repositories__/later_archive_credit"), 34);
    let initial = RepositoryWorkspaceTranscript::new(reservation, 0o755).unwrap();
    let body = RepositoryWorkspaceBody::from_arc(Arc::from(b"fixture".as_slice()));
    let request = initial
        .request(RepositoryWorkspaceOperation::File {
            path: "existing".into(),
            body: body.clone(),
            mode: 0o644,
        })
        .unwrap();
    let mut entries = initial.current().entries().to_vec();
    entries.push(
        RepositoryWorkspaceEntry::new("existing".into(), 0o644, RepositoryWorkspaceNode::File(body))
            .unwrap(),
    );
    let prior = initial
        .complete(request, RepositoryWorkspaceResult::Unit, RepositoryWorkspaceMode::Archive, entries)
        .unwrap();
    // A pure receipt fixture. No descriptor, mount or filesystem authority.
    let origin = || ArchiveWriteOrigin {
        root: RootIdentity { device: 1, inode: 2, mount: 3 },
        backing: backing.clone(),
        predecessor: prior.current().clone(),
        index: prior.records().len(),
    };
    let mut workspace = CommandComparisonWorkspace::new(&bank).unwrap();
    assert!(prior.current().entries().len() <= u64::BITS as usize);
    let footprint = std::mem::size_of::<archive::ArchiveWriteReceipt>()
        + std::mem::size_of::<u64>()
        + 64;
    let pressure = bank
        .reserve(LIMIT - bank.snapshot().retained_bytes - footprint, 0, 0)
        .unwrap();
    let one = bank.reserve(1, 0, 0).unwrap();
    assert!(archive::ArchiveWriteReceipt::new(origin(), None, &bank).is_none());
    assert_eq!(bank.snapshot().retained_bytes, LIMIT - footprint + 1);
    drop(one);

    let receipt = archive::ArchiveWriteReceipt::new(origin(), None, &bank).unwrap();
    assert_eq!(bank.snapshot().retained_bytes, LIMIT);
    assert!(receipt.untouched(1));
    receipt.opened("existing");
    assert!(!receipt.untouched(1));
    drop(receipt);
    assert_eq!(bank.snapshot().retained_bytes, LIMIT - footprint);
    workspace.loan(&bank).unwrap();
    drop((workspace, pressure, backing));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    assert_eq!(bank.snapshot().backing_bytes, 0);
}

#[test]
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
fn process_job_drain_closes_admission_and_wakes_only_after_the_last_job() {
    use std::future::Future;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::task::Context;
    use std::task::Poll;
    use std::task::Wake;
    use std::task::Waker;

    #[derive(Default)]
    struct WakeCount(AtomicUsize);
    impl Wake for WakeCount {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let command = RepositoryWorkspaceCommand::new(
        scope.workspace().clone(),
        1,
        RepositoryWorkspaceRetentionLimits::new(2, 64 * 1024, 1024 * 1024).unwrap(),
        bank.clone(),
        scope,
        &|| true,
    )
    .unwrap();
    let observer = command.retirement_observer();
    let first = observer.begin_process_job().unwrap();
    let last = observer.begin_process_job().unwrap();
    let setup = observer.worker_guard();
    assert_eq!(observer.owner_count_for_test(), 4);
    let wakes = Arc::new(WakeCount::default());
    let waker = Waker::from(wakes.clone());
    let mut context = Context::from_waker(&waker);

    let mut cancelled = Box::pin(observer.close_process_jobs());
    assert!(cancelled.as_mut().poll(&mut context).is_pending());
    assert_eq!(
        observer.begin_process_job().err().unwrap().kind(),
        io::ErrorKind::WouldBlock,
    );
    let mut duplicate = Box::pin(observer.close_process_jobs());
    assert!(matches!(
        duplicate.as_mut().poll(&mut context),
        Poll::Ready(Err(error)) if error.kind() == io::ErrorKind::WouldBlock
    ));
    assert!(observer.begin_process_job().is_err());
    drop(cancelled);
    drop(observer.begin_process_job().unwrap());

    let mut waiting = Box::pin(observer.close_process_jobs());
    assert!(waiting.as_mut().poll(&mut context).is_pending());
    drop(first);
    assert_eq!(wakes.0.load(Ordering::SeqCst), 0);
    std::thread::scope(|threads| {
        threads.spawn(move || drop(last));
    });
    assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
    let Poll::Ready(Ok(closed)) = waiting.as_mut().poll(&mut context) else {
        panic!("last job retired but the drain did not complete");
    };
    assert_eq!(observer.owner_count_for_test(), 2);
    assert!(observer.begin_process_job().is_err());
    drop(closed);
    drop(observer.begin_process_job().unwrap());

    // Also cover last retirement before first poll. No wake is necessary and
    // the dormant setup/command owners still cannot hold up the job drain.
    let mut idle = Box::pin(observer.close_process_jobs());
    let Poll::Ready(Ok(closed)) = idle.as_mut().poll(&mut context) else {
        panic!("already idle process admission did not close");
    };
    drop(closed);
    drop(idle);
    drop(waiting);
    drop(duplicate);
    drop(setup);
    drop(command);
    assert!(observer.wait_until(std::time::Instant::now()));
    assert!(bank.snapshot().retained_bytes > baseline);
    drop(observer);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

fn execute(selected: &RepositoryWorkspaceReservation) -> RepositoryWorkspaceOperation {
    RepositoryWorkspaceOperation::Execute(
        RepositoryWorkspaceExecute::new(
            Arc::from([RepositoryWorkspaceArgument::String(
                "unrelated-payload".into(),
            )]),
            RepositoryEnvironmentSnapshot::empty(),
            SmallMap::new(),
            600,
            true,
            HostRepositoryLabelPathValue::new(
                selected.display_root().clone(),
                PathObservationNamespace::Materialization(selected.instance()),
            )
            .unwrap(),
            slug_bzlmod_v2::RepositoryWorkspaceReadViewManifest::empty(selected),
        )
        .unwrap(),
    )
}
fn release(bank: &RepositoryRootResources, baseline: usize, fd: i32) {
    assert_eq!(unsafe { libc::fcntl(fd, libc::F_GETFD) }, -1);
    let now = bank.snapshot();
    assert_eq!(
        (now.retained_bytes, now.native_fds, now.backing_bytes),
        (baseline, 0, 0)
    );
}
fn start(
    selected: Arc<RepositoryWorkspaceReservation>,
    bank: Arc<RepositoryRootResources>,
    scope: Arc<SourceServiceScope>,
) -> (RepositoryWorkspaceCommand, i32) {
    let (builder, initial) = initialized_archive_for_test(selected.clone(), &bank, &scope).unwrap();
    let fd = builder.file.as_raw_fd();
    let command = RepositoryWorkspaceCommand::new(
        selected.workspace().clone(),
        selected.lease(),
        selected.limits(),
        bank,
        scope.clone(),
        &|| true,
    )
    .unwrap()
    .reserve_root(builder, initial, &scope, &|| true)
    .unwrap();
    (command, fd)
}
fn write_one(
    command: RepositoryWorkspaceCommand,
    selected: &RepositoryWorkspaceReservation,
    scope: &Arc<SourceServiceScope>,
) -> RepositoryWorkspaceCommand {
    let request = command
        .request(
            selected,
            RepositoryWorkspaceOperation::File {
                path: "out".into(),
                body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(
                    b"one".as_slice(),
                )),
                mode: 0o644,
            },
            scope,
            &|| true,
        )
        .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    command
        .apply(
            request,
            &runtime,
            &crate::runtime::ArchiveDistdirPolicy::default(),
            scope,
            &|| true,
        )
        .unwrap()
}

#[test]
fn execute_comparison_retires_only_its_temporary_request_credit() {
    let selected = reservation(Path::new("/__slug_repositories__/execute_credit"), 35);
    let fresh = || {
        RepositoryWorkspaceEpoch::fresh(
            selected.workspace().clone(),
            selected.lease(),
            selected.limits(),
        )
        .unwrap()
    };
    let epoch = fresh().reserve(selected.clone(), 0o755).unwrap();
    let wrong = fresh().reserve(selected.clone(), 0o700).unwrap();
    let incoming = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755)
        .unwrap()
        .request(execute(&selected))
        .unwrap();
    let predecessor = Arc::downgrade(incoming.predecessor());
    assert!(!Arc::ptr_eq(
        incoming.predecessor(),
        epoch.transcripts().unwrap()[0].current(),
    ));

    const LIMIT: usize = 64 * 1024;
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(LIMIT, 1, 1).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let covered = CoveredWorkspaceRequest::empty(incoming, &bank).unwrap();
    let covered_live = bank.snapshot().retained_bytes;
    let control = std::mem::size_of::<NativeProcessAdmission>();
    let comparison = arc_bytes::<RepositoryWorkspaceRequest>().unwrap() + covered.owned_bytes();
    let pressure = bank.reserve(LIMIT - covered_live - control - comparison, 0, 0).unwrap();
    let extra = bank.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        RepositoryWorkspaceCommand::admit_execute_request_comparison(&epoch, &bank, &covered),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if used + requested == limit + 1 && requested == (control + comparison) as u64
    ));
    drop(extra);
    assert!(matches!(
        RepositoryWorkspaceCommand::admit_execute_request_comparison(&wrong, &bank, &covered),
        Err(PhysicalRootError::Protocol(
            slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
        ))
    ));
    assert_eq!(bank.snapshot().retained_bytes, LIMIT - control - comparison);

    let admission =
        RepositoryWorkspaceCommand::admit_execute_request_comparison(&epoch, &bank, &covered)
            .unwrap();
    assert_eq!(admission.retained_bytes_for_test(), control);
    assert_eq!(bank.snapshot().retained_bytes, LIMIT - comparison);
    let later = bank.reserve(comparison, 0, 0).unwrap();
    assert!(bank.reserve(1, 0, 0).is_err());
    drop((later, pressure, admission));
    assert_eq!(bank.snapshot().retained_bytes, covered_live);
    assert!(predecessor.upgrade().is_some());
    drop(covered);
    assert!(predecessor.upgrade().is_none());
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn command_creation_is_fresh_and_scope_refusal_precedes_native_allocation() {
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let canceled = scope();
    canceled.cancel();
    assert!(matches!(
        RepositoryWorkspaceCommand::new(
            NormalizedAbsolutePath::new("/command").unwrap(),
            7,
            RepositoryWorkspaceRetentionLimits::new(128, 16 * 1024 * 1024, ARCHIVE_BYTES).unwrap(),
            bank.clone(),
            canceled,
            &|| true
        ),
        Err(PhysicalRootError::SourceService(
            SourceServiceError::Cancelled
        ))
    ));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    let scope = scope();
    assert!(matches!(
        RepositoryWorkspaceCommand::new(
            NormalizedAbsolutePath::new("/other-command").unwrap(),
            7,
            RepositoryWorkspaceRetentionLimits::new(128, 16 * 1024 * 1024, ARCHIVE_BYTES).unwrap(),
            bank.clone(),
            scope.clone(),
            &|| true,
        ),
        Err(PhysicalRootError::SourceService(
            SourceServiceError::ForeignScope
        ))
    ));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    let command = RepositoryWorkspaceCommand::new(
        scope.workspace().clone(),
        7,
        RepositoryWorkspaceRetentionLimits::new(128, 16 * 1024 * 1024, ARCHIVE_BYTES).unwrap(),
        bank.clone(),
        scope,
        &|| true,
    )
    .unwrap();
    assert_eq!(command.epoch().lease(), Some(7));
    assert!(command.epoch().transcripts().unwrap().is_empty());
    drop(command);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
#[ignore = "requires actual archive root/initial seed under trusted Rust bwrap fixture"]
fn native_command_seal_retires_seed_and_exact_replay_keeps_epoch_unchanged() {
    let fixture = tempfile::Builder::new()
        .prefix("slug-wp425-rolling-")
        .tempdir()
        .unwrap();
    let display = fixture.path().join("root");
    std::fs::create_dir(&display).unwrap();
    let selected = reservation(&display, 1801);
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let producer = bank.reserve(1024 * 1024, 0, 0).unwrap();
    let (command, fd) = start(selected.clone(), bank.clone(), scope.clone());
    let command = write_one(command, &selected, &scope);
    let epoch = command.epoch().clone();
    let replay = command
        .request_at(
            &selected,
            0,
            RepositoryWorkspaceOperation::File {
                path: "out".into(),
                body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(
                    b"one".as_slice(),
                )),
                mode: 0o644,
            },
            &scope,
            &|| true,
        )
        .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let command = command
        .apply(
            replay,
            &runtime,
            &crate::runtime::ArchiveDistdirPolicy::default(),
            &scope,
            &|| true,
        )
        .unwrap();
    assert_eq!(command.epoch(), &epoch);
    // Data FD, initial token/owner, and the command's separate domain owner.
    assert_eq!(bank.snapshot().native_fds, 4);
    let (command, sealed) = command.seal_root(&selected, 1, &scope, &|| true).unwrap();
    // Sealing retires the root's token; the command still owns its namespace.
    assert_eq!(bank.snapshot().native_fds, 2);
    assert!(
        matches!(sealed.state().entry("out").unwrap().node(),RepositoryWorkspaceNode::File(body)if body.equals_slice(b"one"))
    );
    assert!(
        command
            .request(&selected, execute(&selected), &scope, &|| true)
            .is_err()
    );
    drop(sealed);
    drop(command);
    drop(epoch);
    drop(producer);
    release(&bank, baseline, fd);
}

#[test]
#[ignore = "requires actual archive root/initial seed under trusted Rust bwrap fixture"]
fn native_command_closed_realization_rehomes_equal_aliases_and_refuses_changed_history() {
    for (native_input, extra_history, tight) in [
        (true, false, true),
        (false, false, true),
        (false, false, false),
        (false, true, false),
    ] {
        let fixture = tempfile::Builder::new()
            .prefix("slug-wp425-rolling-")
            .tempdir()
            .unwrap();
        let display = fixture.path().join("root");
        std::fs::create_dir(&display).unwrap();
        let selected = reservation(&display, 1811);
        let bank = resources();
        let baseline = bank.snapshot().retained_bytes;
        let scope = scope();
        // Includes the independently built Packed comparison graph and codec
        // workspace; these pure inputs confer no native ownership authority.
        let producer = bank.reserve(4 * 1024 * 1024, 0, 0).unwrap();
        let (command, fd) = start(selected.clone(), bank.clone(), scope.clone());
        let request = command
            .request(
                &selected,
                super::super::tests::packed_file_operation(),
                &scope,
                &|| true,
            )
            .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let command = command
            .apply(
                request,
                &runtime,
                &crate::runtime::ArchiveDistdirPolicy::default(),
                &scope,
                &|| true,
            )
            .unwrap();
        let native = &command.epoch().transcripts().unwrap()[0];
        let native_state = native.current().clone();
        let native_realization = native.realize(1).unwrap();
        let identity = native_realization.source_identity().clone();
        let history = native
            .body_covered_storage_partition()
            .unwrap()
            .owned_bytes();
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let epoch_history_bytes = native.retention().metadata_bytes()
            - std::mem::size_of::<RepositoryWorkspaceTranscript>();
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let before_seal = command.epoch_debit_for_test();
        let (realization, weak) = if native_input {
            (native_realization, None)
        } else {
            let (foreign, weak) =
                super::super::tests::foreign_file_realization(native, extra_history);
            (foreign, Some(weak))
        };
        assert_eq!(realization.source_identity(), &identity);
        let request = Arc::new(slug_bzlmod_v2::RepositoryMaterializationRequest {
            id: slug_bzlmod_v2::RepositoryMaterializationRequestId {
                workspace: selected.workspace().clone(),
                canonical_repo: selected.repository().clone(),
            },
            repo_spec: selected.expected_repo_spec().as_ref().clone(),
            kind: slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(realization),
        });
        let counters = scope.snapshot();
        let incoming = request
            .general_workspace_body_covered_storage_partition()
            .unwrap()
            .total_bytes()
            .unwrap();
        let filler = tight.then(|| {
            const LIMIT: usize = 8 * 1024 * 1024; // The fixture bank in resources().
            let before = bank.snapshot().retained_bytes;
            let candidates = command
                .materialization_body_candidates(&request, &scope, &|| true)
                .unwrap();
            let candidate_bytes = bank.snapshot().retained_bytes - before;
            drop(candidates);
            bank.reserve(
                LIMIT - before - candidate_bytes - (incoming - history),
                0,
                0,
            )
            .unwrap()
        });
        let admission = command.admit_materialization_seal(request.clone(), &scope, &|| true, 0);
        if tight && !native_input {
            assert!(matches!(admission, Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes, requested, ..
            }) if requested as usize == incoming));
            drop((request, native_state, filler, producer));
            assert!(weak.is_none_or(|weak| weak.upgrade().is_none()));
            release(&bank, baseline, fd);
            continue;
        }
        // Finalization owns independent physical verification scratch.
        drop(filler);
        let result = admission.and_then(|admission| {
            assert_eq!(
                admission.credit.bytes.charged_bytes(),
                incoming - if native_input { history } else { 0 },
            );
            assert_eq!(admission.shared_transcript, native_input.then_some(history));
            admission.seal(&scope, &|| true)
        });
        if extra_history {
            assert!(matches!(
                result,
                Err(PhysicalRootError::Protocol(
                    slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor
                ))
            ));
        } else {
            let (command, sealed) = result.unwrap();
            command.check_epoch_body_coverage(&scope, &|| true).unwrap();
            let (canonical, root, history) = sealed.into_parts();
            assert_eq!(Arc::ptr_eq(&canonical, &request), native_input);
            let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(realization) =
                &canonical.kind
            else {
                panic!()
            };
            assert_eq!(realization.source_identity(), &identity);
            assert!(Arc::ptr_eq(realization.final_state(), &native_state));
            assert!(Arc::ptr_eq(root.state(), &native_state));
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            {
                let pending = command.roots[0].pending_epoch_history.as_ref();
                assert_eq!(pending.is_some(), native_input);
                if let Some(pending) = pending {
                    assert!(Arc::ptr_eq(pending, &history));
                }
                assert_eq!(
                    command.epoch_debit_for_test()
                        + usize::from(native_input) * epoch_history_bytes,
                    before_seal,
                );
            }
            drop(request);
            assert!(weak.is_none_or(|weak| weak.upgrade().is_none()));
            assert_eq!(scope.snapshot().source_attempts, counters.source_attempts);
            assert_eq!(scope.snapshot().decoded_bytes, counters.decoded_bytes);
            let history_owner = Arc::downgrade(&history);
            drop((canonical, root, history, native_state));
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            assert_eq!(history_owner.strong_count(), usize::from(native_input));
            drop(command);
            assert!(history_owner.upgrade().is_none());
            drop(producer);
            release(&bank, baseline, fd);
            continue;
        }
        drop((request, native_state));
        assert!(weak.is_none_or(|weak| weak.upgrade().is_none()));
        drop(producer);
        release(&bank, baseline, fd);
    }
}

#[test]
#[ignore = "requires actual archive root/initial seed under trusted Rust bwrap fixture"]
fn native_command_refuses_rewritten_epoch_and_actual_tree_drift_before_quota_setup() {
    for drift in [false, true] {
        let fixture = tempfile::Builder::new()
            .prefix("slug-wp425-rolling-")
            .tempdir()
            .unwrap();
        let display = fixture.path().join("root");
        std::fs::create_dir(&display).unwrap();
        let selected = reservation(&display, 1802 + u64::from(drift));
        let bank = resources();
        let baseline = bank.snapshot().retained_bytes;
        let scope = scope();
        let producer = bank.reserve(1024 * 1024, 0, 0).unwrap();
        let (command, fd) = start(selected.clone(), bank.clone(), scope.clone());
        let mut command = write_one(command, &selected, &scope);
        let request = command
            .request(&selected, execute(&selected), &scope, &|| true)
            .unwrap();
        if drift {
            let _scratch = bank.reserve(IO_SCRATCH, 3, 0).unwrap();
            let root = &command.roots[0].progress.as_ref().unwrap().builder;
            RootIo::new(&root.file, io_limits(root.mode, &selected))
                .unwrap()
                .write_file(
                    Path::new("out"),
                    b"bad",
                    0o644,
                    WriteMode::ReplaceRegular,
                    &|| true,
                )
                .unwrap();
        } else {
            // Same final tree, different complete history. Only tests can replace
            // this private slot; ordinary callers cannot import an old epoch.
            let initial = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
            let mut alternate = RepositoryWorkspaceEpoch::fresh(
                selected.workspace().clone(),
                selected.lease(),
                selected.limits(),
            )
            .unwrap()
            .reserve(selected.clone(), 0o755)
            .unwrap();
            let mut transcript = initial;
            for bytes in [b"two".as_slice(), b"one".as_slice()] {
                let req = transcript
                    .request(RepositoryWorkspaceOperation::File {
                        path: "out".into(),
                        body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(bytes)),
                        mode: 0o644,
                    })
                    .unwrap();
                transcript = transcript
                    .complete(
                        req,
                        RepositoryWorkspaceResult::Unit,
                        RepositoryWorkspaceMode::Archive,
                        vec![
                            slug_bzlmod_v2::RepositoryWorkspaceEntry::new(
                                "".into(),
                                0o755,
                                RepositoryWorkspaceNode::Directory,
                            )
                            .unwrap(),
                            slug_bzlmod_v2::RepositoryWorkspaceEntry::new(
                                "out".into(),
                                0o644,
                                RepositoryWorkspaceNode::File(
                                    slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(
                                        bytes,
                                    )),
                                ),
                            )
                            .unwrap(),
                        ],
                    )
                    .unwrap();
                alternate = alternate.publish_completed(transcript.clone()).unwrap();
            }
            assert_eq!(
                alternate.transcripts().unwrap()[0].current(),
                command.roots[0]
                    .progress
                    .as_ref()
                    .unwrap()
                    .transcript()
                    .current()
            );
            let credit = bank
                .reserve(alternate.retained_storage_bytes().unwrap(), 0, 0)
                .unwrap();
            command.epoch = CreditedEpoch::new(alternate, credit);
        }
        let result = command.admit_first_execute(request, &scope, &|| true);
        if drift {
            assert!(matches!(result, Err(PhysicalRootError::Snapshot)));
        } else {
            assert!(matches!(
                result,
                Err(PhysicalRootError::Protocol(
                    slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor
                ))
            ));
        }
        drop(producer);
        release(&bank, baseline, fd);
    }
}

#[test]
#[ignore = "requires actual Archive history above Process bound; finite 64MiB+1 body fixture"]
fn native_command_first_execute_checks_deleted_history_without_lowering_archive_admission() {
    use std::time::Duration;
    use std::time::Instant;

    use crate::runtime::dice::source_service::SourceServiceLimits;
    let fixture = tempfile::Builder::new()
        .prefix("slug-wp425-rolling-")
        .tempdir()
        .unwrap();
    let display = fixture.path().join("root");
    std::fs::create_dir(&display).unwrap();
    let selected = reservation(&display, 1804);
    // Positive overlap allowance for input Vec→Arc, actual snapshot and both
    // old/new immutable epoch guards. This is not a whole-command RSS baseline.
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(1024 * 1024 * 1024, 32, 4 * ARCHIVE_BYTES).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let deadline = Instant::now() + Duration::from_secs(26);
    let scope = SourceServiceScope::new_for_test(
        selected.workspace().clone(),
        deadline,
        deadline + Duration::from_secs(1),
        SourceServiceLimits::default(),
    )
    .unwrap();
    let size =
        usize::try_from(slug_bzlmod_v2::REPOSITORY_WORKSPACE_PROCESS_BODY_BYTES + 1).unwrap();
    let producer = bank.reserve(2 * size + 1024 * 1024, 0, 0).unwrap();
    let (command, fd) = start(selected.clone(), bank.clone(), scope.clone());
    let body: Arc<[u8]> = Arc::from(vec![b'x'; size]);
    let request = command
        .request(
            &selected,
            RepositoryWorkspaceOperation::File {
                path: "large".into(),
                body: body.into(),
                mode: 0o644,
            },
            &scope,
            &|| true,
        )
        .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let command = command
        .apply(
            request,
            &runtime,
            &crate::runtime::ArchiveDistdirPolicy::default(),
            &scope,
            &|| true,
        )
        .unwrap();
    let request = command
        .request(
            &selected,
            RepositoryWorkspaceOperation::Delete("large".into()),
            &scope,
            &|| true,
        )
        .unwrap();
    let command = command
        .apply(
            request,
            &runtime,
            &crate::runtime::ArchiveDistdirPolicy::default(),
            &scope,
            &|| true,
        )
        .unwrap();
    let transcript = &command.epoch().transcripts().unwrap()[0];
    assert_eq!(transcript.current().entries().len(), 1);
    assert_eq!(transcript.retention().body_bytes(), size as u64);
    assert!(matches!(
        command.request(&selected, execute(&selected), &scope, &|| true),
        Err(PhysicalRootError::Protocol(
            slug_bzlmod_v2::RepositoryWorkspaceError::RetentionLimit
        ))
    ));
    // The valid Archive-only result still seals after Process admission refuses.
    let (command, sealed) = command.seal_root(&selected, 2, &scope, &|| true).unwrap();
    assert_eq!(sealed.state().mode(), RepositoryWorkspaceMode::Archive);
    assert_eq!(sealed.state().entries().len(), 1);
    drop(sealed);
    drop(command);
    drop(producer);
    release(&bank, baseline, fd);
}
