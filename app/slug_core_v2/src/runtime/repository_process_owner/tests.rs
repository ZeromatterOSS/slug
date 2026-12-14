use super::*;

#[test]
fn control_read_preserves_queued_completion_and_requires_done_before_eof() {
    let (control, helper) = spawn::socket().unwrap();
    assert!(matches!(
        receive_control(control.as_fd(), Phase::Running).unwrap(),
        ControlRead::Pending
    ));

    let done = Frame::new(Kind::Done, [17; 16], 1);
    wire::send(helper.as_fd(), &done, &[]).unwrap();
    drop(helper);
    let ControlRead::Frame(received, rights) =
        receive_control(control.as_fd(), Phase::Running).unwrap()
    else {
        panic!("queued completion must be read before closure");
    };
    assert_eq!(received, done);
    assert!(rights.is_empty());
    assert!(matches!(
        receive_control(control.as_fd(), Phase::Running),
        Err(PhysicalRootError::Io(error)) if error.to_string() == "helper closed before completion"
    ));
    assert!(matches!(
        receive_control(control.as_fd(), Phase::Done).unwrap(),
        ControlRead::Closed
    ));
}

#[test]
fn whole_millisecond_launch_admission_records_the_first_scope_refusal() {
    let deadline = Instant::now() + Duration::from_secs(27);
    let scope = || {
        SourceServiceScope::new_for_test(
            slug_workspace_v2::NormalizedAbsolutePath::new("/workspace").unwrap(),
            deadline,
            deadline + Duration::from_secs(3),
            Default::default(),
        )
        .unwrap()
    };
    let owner = scope();
    for micros in [1000, 1999, 2000] {
        assert_eq!(
            source_work_millis(&owner, || deadline - Duration::from_micros(micros)).unwrap(),
            micros / 1000,
        );
        assert_eq!(owner.first_error(), None);
    }
    let refused = source_work_millis(&owner, || deadline - Duration::from_nanos(999_999));
    assert!(
        matches!(
            refused,
            Err(PhysicalRootError::SourceService(
                SourceServiceError::WorkDeadline
            ))
        ),
        "{refused:?}"
    );
    assert_eq!(owner.first_error(), Some(SourceServiceError::WorkDeadline));
    assert!(matches!(
        source_work_millis(&owner, || panic!("a recorded deadline stops admission")),
        Err(PhysicalRootError::SourceService(
            SourceServiceError::WorkDeadline
        ))
    ));

    let cancelled = scope();
    cancelled.cancel();
    assert!(matches!(
        source_work_millis(&cancelled, || panic!("check cancellation before the clock")),
        Err(PhysicalRootError::SourceService(
            SourceServiceError::Cancelled
        ))
    ));
}

fn bank() -> Arc<RepositoryRootResources> {
    RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(8 * 1024 * 1024, 16, ARCHIVE_BYTES).unwrap(),
    )
    .unwrap()
}
#[test]
fn capture_exact_and_plus_one_caps_apply_independently_to_each_stream() {
    let bank = bank();
    let baseline = bank.snapshot();
    {
        let mut captures = capture::Captures::new(&bank, RunMode::FirstExecute).unwrap();
        for stderr in [false, true] {
            for _ in 0..8 {
                captures
                    .drain_with(stderr, |bytes| {
                        bytes.fill(0xff);
                        Ok(bytes.len())
                    })
                    .unwrap();
            }
        }
        assert_eq!(captures.stream_len(false), capture::STREAM_LIMIT);
        assert_eq!(captures.stream_len(true), capture::STREAM_LIMIT);
        for stderr in [false, true] {
            let e = captures
                .drain_with(stderr, |bytes| {
                    bytes[0] = 0;
                    Ok(1)
                })
                .unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::FileTooLarge);
            assert_eq!(
                e.to_string(),
                if stderr {
                    "repository process stderr output limit"
                } else {
                    "repository process stdout output limit"
                },
            );
        }
    }
    let after = bank.snapshot();
    assert_eq!(after.retained_bytes, baseline.retained_bytes);
    assert_eq!(after.backing_bytes, baseline.backing_bytes);
    assert_eq!(after.native_fds, baseline.native_fds);
}
#[test]
fn capture_handles_eintr_eagain_eof_and_bounded_turn_fairness() {
    let bank = bank();
    let mut captures = capture::Captures::new(&bank, RunMode::FirstExecute).unwrap();
    let mut calls = 0;
    captures
        .drain_with(false, |bytes| {
            calls += 1;
            match calls {
                1 => Err(io::Error::from_raw_os_error(libc::EINTR)),
                2 => {
                    bytes[..3].copy_from_slice(&[0, 0xff, b'x']);
                    Ok(3)
                }
                _ => Err(io::Error::from_raw_os_error(libc::EAGAIN)),
            }
        })
        .unwrap();
    assert_eq!(captures.stream_len(false), 3);
    assert!(!captures.out_eof);
    captures.drain_with(false, |_| Ok(0)).unwrap();
    assert!(captures.out_eof);
    captures
        .drain_with(false, |_| panic!("EOF must be sticky"))
        .unwrap();
    let mut reads = 0;
    captures
        .drain_with(true, |bytes| {
            reads += 1;
            bytes[0] = 1;
            Ok(1)
        })
        .unwrap();
    assert_eq!(reads, 16);
    assert_eq!(captures.stream_len(true), 16);
    assert!(!captures.err_eof);
}
#[test]
fn capture_refuses_before_allocation_when_credit_is_insufficient() {
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(1024, 1, 1).unwrap())
            .unwrap();
    let before = resources.snapshot().retained_bytes;
    assert!(matches!(
        capture::Captures::new(&resources, RunMode::FirstExecute),
        Err(error) if error.is_resource()
    ));
    assert_eq!(resources.snapshot().retained_bytes, before);
}
#[test]
fn quiet_capture_admits_only_empty_streams_under_payload_refusal_pressure() {
    const BANK: usize = 1024;
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(BANK, 1, 1).unwrap())
            .unwrap();
    let initial = resources.snapshot().retained_bytes;
    let held = resources
        .reserve(BANK - initial - capture::QUIET_CAPTURE_BYTES, 0, 0)
        .unwrap();
    let baseline = resources.snapshot().retained_bytes;
    assert!(matches!(
        capture::Captures::new(&resources, RunMode::FirstExecute),
        Err(error) if error.is_resource()
    ));
    {
        let mut captures = capture::Captures::new(&resources, RunMode::FinalizeProcess).unwrap();
        assert_eq!(resources.snapshot().retained_bytes, BANK);
        assert_eq!(
            (captures.stream_len(false), captures.stream_len(true)),
            (0, 0)
        );
        assert_eq!(resources.snapshot().native_fds, 0);
        assert_eq!(resources.snapshot().backing_bytes, 0);
        captures
            .drain_with(false, |_| Err(io::ErrorKind::WouldBlock.into()))
            .unwrap();
        assert!(!captures.out_eof);
        // Only a real zero-length read closes the stream. Extra bytes refuse
        // without retaining data or fabricating EOF for the process proof.
        let error = captures
            .drain_with(false, |scratch| {
                assert_eq!(scratch.len(), 1);
                scratch[0] = b'x';
                Ok(1)
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(captures.stream_len(false) == 0 && !captures.out_eof);
    }
    for mode in [
        RunMode::InitializeArchive,
        RunMode::FinalizeProcess,
        RunMode::SealArchiveOverlay,
    ] {
        let mut captures = capture::Captures::new(&resources, mode).unwrap();
        captures.drain_with(false, |_| Ok(0)).unwrap();
        captures.drain_with(true, |_| Ok(0)).unwrap();
        assert!(captures.out_eof && captures.err_eof);
    }
    assert_eq!(resources.snapshot().retained_bytes, baseline);
    drop(held);
    assert_eq!(resources.snapshot().retained_bytes, initial);
}

#[test]
fn source_bootstrap_control_fits_exact_retained_headroom_below_payload_allowance() {
    const BYTES: usize = 16 * 1024 * 1024;
    let source_mode = RunMode::SealArchiveOverlay;
    let payload_mode = RunMode::FirstExecute;
    let display = format!("{}/v1/{}", wire::RESERVED_PREFIX, "a".repeat(64));
    let workspace = format!("/{}", "w".repeat(52));
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(BYTES, CONTROL_FDS, payload_mode.temporary_backing())
            .unwrap(),
    )
    .unwrap();
    let initial = bank.snapshot().retained_bytes;
    let source = POST_REAP_CONTROL_BYTES
        + source_mode
            .metadata_plan_allowance(display.as_bytes(), workspace.as_bytes())
            .unwrap();
    let fallback = control_bytes(source_mode);
    let payload = THREAD_STACK + wire::PLAN_RETAINED_BYTES + 512 * 1024;
    assert_eq!(source_mode.plan_retained_bytes(), 851_968);
    assert_eq!(fallback, 1_638_400);
    assert_eq!(source, 1_589_248);
    let component = "a".repeat(255);
    let maximum = format!("/{}", [component.as_str(); 16].join("/"));
    assert_eq!(
        source_mode.metadata_plan_allowance(maximum.as_bytes(), maximum.as_bytes()),
        Some(source_mode.plan_retained_bytes())
    );
    let oversized = format!("{maximum}/x");
    for invalid in [b"relative".as_slice(), oversized.as_bytes(), b"/a\0"] {
        assert_eq!(
            source_mode.metadata_plan_allowance(display.as_bytes(), invalid),
            None
        );
    }
    for mode in [
        RunMode::InitializeArchive,
        RunMode::FinalizeSelectedRuntime,
        RunMode::FinalizeSourceArchive,
        RunMode::InitializeCompactSourceArchive,
        RunMode::FinalizeCompactSourceArchive,
    ] {
        assert_eq!(control_bytes(mode), fallback);
        assert_eq!(mode.temporary_backing(), source_mode.temporary_backing());
    }
    for mode in [RunMode::FirstExecute, RunMode::AttachSelectedWorkspace] {
        assert_eq!(control_bytes(mode), payload);
        assert_eq!(
            mode.metadata_plan_allowance(display.as_bytes(), workspace.as_bytes()),
            None
        );
    }
    assert_eq!(
        RunMode::PackArchiveReadGroup
            .metadata_plan_allowance(display.as_bytes(), workspace.as_bytes()),
        None
    );
    assert!(payload > source);
    let held = bank.reserve(BYTES - initial - source, 0, 0).unwrap();
    assert!(matches!(
        bank.reserve_process_temporary(payload, CONTROL_FDS, payload_mode),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            ..
        })
    ));
    let admitted = bank
        .reserve_process_temporary(source, CONTROL_FDS, source_mode)
        .unwrap();
    assert_eq!(bank.snapshot().retained_bytes, BYTES);
    assert_eq!(bank.snapshot().native_fds, CONTROL_FDS);
    assert_eq!(
        bank.snapshot().backing_bytes,
        source_mode.temporary_backing()
    );
    drop(admitted);
    let one = bank.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        bank.reserve_process_temporary(source, CONTROL_FDS, source_mode),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            ..
        })
    ));
    drop((one, held));
    assert_eq!(bank.snapshot().retained_bytes, initial);
}

#[test]
fn closed_metadata_mirror_addition_uses_exact_shared_bank_headroom() {
    const BYTES: usize = 4 * 1024 * 1024;
    let mode = RunMode::InitializeSelectedRuntime;
    let display = wire::SELECTED_RUNTIME_ROOT.as_bytes();
    let paths = [display, b"/workspace", display];
    let rows: Vec<_> = (0..wire::MAX_MIRRORS)
        .map(|index| wire::MirrorEntry {
            name: CString::new(format!("item{index:03}")).unwrap(),
            source: wire::MirrorSource::Symlink(c"usr/bin".into()),
        })
        .collect();
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(BYTES, CONTROL_FDS, mode.temporary_backing()).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot();
    let retained = POST_REAP_CONTROL_BYTES
        + wire::actual_closed_plan_allowance(paths, &rows, &[]).unwrap();
    let additional = retained.checked_sub(METADATA_COLLECTION_BYTES).unwrap();
    assert!(additional > 0 && retained < control_bytes(mode));
    let held = bank
        .reserve(BYTES - baseline.retained_bytes - retained, 0, 0)
        .unwrap();
    let mut credit = bank
        .reserve_process_temporary(METADATA_COLLECTION_BYTES, CONTROL_FDS, mode)
        .unwrap();
    let extra = bank.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        fund_metadata_plan(&bank, &mut credit, retained - POST_REAP_CONTROL_BYTES, POST_REAP_CONTROL_BYTES),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            requested,
            ..
        }) if requested == additional as u64
    ));
    assert_eq!(credit.bytes.charged_bytes(), METADATA_COLLECTION_BYTES);
    drop(extra);
    fund_metadata_plan(&bank, &mut credit, retained - POST_REAP_CONTROL_BYTES, POST_REAP_CONTROL_BYTES).unwrap();
    assert_eq!(credit.bytes.charged_bytes(), retained);
    assert_eq!(bank.snapshot().retained_bytes, BYTES);
    assert_eq!(bank.snapshot().native_fds, CONTROL_FDS);
    assert_eq!(bank.snapshot().backing_bytes, mode.temporary_backing());
    drop((credit, held));
    let retired = bank.snapshot();
    assert_eq!(retired.retained_bytes, baseline.retained_bytes);
    assert_eq!(retired.native_fds, baseline.native_fds);
    assert_eq!(retired.backing_bytes, baseline.backing_bytes);

    // Use the headroom at the warm compressed Archive initializer refusal.
    // Exercise a small closed mirror plan and the measured earlier occupancy
    // without requiring that the test host expose the same root entries.
    const OBSERVED_HEADROOM: usize = 536_870_912 - 535_583_776;
    let held = bank
        .reserve(BYTES - baseline.retained_bytes - OBSERVED_HEADROOM, 0, 0)
        .unwrap();
    let mut credit = bank
        .reserve_process_temporary(METADATA_COLLECTION_BYTES, CONTROL_FDS, mode)
        .unwrap();
    let small = wire::actual_closed_plan_allowance(paths, &rows[..32], &[]).unwrap();
    fund_metadata_plan(&bank, &mut credit, small, POST_REAP_CONTROL_BYTES).unwrap();
    assert!(credit.bytes.charged_bytes() < OBSERVED_HEADROOM);
    drop((credit, held));
    assert_eq!(bank.snapshot().retained_bytes, baseline.retained_bytes);
    assert_eq!(bank.snapshot().native_fds, baseline.native_fds);
    assert_eq!(bank.snapshot().backing_bytes, baseline.backing_bytes);
}

pub(super) fn small_metadata_mirror_rows() -> Vec<wire::MirrorEntry> {
    const BINDS: usize = 12;
    const ROWS: usize = 18;
    // Twelve 30-byte bind rows, four 17-byte symlink rows, and two 19-byte
    // symlink rows give the observed 466-byte mirror frame.
    (0..ROWS)
        .map(|index| {
            if index < BINDS {
                wire::MirrorEntry {
                    name: CString::new(format!("b{index:04}")).unwrap(),
                    source: wire::MirrorSource::Bind {
                        fd: wire::FIRST_MIRROR_FD + index as i32,
                        device: 1,
                        inode: 1 + index as u64,
                        mode: libc::S_IFDIR | 0o755,
                    },
                }
            } else {
                wire::MirrorEntry {
                    name: CString::new(format!("s{index:02}")).unwrap(),
                    source: wire::MirrorSource::Symlink(
                        if index < ROWS - 2 { c"usr/x" } else { c"usr/bin" }.into(),
                    ),
                }
            }
        })
        .collect()
}

#[test]
fn small_closed_metadata_plan_retires_collection_credit_before_spawn() {
    const LIMIT: usize = 512 * 1024 * 1024;
    const OLD_HEADROOM: usize = 3_002;
    const BINDS: usize = 12;
    let mode = RunMode::FinalizeProcess;
    let prefix = format!("{}/v1/", wire::RESERVED_PREFIX);
    let display = format!("{prefix}{}", "d".repeat(128 - prefix.len()));
    let workspace = format!("/{}", "w".repeat(52));
    let paths = [display.as_bytes(), workspace.as_bytes(), display.as_bytes()];
    let rows = small_metadata_mirror_rows();
    let plan = wire::actual_closed_plan_allowance(paths, &rows, &[]).unwrap();
    assert_eq!(plan, 77_824);
    let exact = POST_REAP_CONTROL_BYTES + plan;
    let released = METADATA_COLLECTION_BYTES.checked_sub(exact).unwrap();
    assert_eq!(spawn::SPAWN_ACTION_BYTES, 4_096);
    let shortage = spawn::SPAWN_ACTION_BYTES - OLD_HEADROOM;
    assert!(released >= shortage);
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(LIMIT, CONTROL_FDS + BINDS, mode.temporary_backing())
            .unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot();
    let mut control = bank
        .reserve_process_temporary(METADATA_COLLECTION_BYTES, CONTROL_FDS, mode)
        .unwrap();
    // Model the live pins' separate credits, which the plan shrink cannot use.
    let pins = bank.reserve(BINDS * spawn::MIRROR_PIN_BYTES, BINDS, 0).unwrap();
    let held = bank
        .reserve(LIMIT - bank.snapshot().retained_bytes - OLD_HEADROOM, 0, 0)
        .unwrap();
    let spawn = || bank.reserve(spawn::SPAWN_ACTION_BYTES, 0, 0);
    assert!(matches!(
        spawn(),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used: 536_867_910,
            requested: 4_096,
            limit: 536_870_912,
        })
    ));
    fund_metadata_plan(&bank, &mut control, plan, POST_REAP_CONTROL_BYTES).unwrap();
    assert_eq!(control.bytes.charged_bytes(), exact);
    let funded = bank.snapshot();
    assert_eq!(funded.retained_bytes, LIMIT - OLD_HEADROOM - released);
    assert_eq!(funded.native_fds, CONTROL_FDS + BINDS);
    assert_eq!(funded.backing_bytes, mode.temporary_backing());

    let exact_pressure = bank.reserve(released - shortage, 0, 0).unwrap();
    let one = bank.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        spawn(),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used,
            requested: 4_096,
            limit,
        }) if used + 4_096 == limit + 1
    ));
    drop(one);
    let scratch = spawn().unwrap();
    assert_eq!(bank.snapshot().retained_bytes, LIMIT);
    drop((scratch, exact_pressure, pins, control, held));
    let retired = bank.snapshot();
    assert_eq!(retired.retained_bytes, baseline.retained_bytes);
    assert_eq!(retired.native_fds, baseline.native_fds);
    assert_eq!(retired.backing_bytes, baseline.backing_bytes);
}

#[test]
fn ordinary_process_quote_fits_at_exact_headroom_and_precharges_all_banks() {
    const BYTES: usize = 16 * 1024 * 1024;
    let mode = RunMode::ContinueExecute;
    let allowance = plan_allowance(80 * 1024, 24, 56, 3, 2048, 16).unwrap();
    assert!(allowance >= capture::payload_readback_allowance().unwrap());
    let requested = POST_REAP_CONTROL_BYTES + allowance;
    assert!(requested < 4 * 1024 * 1024);
    assert!(requested < control_bytes(mode));
    let expanded = plan_allowance(1024 * 1024, 8192, 8192, 3, 2 * 1024 * 1024, 16).unwrap();
    assert!(expanded > allowance);
    let full = plan_allowance(wire::MAX_PLAN, 8192, 8192, 128, 2 * 1024 * 1024, 16).unwrap();
    assert!(full > expanded);
    assert!(full <= wire::PLAN_RETAINED_BYTES);

    let backing = mode.temporary_backing();
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(BYTES, CONTROL_FDS, backing).unwrap(),
    )
    .unwrap();
    let baseline = resources.snapshot();
    let held = resources
        .reserve(BYTES - baseline.retained_bytes - requested, 0, 0)
        .unwrap();
    let admitted = resources
        .reserve_process_temporary(requested, CONTROL_FDS, mode)
        .unwrap();
    assert_eq!(resources.snapshot().retained_bytes, BYTES);
    assert_eq!(resources.snapshot().native_fds, CONTROL_FDS);
    assert_eq!(resources.snapshot().backing_bytes, backing);
    drop(admitted);

    let extra = resources.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        resources.reserve_process_temporary(requested, CONTROL_FDS, mode),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used,
            requested: refused,
            limit,
        }) if used == (BYTES - requested + 1) as u64 && refused == requested as u64 && limit == BYTES as u64
    ));
    assert_eq!(resources.snapshot().native_fds, baseline.native_fds);
    assert_eq!(resources.snapshot().backing_bytes, baseline.backing_bytes);
    drop((extra, held));
    assert_eq!(resources.snapshot().retained_bytes, baseline.retained_bytes);
}

#[test]
fn archive_pack_control_fits_exact_retained_headroom_below_payload_allowance() {
    const BYTES: usize = 16 * 1024 * 1024;
    let mode = RunMode::PackArchiveReadGroup;
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(
            BYTES,
            CONTROL_FDS,
            RunMode::FirstExecute.temporary_backing(),
        )
        .unwrap(),
    )
    .unwrap();
    let initial = bank.snapshot().retained_bytes;
    let packing = control_bytes(mode);
    let full = control_bytes(RunMode::FirstExecute);
    assert!(packing < full);
    let held = bank.reserve(BYTES - initial - packing, 0, 0).unwrap();
    let pack = bank
        .reserve_process_temporary(packing, CONTROL_FDS, mode)
        .unwrap();
    assert_eq!(bank.snapshot().retained_bytes, BYTES);
    assert_eq!(bank.snapshot().backing_bytes, mode.temporary_backing());
    drop(pack);
    let one = bank.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        bank.reserve_process_temporary(packing, CONTROL_FDS, mode),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if used == (BYTES - packing + 1) as u64
            && requested == packing as u64 && limit == BYTES as u64
    ));
    drop((one, held));
    assert_eq!(bank.snapshot().retained_bytes, initial);
}

#[test]
fn selected_hello_binds_the_request_mode_and_kernel_image() {
    let selected = RunMode::ExecuteSelectedWorkspace;
    let mut plan = RunPlan {
        mode: selected,
        display: c"/__slug_repositories__/example".into(),
        workspace: c"/workspace".into(),
        cwd: c"/__slug_repositories__/example".into(),
        argv: Vec::new(),
        env: Vec::new(),
        mirrors: Vec::new(),
        views: Vec::new(),
        selected_overlays: Vec::new(),
        selected_interpreters: Vec::new(),
        nonce: [17; 16],
        index: 1,
        timeout_millis: 1_000,
    };
    let pid = unsafe { libc::getpid() };
    let pidfd = || {
        let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
        assert!(raw >= 0, "{}", io::Error::last_os_error());
        unsafe { File::from_raw_fd(raw) }
    };
    let raw = unsafe { libc::open(c"/proc/self/exe".as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    assert!(raw >= 0, "{}", io::Error::last_os_error());
    let image = unsafe { File::from_raw_fd(raw) };
    let exact = spawn::stat(image.as_fd()).unwrap();
    let image_right = || image.try_clone().unwrap();
    let selected_rights = || vec![pidfd(), image_right()];

    let mut hello = Frame::new(Kind::Hello, plan.nonce, plan.index);
    hello.words = plan.hello_words();
    assert_eq!(plan.hello_ack_words(false, false).unwrap(), hello.words);
    assert!(plan.hello_ack_words(true, false).is_err());
    let mut qualified_words = hello.words;
    qualified_words[2] = 1;
    assert_eq!(plan.hello_ack_words(false, true).unwrap(), qualified_words);
    assert!(plan.hello_ack_words(true, true).is_err());

    let (owner, helper) = spawn::socket().unwrap();
    wire::send(helper.as_fd(), &hello, &[pidfd().as_fd(), image.as_fd()]).unwrap();
    let (received, rights) = wire::receive(owner.as_fd()).unwrap();
    let mut accepted = lifecycle::Lifecycle::new(pid);
    accepted
        .accept_hello(&plan, received, rights, Some(&exact))
        .unwrap();
    assert!(
        accepted
            .accept_hello(&plan, hello, selected_rights(), Some(&exact))
            .is_err(),
        "a second Hello cannot acquire PID1 again",
    );

    let mut wrong_image = spawn::stat(image.as_fd()).unwrap();
    wrong_image.st_ino ^= 1;
    let mut invalid_image = lifecycle::Lifecycle::new(pid);
    assert!(
        invalid_image
            .accept_hello(&plan, hello, selected_rights(), Some(&wrong_image))
            .is_err(),
        "an image with the same frame and a different inode is foreign",
    );
    assert!(
        invalid_image
            .accept_hello(&plan, hello, selected_rights(), Some(&exact))
            .is_err(),
        "an acquired PID1 remains owned for cleanup after a refused image",
    );
    let mut invalid_pidfd = lifecycle::Lifecycle::new(pid);
    assert!(
        invalid_pidfd
            .accept_hello(
                &plan,
                hello,
                vec![image_right(), image_right()],
                Some(&exact),
            )
            .is_err(),
        "the correct image does not substitute for the PID1 pidfd",
    );
    invalid_pidfd
        .accept_hello(&plan, hello, selected_rights(), Some(&exact))
        .unwrap();

    for foreign in [
        Frame {
            nonce: [18; 16],
            ..hello
        },
        Frame { index: 2, ..hello },
        Frame {
            words: [0; 8],
            ..hello
        },
    ] {
        assert!(
            lifecycle::Lifecycle::new(pid)
                .accept_hello(&plan, foreign, selected_rights(), Some(&exact))
                .is_err(),
        );
    }
    plan.mode = RunMode::ExecuteSelectedLayeredWorkspace;
    assert!(
        lifecycle::Lifecycle::new(pid)
            .accept_hello(&plan, hello, selected_rights(), Some(&exact))
            .is_err(),
    );
    for mode in [RunMode::FirstExecute, RunMode::AttachSelectedWorkspace] {
        plan.mode = mode;
        assert_eq!(plan.hello_ack_words(false, false).unwrap(), [0; 8]);
        assert!(plan.hello_ack_words(false, true).is_err());
        let ordinary = Frame::new(Kind::Hello, plan.nonce, plan.index);
        let mut lifecycle = lifecycle::Lifecycle::new(pid);
        assert!(
            lifecycle
                .accept_hello(&plan, hello, vec![pidfd()], None)
                .is_err(),
        );
        assert!(
            lifecycle
                .accept_hello(&plan, ordinary, selected_rights(), None)
                .is_err(),
        );
        lifecycle
            .accept_hello(&plan, ordinary, vec![pidfd()], None)
            .unwrap();
    }
    plan.mode = RunMode::FinalizeArchive;
    assert_eq!(
        plan.hello_ack_words(true, false).unwrap(),
        [1, 0, 0, 0, 0, 0, 0, 0]
    );
}

#[test]
fn selected_helper_completion_requires_authenticated_exact_execs() {
    let selected = RunMode::ExecuteSelectedWorkspace;
    let ordinary = RunMode::FirstExecute;
    let mut done = Frame::new(Kind::SelectedDone, [17; 16], 1);
    let mut grants = selected_broker::SelectedDescendantGrants::default();
    grants.record(SelectedToolRole::Cargo).unwrap();
    grants.record(SelectedToolRole::Rustc).unwrap();
    assert!(grants.record(SelectedToolRole::Generator).is_err());
    done.words = [42 << 8, 1, 3, 20, 0, 0, 0, 0];

    let (parent, helper) = spawn::socket().unwrap();
    wire::send(helper.as_fd(), &done, &[]).unwrap();
    let ControlRead::Frame(actual, rights) =
        receive_control(parent.as_fd(), Phase::Running).unwrap()
    else {
        panic!("missing selected completion");
    };
    assert_eq!(actual, done);
    assert!(rights.is_empty());
    assert_eq!(
        ProcessCompletion::receive(selected, actual, Some(grants))
            .unwrap()
            .reaped_code(selected)
            .unwrap(),
        42
    );
    assert!(ProcessCompletion::receive(selected, actual, None).is_err());
    assert!(ProcessCompletion::receive(ordinary, actual, Some(grants)).is_err());
    let mut fallback = Frame::new(Kind::Done, done.nonce, done.index);
    fallback.words[1] = 1;
    assert!(ProcessCompletion::receive(selected, fallback, Some(grants)).is_err());
    assert!(ProcessCompletion::receive(ordinary, fallback, Some(grants)).is_err());
    assert!(ProcessCompletion::receive(ordinary, fallback, None).is_ok());
    for words in [
        [9, 1, 3, 20, 0, 0, 0, 0],
        [0, 0, 3, 20, 0, 0, 0, 0],
        [0, 1, 0, 20, 0, 0, 0, 0],
        [0, 1, 3, 7, 0, 0, 0, 0],
        [0, 1, 3, u64::MAX, 0, 0, 0, 0],
        [0, 1, 3, 20, 0, 0, 0, 1],
    ] {
        done.words = words;
        assert!(ProcessCompletion::receive(selected, done, Some(grants)).is_err());
    }
    for execs in [2, 4] {
        done.words = [0, 1, execs, 20, 0, 0, 0, 0];
        assert!(
            ProcessCompletion::receive(selected, done, Some(grants))
                .unwrap()
                .reaped_code(selected)
                .is_err()
        );
    }

    let bytes = [0; 1];
    wire::send_body(helper.as_fd(), &actual, &[], &bytes).unwrap();
    assert!(receive_control(parent.as_fd(), Phase::Running).is_err());
    drop(helper);
    assert!(receive_control(parent.as_fd(), Phase::Running).is_err());
    assert!(matches!(
        receive_control(parent.as_fd(), Phase::Done).unwrap(),
        ControlRead::Closed
    ));
}

#[test]
fn only_actual_normal_wait_status_with_echild_can_complete() {
    for code in [0, 1, 42, 127, 128, 255] {
        assert_eq!(
            normal_status([code << 8, 1, 0, 0, 0, 0, 0, 0]).unwrap(),
            code as i32
        );
    }
    for raw in [9, 15, 0x7f, 0x137f, 0xffff, 0x10000, u64::MAX] {
        assert!(normal_status([raw, 1, 0, 0, 0, 0, 0, 0]).is_err());
    }
    assert!(normal_status([0; 8]).is_err());
    assert!(normal_status([0, 1, 1, 0, 0, 0, 0, 0]).is_err());
}
#[test]
fn unavailable_closefrom_has_no_unguarded_spawn_fallback() {
    assert_eq!(
        spawn::closefrom_with(|_| std::ptr::null_mut())
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::Unsupported
    );
}

#[test]
fn borrowed_plan_forecast_checks_exact_cap_plus_one_and_overflow() {
    // Length arithmetic operates on borrowed input lengths; no huge CString or
    // encoded allocation is needed to refuse an oversized semantic request.
    let mut exact = PlanForecast::new(wire::MAX_PLAN);
    exact.item(wire::MAX_PLAN - 58 - 4).unwrap();
    assert_eq!(exact.bytes, wire::MAX_PLAN);
    assert!(matches!(exact.raw(1), Err(PhysicalRootError::Resource)));
    let mut plus_one = PlanForecast::new(wire::MAX_PLAN);
    assert!(matches!(
        plus_one.item(wire::MAX_PLAN - 58 - 3),
        Err(PhysicalRootError::Resource)
    ));
    let mut overflow = PlanForecast::new(wire::MAX_PLAN);
    assert!(matches!(
        overflow.item(usize::MAX),
        Err(PhysicalRootError::Resource)
    ));
    // Mirror scalar bytes are raw24, not a length-prefixed item.
    let mut mirror = PlanForecast::new(wire::MAX_PLAN);
    mirror.item(3).unwrap();
    mirror.raw(24).unwrap();
    mirror.item(7).unwrap();
    assert_eq!(mirror.bytes, 58 + 4 + 3 + 24 + 4 + 7);
    let mut view = PlanForecast::new(wire::MAX_PLAN);
    view.item(9).unwrap();
    view.raw(32).unwrap();
    assert_eq!(view.bytes, 58 + 4 + 9 + 32);
}

#[test]
fn private_monitor_status_requires_actual_terminal_record_not_ordinary_exit() {
    let completed = b"{\"child-pid\":123,\"pid-namespace\":456}\n{\"exit-code\":2}\n";
    assert!(lifecycle::monitor_reaped_status(completed, 2 << 8));
    assert!(!lifecycle::monitor_reaped_status(completed, 1 << 8));
    assert!(!lifecycle::monitor_reaped_status(completed, 9));
    for missing in [
        b"".as_slice(),
        b"{\"child-pid\":123}\n",
        b"{\"exit-code\":2}\n",
        b"{\"child-pid\":0}\n{\"exit-code\":2}\n",
        b"{\"child-pid\":123}\n{\"exit-code\":2,\"extra\":0}\n",
        b"{\"child-pid\":123}\n{\"exit-code\":2}\n{}\n",
    ] {
        assert!(!lifecycle::monitor_reaped_status(missing, 2 << 8));
    }
}

#[test]
fn monitor_record_parser_rejects_duplicates_escapes_and_unknown_fields() {
    for first in [
        "{\"child-pid\":123,\"child-pid\":123}",
        "{\"child-pid\":123,\"unknown-namespace\":456}",
        "{\"child-pid\":123,\"pid-namespace\":456,\"pid-namespace\":456}",
        "{\"child-pid\":1e2}",
        "{\"child-pid\":0123}",
        "{\"child-pid\":-123}",
        "{\"child-pid\":123,}",
        "{\"child\\u002dpid\":123}",
    ] {
        let status = format!("{first}\n{{\"exit-code\":2}}\n");
        assert!(!lifecycle::monitor_reaped_status(status.as_bytes(), 2 << 8));
    }
    assert!(!lifecycle::monitor_reaped_status(
        b"{\"child-pid\":123}\n{\"exit-code\":2}",
        2 << 8
    ));
    assert!(!lifecycle::monitor_reaped_status(
        b"{\"child-pid\":123}\n{\"exit-code\":2,\"exit-code\":2}\n",
        2 << 8
    ));
}

// The generic body is type-checked without invoking run or creating a child.
// This guards the future's Core/RPC handoff contract for every closed launch.
#[allow(dead_code)]
fn run_future_is_send_for_every_launch<L: ProcessLaunch>(launch: L, platform: ProcessPlatform) {
    fn require_send<T: Send>(_: T) {}
    require_send(run(launch, platform, &|| true));
}
