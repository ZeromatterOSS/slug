//! Ordinary directory fixtures test only the borrowed sampler kernel. They do
//! not pass physical-root admission or activate a Host-path production route.
use std::cell::Cell;
use std::fs;
use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;

use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;

use super::super::native_tests::reservation;
use super::super::tests::scope;
use super::*;

#[path = "cross_path_tests.rs"]
mod cross_path_tests;

#[path = "framed_stream_tests.rs"]
mod framed_stream_tests;

#[path = "observed_comparison_tests.rs"]
mod observed_comparison_tests;

fn resources() -> Arc<RepositoryRootResources> {
    RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(256 * 1024 * 1024, 16, 4 * ARCHIVE_BYTES).unwrap(),
    )
    .unwrap()
}
fn root_entry() -> RepositoryWorkspaceEntry {
    RepositoryWorkspaceEntry::new("".into(), 0o755, RepositoryWorkspaceNode::Directory).unwrap()
}
fn file_entry(path: &str, body: &[u8]) -> RepositoryWorkspaceEntry {
    RepositoryWorkspaceEntry::new(
        path.into(),
        0o644,
        RepositoryWorkspaceNode::File(Arc::<[u8]>::from(body).into()),
    )
    .unwrap()
}
fn archive() -> RepositoryWorkspaceOperation {
    // Immutable fixture certificate only; no archive execution is claimed.
    RepositoryWorkspaceOperation::Archive(
        GeneratedRepositoryArchiveEffect::new(
            Arc::from(["https://example.invalid/snapshot-fixture.tar.gz".into()]),
            Some([0; 32]),
            "".into(),
            GeneratedRepositoryArchiveFormat::TarGz,
            "snapshot-fixture".into(),
            "".into(),
        )
        .unwrap(),
    )
}
fn incompressible(length: usize, seed: u64) -> Vec<u8> {
    let mut state = seed;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}
fn prior(
    selected: Arc<RepositoryWorkspaceReservation>,
    entries: Vec<RepositoryWorkspaceEntry>,
) -> RepositoryWorkspaceTranscript {
    let initial = RepositoryWorkspaceTranscript::new(selected, 0o755).unwrap();
    initial
        .complete(
            initial.request(archive()).unwrap(),
            RepositoryWorkspaceResult::Archive([0; 32]),
            RepositoryWorkspaceMode::Archive,
            entries,
        )
        .unwrap()
}
fn body<'a>(entries: &'a [RepositoryWorkspaceEntry], path: &str) -> &'a RepositoryWorkspaceBody {
    match entries.iter().find(|e| e.path() == path).unwrap().node() {
        RepositoryWorkspaceNode::File(body) => body,
        _ => panic!(),
    }
}
fn sample<'a>(
    io: &RootIo<'_>,
    selected: &RepositoryWorkspaceReservation,
    mode: RepositoryWorkspaceMode,
    prior: &'a RepositoryWorkspaceState,
    bank: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<CapturedWorkspaceSnapshot<'a>, PhysicalRootError> {
    let _scratch = bank.reserve(IO_SCRATCH, 3, 0)?;
    capture_at(
        io,
        selected,
        mode,
        prior,
        bank,
        scope,
        active,
        Limits::for_mode(mode),
    )
}
fn prepare(root: &Path) {
    fs::set_permissions(root, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[test]
fn capture_phase_retires_pairwise_decoder_credit_before_snapshot_row_growth() {
    use std::mem::MaybeUninit;

    use super::super::view_comparison::ViewComparison;

    const LIMIT: usize = 512 * 1024 * 1024;
    const OBSERVED_USED: usize = 536_869_104;
    let row_request = 32 * std::mem::size_of::<Row>() + 64;
    assert_eq!(row_request, 4_160);
    let shortage = OBSERVED_USED + row_request - LIMIT;
    assert_eq!(shortage, 2_352);

    let scope = scope();
    let bank =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(LIMIT, 3, 1).unwrap())
            .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let mut workspace = CommandComparisonWorkspace::new(&bank).unwrap();
    let decoder = RepositoryWorkspaceBody::decode_scratch_bytes();
    let pairwise = 2 * decoder;
    let fixed = IO_SCRATCH;
    let seed_rows = || {
        let mut rows = Vec::new();
        let mut credit = bank.reserve(0, 0, 0).unwrap();
        while rows.len() != 16 {
            grow(&mut credit, &mut rows, 32).unwrap();
            rows.push(MaybeUninit::<Row>::uninit());
        }
        (rows, credit)
    };
    let expected = |result, expected_used| {
        assert!(matches!(
            result,
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes,
                used,
                requested,
                limit,
            }) if (used, requested, limit) == (expected_used as u64, row_request as u64, LIMIT as u64)
        ));
    };

    {
        let (mut rows, mut credit) = seed_rows();
        let fixed_guard = admit_capture_working(&bank, &scope).unwrap();
        assert_eq!(bank.snapshot().native_fds, 3);
        let base = bank.snapshot().retained_bytes; // Includes the bare capture's full quote.
        let observed_pressure = OBSERVED_USED - base;
        let mut pressure = bank.reserve(observed_pressure, 0, 0).unwrap();
        expected(grow(&mut credit, &mut rows, 32), OBSERVED_USED);

        pressure
            .shrink_retained_to(observed_pressure - shortage + 1)
            .unwrap();
        expected(grow(&mut credit, &mut rows, 32), LIMIT - row_request + 1);
        pressure
            .shrink_retained_to(observed_pressure - shortage)
            .unwrap();
        grow(&mut credit, &mut rows, 32).unwrap();
        assert_eq!(bank.snapshot().peak_retained_bytes, LIMIT);
        drop((rows, credit, fixed_guard, pressure));
    }
    assert_eq!(bank.snapshot().retained_bytes, baseline + pairwise);

    let (mut rows, mut credit) = seed_rows();
    let observed_pressure = OBSERVED_USED - bank.snapshot().retained_bytes - fixed;
    let pressure = bank.reserve(observed_pressure, 0, 0).unwrap();
    let phase = workspace.physical_phase(&bank).unwrap();
    let fixed_guard = admit_capture_working(&bank, &scope).unwrap();
    assert_eq!(bank.snapshot().retained_bytes, OBSERVED_USED - pairwise);
    grow(&mut credit, &mut rows, 32).unwrap();
    let retained = bank
        .reserve(std::mem::size_of::<RepositoryWorkspaceEntry>() + 64, 0, 0)
        .unwrap();
    // Keep independently covered snapshot storage live through rearm.
    drop((rows, credit, fixed_guard));
    let before_rearm = bank.snapshot().retained_bytes;
    assert_eq!(bank.snapshot().native_fds, 0);
    phase.finish().unwrap();
    assert_eq!(bank.snapshot().retained_bytes, before_rearm + pairwise);
    drop(ViewComparison::with_command_workspace(&bank, &scope, &|| true, &mut workspace).unwrap());
    drop((retained, pressure, workspace));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn table_growth_admits_both_allocations_and_retires_only_the_previous_table() {
    let other = 41;
    let old_table = 4 * std::mem::size_of::<u64>() + 64;
    let new_table = 8 * std::mem::size_of::<u64>() + 64;
    let control = arc_bytes::<RepositoryRootResources>().unwrap() + 64;
    for shortage in [0, 1] {
        let limit = control + other + old_table + new_table - shortage;
        let bank =
            RepositoryRootResources::new(RepositoryRootResourceLimits::new(limit, 1, 1).unwrap())
                .unwrap();
        let mut credit = bank.reserve(other, 0, 0).unwrap();
        let mut rows = Vec::<u64>::new();
        grow(&mut credit, &mut rows, 8).unwrap();
        rows.extend([1, 2, 3, 4]);
        let grown = grow(&mut credit, &mut rows, 8);
        if shortage == 0 {
            grown.unwrap();
            assert_eq!(rows.capacity(), 8);
            assert_eq!(credit.bytes.charged_bytes(), other + new_table);
            assert_eq!(bank.snapshot().peak_retained_bytes, limit);
        } else {
            assert!(matches!(
                grown,
                Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes,
                    ..
                })
            ));
            assert_eq!(rows.capacity(), 4);
            assert_eq!(credit.bytes.charged_bytes(), other + old_table);
        }
        assert_eq!(rows, [1, 2, 3, 4]);
        drop(rows);
        drop(credit);
        assert_eq!(bank.snapshot().retained_bytes, control);
    }
}

#[test]
fn completed_snapshot_transfers_shared_history_only_after_validation() {
    let selected = reservation(Path::new("/absent/history-root"), 200);
    let mut entries = vec![root_entry()];
    for index in 0..256 {
        entries.push(file_entry(&format!("file-{index:03}"), b"old"));
    }
    let transcript = prior(selected, entries);
    let scope = scope();
    let bank = resources();
    let header = std::mem::size_of::<CreditedWorkspaceTranscript>();
    let mut previous = bank
        .reserve(transcript.retained_storage_bytes().unwrap() + header, 0, 0)
        .unwrap();
    let original = previous.bytes.charged_bytes();
    let reused = transcript.shared_completion_history_bytes().unwrap();
    let request = transcript
        .request(RepositoryWorkspaceOperation::Exists("file-000".into()))
        .unwrap();
    let result = RepositoryWorkspaceResult::Exists(true);
    let entries = transcript.current().entries();
    let (storage, scratch) = transcript
        .completion_storage_parts(&request, &result, RepositoryWorkspaceMode::Archive, entries)
        .unwrap();
    let successor = storage.total_bytes().unwrap() + header;
    let capture = || {
        let credit = bank.reserve(1024 * 1024, 0, 0).unwrap();
        CapturedWorkspaceSnapshot {
            entries: entries.to_vec(),
            mode: RepositoryWorkspaceMode::Archive,
            prior: transcript.current(),
            resources: bank.clone(),
            scope: scope.clone(),
            body_candidates: None,
            credit,
        }
    };
    let mut workspace = CommandComparisonWorkspace::new(&bank).unwrap();
    let foreign = resources();
    let mut foreign_workspace = CommandComparisonWorkspace::new(&foreign).unwrap();
    let foreign_reserved = foreign.snapshot().retained_bytes;
    let provisional = capture();
    let working = 2 * RepositoryWorkspaceBody::decode_scratch_bytes();
    let incremental = successor - reused;
    let control = std::mem::size_of::<CapturedWorkspaceSnapshot>();
    let captured = provisional.credit.bytes.charged_bytes();
    let bridge = working.min(captured - control).min(incremental);
    assert!(bridge > 0);
    let room = scratch.max(incremental - bridge);
    assert!(room < working);
    let limit = 256 * 1024 * 1024;
    let fill = bank
        .reserve(limit - bank.snapshot().retained_bytes - room, 0, 0)
        .unwrap();
    let owned_refusal = provisional.complete_with_previous_credit(
        &transcript,
        request.clone(),
        result.clone(),
        None,
        &|| true,
        Some(&mut previous),
        None,
        |_| panic!("validation must follow decoder admission"),
    );
    assert!(matches!(
        owned_refusal,
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if used + room as u64 == limit && requested == working as u64
    ));
    let foreign_refusal = capture().complete_with_previous_credit(
        &transcript,
        request.clone(),
        result.clone(),
        None,
        &|| true,
        Some(&mut previous),
        Some(&mut foreign_workspace),
        |_| panic!("foreign workspace must not reach validation"),
    );
    assert!(matches!(foreign_refusal, Err(PhysicalRootError::Reservation)));
    assert_eq!(foreign.snapshot().retained_bytes, foreign_reserved);

    let one_short = bank.reserve(1, 0, 0).unwrap();
    let refusal = capture().complete_with_previous_credit(
        &transcript,
        request.clone(),
        result.clone(),
        None,
        &|| true,
        Some(&mut previous),
        Some(&mut workspace),
        |_| panic!("validation must follow both admissions"),
    );
    assert!(matches!(
        refusal,
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if used + requested == limit + 1
    ));
    drop(one_short);
    assert_eq!(previous.bytes.charged_bytes(), original);

    let failure = capture().complete_with_previous_credit(
        &transcript,
        request.clone(),
        result.clone(),
        None,
        &|| true,
        Some(&mut previous),
        Some(&mut workspace),
        |_| {
            assert_eq!(bank.snapshot().peak_retained_bytes, limit);
            assert_eq!(
                bank.snapshot().retained_bytes,
                limit - room + incremental + control - captured,
            );
            Err(PhysicalRootError::Reservation)
        },
    );
    assert!(matches!(failure, Err(PhysicalRootError::Reservation)));
    assert_eq!(previous.bytes.charged_bytes(), original);

    let next = capture()
        .complete_with_previous_credit(
            &transcript,
            request,
            result,
            None,
            &|| true,
            Some(&mut previous),
            Some(&mut workspace),
            |_| Ok(()),
        )
        .unwrap();
    assert!(transcript.shares_completed_history(next.transcript()));
    assert_eq!(next.credit.bytes.charged_bytes(), successor);
    assert_eq!(previous.bytes.charged_bytes(), original - reused);
    drop((fill, previous, next));
    let workspace_only = bank.snapshot().retained_bytes;
    drop(workspace);
    assert_eq!(bank.snapshot().retained_bytes, workspace_only - working);
}

#[test]
fn parked_delete_completion_admits_exact_inline_decoder_quote() {
    const LIMIT: usize = 256 * 1024 * 1024;
    const OBSERVED_USED: usize = 536_290_338;
    const OBSERVED_LIMIT: usize = 512 * 1024 * 1024;
    let inline = RepositoryWorkspaceBody::inline_comparison_scratch_bytes();
    let old_pair = 2 * RepositoryWorkspaceBody::decode_scratch_bytes();
    assert_eq!(inline, 139_264);
    assert_eq!(OBSERVED_USED + old_pair - OBSERVED_LIMIT, 2_114);
    assert!(inline < OBSERVED_LIMIT - OBSERVED_USED);

    let fixture = tempfile::tempdir().unwrap();
    prepare(fixture.path());
    let kept = [b'k'; 4097];
    let kept_path = fixture.path().join("kept");
    fs::write(&kept_path, kept).unwrap();
    fs::set_permissions(&kept_path, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(fixture.path().join("removed"), b"old").unwrap();
    fs::remove_file(fixture.path().join("removed")).unwrap();
    let mut packed = RepositoryWorkspaceBodyBuilder::new(kept.len()).unwrap();
    packed.append(&kept, &mut |_| Ok::<_, ()>(())).unwrap();
    let packed = packed.finish().unwrap();
    assert!(packed.raw_arc().is_none());

    let selected = reservation(fixture.path(), 238);
    let transcript = prior(
        selected.clone(),
        vec![
            root_entry(),
            RepositoryWorkspaceEntry::new(
                "kept".into(),
                0o644,
                RepositoryWorkspaceNode::File(packed.clone()),
            )
            .unwrap(),
            file_entry("removed", b"old"),
        ],
    );
    let request = transcript
        .request(RepositoryWorkspaceOperation::Delete("removed".into()))
        .unwrap();
    let result = RepositoryWorkspaceResult::Delete(true);
    let mode = RepositoryWorkspaceMode::Archive;
    let fd = File::open(fixture.path()).unwrap();
    let io = RootIo::new(&fd, io_limits(mode, &selected)).unwrap();
    let scope = scope();
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let header = std::mem::size_of::<CreditedWorkspaceTranscript>();
    let control = std::mem::size_of::<CapturedWorkspaceSnapshot>();
    let shared_history = transcript.shared_completion_history_bytes().unwrap();
    let previous_bytes = transcript.retained_storage_bytes().unwrap() + header;
    let mut previous = bank.reserve(previous_bytes, 0, 0).unwrap();
    let mut workspace = CommandComparisonWorkspace::new_parked(&bank).unwrap();
    for shortage in [1, 0] {
        let mut captured = sample(
            &io,
            &selected,
            mode,
            transcript.current(),
            &bank,
            &scope,
            &|| true,
        )
        .unwrap();
        assert!(body(captured.entries(), "kept").ptr_eq(&packed));
        let (storage, scratch) = transcript
            .completion_storage_parts(&request, &result, mode, captured.entries())
            .unwrap();
        assert_eq!(scratch, 0);
        let successor = storage.total_bytes().unwrap() + header;
        let incremental = successor - shared_history;
        assert!(incremental <= inline);
        // Prepay the complete finish overlap from capture, as a larger
        // capture naturally can, to isolate the exact decoder admission.
        let capture_extra =
            (control + incremental).saturating_sub(captured.credit.bytes.charged_bytes());
        captured.credit.grow_bytes(capture_extra).unwrap();
        let pressure = bank
            .reserve(LIMIT - bank.snapshot().retained_bytes - inline + shortage, 0, 0)
            .unwrap();
        let completed = captured.complete_with_previous_credit(
            &transcript,
            request.clone(),
            result.clone(),
            None,
            &|| true,
            Some(&mut previous),
            Some(&mut workspace),
            |_| {
                assert_eq!(shortage, 0);
                Ok(())
            },
        );
        if shortage != 0 {
            assert!(matches!(
                completed,
                Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes, used, requested, limit,
                }) if requested == inline as u64 && used + requested == limit + 1
            ));
            assert_eq!(previous.bytes.charged_bytes(), previous_bytes);
        } else {
            let completed = completed.unwrap();
            assert_eq!(bank.snapshot().peak_retained_bytes, LIMIT);
            assert_eq!(completed.credit.bytes.charged_bytes(), successor);
            assert!(transcript.shares_completed_history(completed.transcript()));
            let next = completed.transcript().current();
            assert!(next.entry("removed").is_none());
            assert!(body(next.entries(), "kept").ptr_eq(&packed));
            assert_eq!(previous.bytes.charged_bytes(), previous_bytes - shared_history);
        }
        assert!(!workspace.ready(&bank).unwrap());
        drop(pressure);
    }
    drop((previous, workspace));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn source_free_archive_snapshot_bridges_exact_retained_headroom() {
    let fixture = tempfile::tempdir().unwrap();
    prepare(fixture.path());
    let selected = reservation(fixture.path(), 237);
    let fd = File::open(fixture.path()).unwrap();
    let io = RootIo::new(&fd, io_limits(RepositoryWorkspaceMode::Archive, &selected)).unwrap();
    let transcript = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
    let archive = GeneratedRepositoryArchiveEffect::new(
        Arc::from([format!("https://example.invalid/{}.tar.gz", "a".repeat(1900)).into()]),
        Some([0; 32]),
        "".into(),
        GeneratedRepositoryArchiveFormat::TarGz,
        "snapshot-fixture".into(),
        "".into(),
    )
    .unwrap();
    let request = transcript
        .request(RepositoryWorkspaceOperation::Archive(archive))
        .unwrap();
    let result = RepositoryWorkspaceResult::Archive([0; 32]);
    let scope = scope();
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let mut workspace = CommandComparisonWorkspace::new(&bank).unwrap();
    let control = std::mem::size_of::<CapturedWorkspaceSnapshot>();
    let header = std::mem::size_of::<CreditedWorkspaceTranscript>();
    let mut previous = bank
        .reserve(transcript.retained_storage_bytes().unwrap() + header, 0, 0)
        .unwrap();
    let prior_credit = previous.bytes.charged_bytes();
    let reused = transcript.shared_completion_history_bytes().unwrap();
    for shortage in [1, 0] {
        let before = bank.snapshot().retained_bytes;
        let captured = sample(
            &io,
            &selected,
            RepositoryWorkspaceMode::Archive,
            transcript.current(),
            &bank,
            &scope,
            &|| true,
        )
        .unwrap();
        let (storage, scratch) = transcript
            .completion_storage_parts(&request, &result, captured.mode(), captured.entries())
            .unwrap();
        let full = storage.total_bytes().unwrap() + header;
        let bridge = captured.credit.bytes.charged_bytes() - control;
        let residual = full - reused - bridge;
        assert_eq!(captured.entries().len(), 1);
        assert_eq!(bridge, std::mem::size_of::<RepositoryWorkspaceEntry>() + 64);
        assert!(residual > scratch);
        let limit = 256 * 1024 * 1024;
        let fill = bank
            .reserve(
                limit + shortage - bank.snapshot().retained_bytes - residual,
                0,
                0,
            )
            .unwrap();
        let admission = captured.complete_with_previous_credit(
            &transcript,
            request.clone(),
            result.clone(),
            None,
            &|| true,
            Some(&mut previous),
            Some(&mut workspace),
            |_| {
                assert_eq!(shortage, 0, "failed preflight reached validation");
                Ok(())
            },
        );
        if shortage != 0 {
            assert!(matches!(
                admission,
                Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes, used, requested, limit: cap,
                }) if requested == residual as u64 && used + requested == cap + 1
            ));
            assert_eq!(previous.bytes.charged_bytes(), prior_credit);
        } else {
            let completed = admission.unwrap();
            assert_eq!(completed.credit.bytes.charged_bytes(), full);
            assert!(transcript.shares_completed_history(completed.transcript()));
            assert_eq!(
                completed.transcript().current().entries(),
                transcript.current().entries()
            );
            assert_eq!(previous.bytes.charged_bytes(), prior_credit - reused);
        }
        drop(fill);
        let retired_history = if shortage == 0 { reused } else { 0 };
        assert_eq!(bank.snapshot().retained_bytes, before - retired_history);
        workspace.loan(&bank).unwrap();
    }
    drop((previous, workspace));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[test]
fn archive_completion_scratch_uses_only_retired_capture_control() {
    let fixture = tempfile::tempdir().unwrap();
    prepare(fixture.path());
    for index in 0..8 {
        fs::write(fixture.path().join(format!("file-{index}")), []).unwrap();
    }
    let selected = reservation(fixture.path(), 239);
    let fd = File::open(fixture.path()).unwrap();
    let mode = RepositoryWorkspaceMode::Archive;
    let io = RootIo::new(&fd, io_limits(mode, &selected)).unwrap();
    let transcript = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
    let request = transcript.request(archive()).unwrap();
    let result = RepositoryWorkspaceResult::Archive([0; 32]);
    let scope = scope();
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;

    for shortage in [1, 0] {
        let (admission, sample) = retained_pressure_test::run(
            retained_pressure_test::Checkpoint::CompletionScratch {
                prior_room: 448 - shortage,
            },
            || {
                let captured = sample(
                    &io,
                    &selected,
                    mode,
                    transcript.current(),
                    &bank,
                    &scope,
                    &|| true,
                )
                .unwrap();
                captured.complete(&transcript, request.clone(), result.clone())
            },
        );
        let [used, requested, limit] = sample.scratch.unwrap();
        assert_eq!(requested, 1_472);
        assert_eq!(used + requested, limit + shortage);
        if shortage == 0 {
            let completed = admission.unwrap();
            assert_eq!(completed.transcript().current().entries().len(), 9);
            assert!(completed.transcript().replay(&request).unwrap().is_some());
        } else {
            assert!(matches!(
                admission,
                Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes,
                    used: failed_used, requested: failed_requested, limit: failed_limit,
                }) if (failed_used, failed_requested, failed_limit) == (used as u64, requested as u64, limit as u64)
            ));
            assert!(transcript.records().is_empty());
        }
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }
}

#[test]
fn completed_execute_snapshot_owns_both_streams_before_capture_credit_retires() {
    use slug_bzlmod_v2::HostRepositoryLabelPathValue;
    use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
    use slug_bzlmod_v2::RepositoryExecuteResult;
    use slug_bzlmod_v2::RepositoryWorkspaceArgument;
    use slug_bzlmod_v2::RepositoryWorkspaceExecute;
    use slug_bzlmod_v2::RepositoryWorkspaceReadViewManifest;

    let selected = reservation(Path::new("/absent/execute-stream-custody"), 240);
    let transcript = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
    let request = transcript
        .request(RepositoryWorkspaceOperation::Execute(
            RepositoryWorkspaceExecute::new(
                Arc::from([RepositoryWorkspaceArgument::String("fixture".into())]),
                RepositoryEnvironmentSnapshot::empty(),
                Default::default(),
                600,
                true,
                HostRepositoryLabelPathValue::new(
                    selected.display_root().clone(),
                    PathObservationNamespace::Materialization(selected.instance()),
                )
                .unwrap(),
                RepositoryWorkspaceReadViewManifest::empty(&selected),
            )
            .unwrap(),
        ))
        .unwrap();
    let make_result = |stdout, stderr| {
        RepositoryWorkspaceResult::Execute(RepositoryExecuteResult::new(7, stdout, stderr))
    };
    let scope = scope();
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let stream_bytes = body_bytes(41).unwrap() + body_bytes(67).unwrap();
    let output_credit = bank.reserve(stream_bytes, 0, 0).unwrap();
    let stdout: Arc<[u8]> = Arc::from([0x9e; 41].as_slice());
    let stderr: Arc<[u8]> = Arc::from([0xb7; 67].as_slice());
    let stdout_owner = Arc::downgrade(&stdout);
    let stderr_owner = Arc::downgrade(&stderr);
    let result = make_result(stdout, stderr);
    let entries = transcript.current().entries();
    let forecast = |result| {
        transcript
            .completion_body_covered_storage_parts(
                &request,
                result,
                RepositoryWorkspaceMode::Process,
                entries,
            )
            .unwrap()
            .0
            .owned_bytes()
    };
    let storage = forecast(&result);
    assert_eq!(
        storage - forecast(&make_result(Arc::from([]), Arc::from([]))),
        stream_bytes - 2 * body_bytes(0).unwrap(),
    );

    let header = std::mem::size_of::<CreditedWorkspaceTranscript>();
    let mut previous = bank
        .reserve(transcript.body_covered_storage_partition().unwrap().owned_bytes() + header, 0, 0)
        .unwrap();
    let captured = CapturedWorkspaceSnapshot {
        entries: entries.to_vec(),
        mode: RepositoryWorkspaceMode::Process,
        prior: transcript.current(),
        resources: bank.clone(),
        scope: scope.clone(),
        body_candidates: Some(
            NativeBodyLedger::new(&bank, &scope, &selected, &|| true)
                .unwrap()
                .candidates()
                .unwrap(),
        ),
        credit: bank.reserve(1024, 0, 0).unwrap(),
    };
    let completed = captured
        .complete_with_previous_credit(
            &transcript,
            request,
            result,
            Some(NativeReadViewDependencies::empty(&bank, 0).unwrap()),
            &|| true,
            Some(&mut previous),
            None,
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(completed.credit.bytes.charged_bytes(), storage + header);

    const LIMIT: usize = 256 * 1024 * 1024;
    let pressure = bank.reserve(LIMIT - bank.snapshot().retained_bytes, 0, 0).unwrap();
    assert!(bank.reserve(stream_bytes, 0, 0).is_err());
    drop(output_credit);
    let RepositoryWorkspaceResult::Execute(accepted) = completed.transcript().records()[0].result()
    else {
        panic!("missing accepted Execute");
    };
    assert!(Arc::ptr_eq(accepted.stdout_arc(), &stdout_owner.upgrade().unwrap()));
    assert!(Arc::ptr_eq(accepted.stderr_arc(), &stderr_owner.upgrade().unwrap()));
    assert_eq!(accepted.stdout(), &[0x9e; 41]);
    assert_eq!(accepted.stderr(), &[0xb7; 67]);
    let extra = bank.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        bank.reserve(stream_bytes, 0, 0),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if used + requested == limit + 1
    ));
    drop(extra);
    let lease_work = bank.reserve(stream_bytes, 0, 0).unwrap();
    assert_eq!(bank.snapshot().retained_bytes, LIMIT);
    drop((lease_work, pressure, completed, transcript, previous));
    assert!(stdout_owner.upgrade().is_none());
    assert!(stderr_owner.upgrade().is_none());
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn snapshot_name_construction_requires_the_full_quote_before_retiring_slack() {
    const LIMIT: usize = 256 * 1024 * 1024;
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let text = "heap-path-longer-than-inline-capacity";
    let quote = 2 * text.len() + 64;
    let mut pressure = bank.reserve(LIMIT - baseline - quote + 1, 0, 0).unwrap();
    let mut credit = bank.reserve(0, 0, 0).unwrap();
    let mut slack = 0;
    let refused = capture_name(text, &mut credit, &mut slack);
    assert!(matches!(
        refused,
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if requested == quote as u64 && used + requested == limit + 1
    ));
    assert_eq!(credit.bytes.charged_bytes(), 0);
    assert_eq!(slack, 0);

    pressure.shrink_retained_to(LIMIT - baseline - quote).unwrap();
    let name = capture_name(text, &mut credit, &mut slack).unwrap();
    assert_eq!(name.as_str(), text);
    assert!(name.is_heap_allocated());
    assert_eq!(credit.bytes.charged_bytes(), quote);
    let retained = name.capacity() + std::mem::size_of::<usize>();
    assert_eq!(slack, quote - retained);
    assert_eq!(bank.snapshot().retained_bytes, LIMIT);
    credit.shrink_retained_to(retained).unwrap();
    assert_eq!(bank.snapshot().retained_bytes, LIMIT - slack);
    drop(name);
    drop((credit, pressure));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn snapshot_samples_actual_changes_deletions_modes_links_and_reuses_only_observed_equal_body() {
    let fixture = tempfile::tempdir().unwrap();
    prepare(fixture.path());
    fs::write(fixture.path().join("changed"), b"OLD").unwrap();
    fs::write(fixture.path().join("keep"), b"same\0\xff").unwrap();
    fs::write(fixture.path().join("removed"), b"gone").unwrap();
    let selected = reservation(Path::new("/absent/snapshot-root"), 201);
    let old = prior(
        selected.clone(),
        vec![
            root_entry(),
            file_entry("changed", b"OLD"),
            file_entry("keep", b"same\0\xff"),
            file_entry("removed", b"gone"),
        ],
    );
    let same = body(old.current().entries(), "keep").clone();
    let changed = body(old.current().entries(), "changed").clone();
    fs::write(fixture.path().join("changed"), b"NEW").unwrap();
    fs::remove_file(fixture.path().join("removed")).unwrap();
    fs::set_permissions(
        fixture.path().join("keep"),
        fs::Permissions::from_mode(0o751),
    )
    .unwrap();
    fs::create_dir(fixture.path().join("newdir")).unwrap();
    fs::write(fixture.path().join("newdir/file"), b"actual").unwrap();
    let heap_dir = "heap-path-longer-than-inline-capacity";
    fs::create_dir(fixture.path().join(heap_dir)).unwrap();
    let link_target = format!("{heap_dir}/../newdir/../keep");
    symlink(&link_target, fixture.path().join("link")).unwrap();
    let fd = File::open(fixture.path()).unwrap();
    let io = RootIo::new(&fd, io_limits(RepositoryWorkspaceMode::Archive, &selected)).unwrap();
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let captured = sample(
        &io,
        &selected,
        RepositoryWorkspaceMode::Archive,
        old.current(),
        &bank,
        &scope,
        &|| true,
    )
    .unwrap();
    assert!(RepositoryWorkspaceBody::ptr_eq(
        &same,
        body(captured.entries(), "keep")
    ));
    assert!(!RepositoryWorkspaceBody::ptr_eq(
        &changed,
        body(captured.entries(), "changed")
    ));
    assert!(body(captured.entries(), "changed").equals_slice(b"NEW"));
    assert!(body(captured.entries(), "newdir/file").equals_slice(b"actual"));
    assert!(!captured.entries().iter().any(|e| e.path() == "removed"));
    assert_eq!(
        captured
            .entries()
            .iter()
            .find(|e| e.path() == "keep")
            .unwrap()
            .mode(),
        0o751
    );
    let entries = captured.entries();
    let link = entries.iter().find(|entry| entry.path() == "link").unwrap();
    assert!(matches!(link.node(), RepositoryWorkspaceNode::Link(target)
        if target.as_str() == link_target && target.is_heap_allocated()));
    assert!(CompactString::new(heap_dir).is_heap_allocated());
    assert!(!CompactString::new("keep").is_heap_allocated());
    let control = std::mem::size_of::<CapturedWorkspaceSnapshot<'_>>() + 1024;
    let word = std::mem::size_of::<usize>();
    let moved_paths = entries
        .iter()
        .filter(|entry| !entry.path().is_empty())
        .map(|entry| CompactString::new(entry.path()).capacity() + word)
        .sum::<usize>();
    let moved_nodes = entries
        .iter()
        .map(|entry| match entry.node() {
            RepositoryWorkspaceNode::File(body) => body_bytes(body.len()).unwrap(),
            RepositoryWorkspaceNode::Link(target) => target.capacity() + word,
            _ => 0,
        })
        .sum::<usize>();
    let entry_table = entries.len() * std::mem::size_of::<RepositoryWorkspaceEntry>() + 64;
    assert_eq!(
        bank.snapshot().retained_bytes - baseline,
        control + moved_paths + moved_nodes + entry_table
    );
    let completed = captured
        .complete(
            &old,
            old.request(archive()).unwrap(),
            RepositoryWorkspaceResult::Archive([0; 32]),
        )
        .unwrap();
    assert!(RepositoryWorkspaceBody::ptr_eq(
        &same,
        body(completed.transcript().current().entries(), "keep")
    ));
    assert!(bank.snapshot().retained_bytes > baseline);
    assert!(bank.snapshot().peak_retained_bytes > bank.snapshot().retained_bytes);
    drop(completed);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(scope.snapshot().decoded_bytes, 0);
}

#[test]
fn snapshot_retained_descriptor_ignores_absent_and_foreign_display_tree() {
    let fixture = tempfile::tempdir().unwrap();
    let display = fixture.path().join("display");
    let backing = fixture.path().join("backing");
    fs::create_dir(&display).unwrap();
    prepare(&display);
    fs::write(display.join("file"), b"original").unwrap();
    let fd = File::open(&display).unwrap();
    let selected = reservation(&display, 202);
    let old = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
    let io = RootIo::new(&fd, io_limits(RepositoryWorkspaceMode::Archive, &selected)).unwrap();
    fs::rename(&display, &backing).unwrap();
    let bank = resources();
    let scope = scope();
    let a = sample(
        &io,
        &selected,
        RepositoryWorkspaceMode::Archive,
        old.current(),
        &bank,
        &scope,
        &|| true,
    )
    .unwrap();
    assert!(body(a.entries(), "file").equals_slice(b"original"));
    assert!(!display.exists());
    drop(a);
    fs::create_dir(&display).unwrap();
    fs::write(display.join("file"), b"foreign").unwrap();
    let b = sample(
        &io,
        &selected,
        RepositoryWorkspaceMode::Archive,
        old.current(),
        &bank,
        &scope,
        &|| true,
    )
    .unwrap();
    assert!(body(b.entries(), "file").equals_slice(b"original"));
    assert_eq!(fs::read(display.join("file")).unwrap(), b"foreign");
}

#[test]
fn snapshot_limits_include_root_all_paths_literal_targets_and_total_bodies() {
    let fixture = tempfile::tempdir().unwrap();
    prepare(fixture.path());
    fs::write(fixture.path().join("a"), b"a").unwrap();
    fs::write(fixture.path().join("b"), b"b").unwrap();
    let selected = reservation(Path::new("/snapshot"), 203);
    let old = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
    let fd = File::open(fixture.path()).unwrap();
    let io = RootIo::new(&fd, io_limits(RepositoryWorkspaceMode::Archive, &selected)).unwrap();
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let _scratch = bank.reserve(IO_SCRATCH, 3, 0).unwrap();
    let exact = Limits {
        entries: 3,
        names: 2,
        bodies: 2,
        depth: 1,
    };
    let captured = capture_at(
        &io,
        &selected,
        RepositoryWorkspaceMode::Archive,
        old.current(),
        &bank,
        &scope,
        &|| true,
        exact,
    )
    .unwrap();
    assert_eq!(captured.entries().len(), 3);
    drop(captured);
    let scratch_baseline = bank.snapshot().retained_bytes;
    for limits in [
        Limits {
            entries: 2,
            ..exact
        },
        Limits { names: 1, ..exact },
        Limits { bodies: 1, ..exact },
        Limits { depth: 0, ..exact },
    ] {
        assert!(
            capture_at(
                &io,
                &selected,
                RepositoryWorkspaceMode::Archive,
                old.current(),
                &bank,
                &scope,
                &|| true,
                limits
            )
            .is_err()
        );
        assert_eq!(bank.snapshot().retained_bytes, scratch_baseline);
    }
    symlink("a", fixture.path().join("l")).unwrap();
    let exact_link = Limits {
        entries: 4,
        names: 4,
        ..exact
    };
    assert!(
        capture_at(
            &io,
            &selected,
            RepositoryWorkspaceMode::Archive,
            old.current(),
            &bank,
            &scope,
            &|| true,
            exact_link
        )
        .is_ok()
    );
    assert!(
        capture_at(
            &io,
            &selected,
            RepositoryWorkspaceMode::Archive,
            old.current(),
            &bank,
            &scope,
            &|| true,
            Limits {
                names: 3,
                ..exact_link
            }
        )
        .is_err()
    );
    drop(_scratch);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    assert_eq!(fs::read(fixture.path().join("a")).unwrap(), b"a");
}

#[test]
fn snapshot_process_entry_depth_and_absolute_path_limits_do_not_lower_archive_lane() {
    let fixture = tempfile::tempdir().unwrap();
    prepare(fixture.path());
    let selected = reservation(Path::new("/snapshot"), 204);
    let old = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
    let fd = File::open(fixture.path()).unwrap();
    let archive_io =
        RootIo::new(&fd, io_limits(RepositoryWorkspaceMode::Archive, &selected)).unwrap();
    let bank = resources();
    let scope = scope();
    // Real direct entries discriminate inclusion of root in the8192 bound.
    for i in 0..8191 {
        fs::write(fixture.path().join(format!("f{i:04}")), b"").unwrap();
    }
    let exact = sample(
        &archive_io,
        &selected,
        RepositoryWorkspaceMode::Process,
        old.current(),
        &bank,
        &scope,
        &|| true,
    )
    .unwrap();
    assert_eq!(exact.entries().len(), 8192);
    drop(exact);
    fs::write(fixture.path().join("plus"), b"").unwrap();
    assert!(
        sample(
            &archive_io,
            &selected,
            RepositoryWorkspaceMode::Process,
            old.current(),
            &bank,
            &scope,
            &|| true
        )
        .is_err()
    );
    assert_eq!(
        sample(
            &archive_io,
            &selected,
            RepositoryWorkspaceMode::Archive,
            old.current(),
            &bank,
            &scope,
            &|| true
        )
        .unwrap()
        .entries()
        .len(),
        8193
    );
    for entry in fs::read_dir(fixture.path()).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    let depth64 = std::iter::repeat_n("d", 64).collect::<Vec<_>>().join("/");
    fs::create_dir_all(fixture.path().join(&depth64)).unwrap();
    assert!(
        sample(
            &archive_io,
            &selected,
            RepositoryWorkspaceMode::Process,
            old.current(),
            &bank,
            &scope,
            &|| true
        )
        .is_ok()
    );
    fs::write(fixture.path().join(&depth64).join("leaf"), b"deep").unwrap();
    assert!(
        sample(
            &archive_io,
            &selected,
            RepositoryWorkspaceMode::Process,
            old.current(),
            &bank,
            &scope,
            &|| true
        )
        .is_err()
    );
    assert!(
        sample(
            &archive_io,
            &selected,
            RepositoryWorkspaceMode::Archive,
            old.current(),
            &bank,
            &scope,
            &|| true
        )
        .is_ok()
    );
    // The display spelling alone changes the absolute-path budget. No Host path
    // at either spelling is opened by this rooted kernel.
    let long = reservation(Path::new(&format!("/{}", "x".repeat(4094))), 205);
    let long_prior = RepositoryWorkspaceTranscript::new(long.clone(), 0o755).unwrap();
    assert!(
        sample(
            &archive_io,
            &long,
            RepositoryWorkspaceMode::Archive,
            long_prior.current(),
            &bank,
            &scope,
            &|| true
        )
        .is_err()
    );
}

#[test]
fn snapshot_streams_beyond_source_filebytes_cap_and_admits_size_before_allocating() {
    let fixture = tempfile::tempdir().unwrap();
    prepare(fixture.path());
    let file = fixture.path().join("large");
    fs::write(&file, vec![b'x'; 1024 * 1024 + 1]).unwrap();
    let selected = reservation(Path::new("/snapshot"), 206);
    let old = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
    let fd = File::open(fixture.path()).unwrap();
    let io = RootIo::new(&fd, io_limits(RepositoryWorkspaceMode::Archive, &selected)).unwrap();
    let bank = resources();
    let scope = scope();
    let baseline = bank.snapshot().retained_bytes;
    let captured = sample(
        &io,
        &selected,
        RepositoryWorkspaceMode::Archive,
        old.current(),
        &bank,
        &scope,
        &|| true,
    )
    .unwrap();
    assert_eq!(body(captured.entries(), "large").len(), 1024 * 1024 + 1);
    drop(captured);
    assert_eq!(scope.snapshot().decoded_bytes, 0);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    // Sparse+1 over process aggregate cap fails from metadata, before a body
    // allocation or read and without inheriting the ordinary source-object cap.
    File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_len(PROCESS_BYTES + 1)
        .unwrap();
    let before = bank.snapshot().peak_retained_bytes;
    assert!(
        sample(
            &io,
            &selected,
            RepositoryWorkspaceMode::Process,
            old.current(),
            &bank,
            &scope,
            &|| true
        )
        .is_err()
    );
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    assert!(bank.snapshot().peak_retained_bytes <= before);
}

#[test]
fn snapshot_rejects_special_hardlinked_and_escaping_literal_nodes_without_following() {
    let fixture = tempfile::tempdir().unwrap();
    prepare(fixture.path());
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret"), b"outside").unwrap();
    let selected = reservation(Path::new("/snapshot"), 207);
    let old = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
    let fd = File::open(fixture.path()).unwrap();
    let io = RootIo::new(&fd, io_limits(RepositoryWorkspaceMode::Archive, &selected)).unwrap();
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    for target in [
        "../outside",
        "/snapshot-other/secret",
        "/snapshot/../snapshot/secret",
    ] {
        symlink(target, fixture.path().join("link")).unwrap();
        assert!(
            sample(
                &io,
                &selected,
                RepositoryWorkspaceMode::Archive,
                old.current(),
                &bank,
                &scope,
                &|| true
            )
            .is_err()
        );
        fs::remove_file(fixture.path().join("link")).unwrap();
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }
    symlink("/snapshot/missing", fixture.path().join("link")).unwrap();
    assert!(
        sample(
            &io,
            &selected,
            RepositoryWorkspaceMode::Archive,
            old.current(),
            &bank,
            &scope,
            &|| true
        )
        .is_ok()
    );
    fs::remove_file(fixture.path().join("link")).unwrap();
    fs::write(fixture.path().join("file"), b"body").unwrap();
    fs::hard_link(fixture.path().join("file"), fixture.path().join("alias")).unwrap();
    assert!(
        sample(
            &io,
            &selected,
            RepositoryWorkspaceMode::Archive,
            old.current(),
            &bank,
            &scope,
            &|| true
        )
        .is_err()
    );
    fs::remove_file(fixture.path().join("alias")).unwrap();
    nix::unistd::mkfifo(&fixture.path().join("fifo"), nix::sys::stat::Mode::S_IRUSR).unwrap();
    assert!(
        sample(
            &io,
            &selected,
            RepositoryWorkspaceMode::Archive,
            old.current(),
            &bank,
            &scope,
            &|| true
        )
        .is_err()
    );
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    assert_eq!(fs::read(outside.path().join("secret")).unwrap(), b"outside");
}

#[test]
fn snapshot_cancellation_and_mutation_during_old_body_comparison_release_all_storage() {
    let fixture = tempfile::tempdir().unwrap();
    prepare(fixture.path());
    fs::write(fixture.path().join("file"), b"old").unwrap();
    let selected = reservation(Path::new("/snapshot"), 208);
    let old = prior(
        selected.clone(),
        vec![root_entry(), file_entry("file", b"old")],
    );
    let fd = File::open(fixture.path()).unwrap();
    let io = RootIo::new(&fd, io_limits(RepositoryWorkspaceMode::Archive, &selected)).unwrap();
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let canceled = scope();
    canceled.cancel();
    assert!(
        sample(
            &io,
            &selected,
            RepositoryWorkspaceMode::Archive,
            old.current(),
            &bank,
            &canceled,
            &|| true
        )
        .is_err()
    );
    let active_scope = scope();
    assert!(
        sample(
            &io,
            &selected,
            RepositoryWorkspaceMode::Archive,
            old.current(),
            &bank,
            &active_scope,
            &|| false
        )
        .is_err()
    );
    let framed = RootedFrame::from(&io.lstat(Path::new("file")).unwrap());
    let calls = Cell::new(0);
    let active = || {
        let call = calls.get();
        calls.set(call + 1);
        if call == 2 {
            fs::write(fixture.path().join("file"), b"new").unwrap();
        }
        true
    };
    let mut credit = bank.reserve(IO_SCRATCH, 3, 0).unwrap();
    assert!(
        capture_body(
            &io,
            Path::new("file"),
            &framed,
            old.current(),
            &mut credit,
            &bank,
            &active_scope,
            &active
        )
        .is_err()
    );
    drop(credit);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(fs::read(fixture.path().join("file")).unwrap(), b"new");
}

#[test]
fn snapshot_completion_rejects_foreign_owner_and_failed_protocol_without_orphaning_credit() {
    let fixture = tempfile::tempdir().unwrap();
    prepare(fixture.path());
    fs::write(fixture.path().join("file"), b"actual").unwrap();
    let selected = reservation(Path::new("/snapshot"), 209);
    let old = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
    let foreign =
        RepositoryWorkspaceTranscript::new(reservation(Path::new("/snapshot"), 210), 0o755)
            .unwrap();
    let fd = File::open(fixture.path()).unwrap();
    let io = RootIo::new(&fd, io_limits(RepositoryWorkspaceMode::Archive, &selected)).unwrap();
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let captured = sample(
        &io,
        &selected,
        RepositoryWorkspaceMode::Archive,
        old.current(),
        &bank,
        &scope,
        &|| true,
    )
    .unwrap();
    assert!(matches!(
        captured.complete(
            &foreign,
            foreign.request(archive()).unwrap(),
            RepositoryWorkspaceResult::Archive([0; 32])
        ),
        Err(PhysicalRootError::Reservation)
    ));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    let captured = sample(
        &io,
        &selected,
        RepositoryWorkspaceMode::Archive,
        old.current(),
        &bank,
        &scope,
        &|| true,
    )
    .unwrap();
    let weak = RepositoryWorkspaceBody::downgrade(body(captured.entries(), "file"));
    let request = old
        .request(RepositoryWorkspaceOperation::Exists("file".into()))
        .unwrap();
    assert!(matches!(
        captured.complete(&old, request, RepositoryWorkspaceResult::Exists(true)),
        Err(PhysicalRootError::Protocol(_))
    ));
    assert!(weak.upgrade().is_none());
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn covered_snapshot_completion_shares_one_actual_body_allocation_with_history() {
    // Borrowed ordinary RootIo kernel only, not a native backing/factory proof.
    // Two full 4MiB payload debits cannot fit this bank, but one payload plus
    // all temporary/control forecasts can. Pure fallback tests stay unchanged.
    let fixture = tempfile::tempdir().unwrap();
    prepare(fixture.path());
    let length = 4 * 1024 * 1024;
    fs::write(
        fixture.path().join("large"),
        incompressible(length, 0x123456789abcdef),
    )
    .unwrap();
    let selected = reservation(Path::new("/absent/covered-snapshot"), 229);
    let scope = scope();
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(7 * 1024 * 1024, 16, 4 * ARCHIVE_BYTES).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let ledger = NativeBodyLedger::new(&bank, &scope, &selected, &|| true).unwrap();
    let mut candidates = ledger.candidates().unwrap();
    let initial = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
    let file = File::open(fixture.path()).unwrap();
    let io = RootIo::new(
        &file,
        io_limits(RepositoryWorkspaceMode::Archive, &selected),
    )
    .unwrap();
    let scratch = bank.reserve(IO_SCRATCH, 3, 0).unwrap();
    let captured = capture_at_with_sources(
        &io,
        &selected,
        RepositoryWorkspaceMode::Archive,
        initial.current(),
        &bank,
        &scope,
        &|| true,
        Limits::for_mode(RepositoryWorkspaceMode::Archive),
        None,
        Some(&mut candidates),
        None,
        None,
    )
    .unwrap();
    let actual = body(captured.entries(), "large").clone();
    assert!(
        actual.native_storage_bytes() >= length,
        "physical-pressure premise must hold after encoding"
    );
    let weak = RepositoryWorkspaceBody::downgrade(&actual);
    let completed = captured
        .with_body_candidates(candidates)
        .complete_active(
            &initial,
            initial.request(archive()).unwrap(),
            RepositoryWorkspaceResult::Archive([0; 32]),
            None,
            &|| true,
        )
        .unwrap();
    assert!(RepositoryWorkspaceBody::ptr_eq(
        body(completed.transcript().current().entries(), "large"),
        &actual
    ));
    assert!(RepositoryWorkspaceBody::ptr_eq(
        ledger.lookup(&actual, &|| true).unwrap().unwrap().body(),
        &actual
    ));
    assert!(
        completed
            .body_ledger
            .as_ref()
            .is_some_and(|held| Arc::ptr_eq(held, &ledger))
    );
    drop((actual, completed));
    assert!(
        weak.upgrade().is_some(),
        "history ledger must retain admitted allocation"
    );
    drop((ledger, scratch));
    assert!(weak.upgrade().is_none());
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn covered_snapshot_refuses_foreign_bank_scope_or_reservation_before_control_discount() {
    // Bare RootIo sampling remains a full-credit utility seam. Attaching a
    // separately valid candidate owner cannot turn it into foreign coverage.
    for mismatch in 0..3 {
        let fixture = tempfile::tempdir().unwrap();
        prepare(fixture.path());
        fs::write(fixture.path().join("file"), b"actual sampled bytes").unwrap();
        let selected = reservation(Path::new("/absent/coverage-origin"), 230);
        let foreign_selected = reservation(Path::new("/absent/foreign-origin"), 231);
        let original_scope = scope();
        let foreign_scope = scope();
        let bank = resources();
        let foreign_bank = resources();
        let baseline = bank.snapshot().retained_bytes;
        let foreign_baseline = foreign_bank.snapshot().retained_bytes;
        let (ledger_bank, ledger_scope, ledger_reservation) = match mismatch {
            0 => (&foreign_bank, &original_scope, &selected),
            1 => (&bank, &foreign_scope, &selected),
            2 => (&bank, &original_scope, &foreign_selected),
            _ => unreachable!(),
        };
        let ledger =
            NativeBodyLedger::new(ledger_bank, ledger_scope, ledger_reservation, &|| true).unwrap();
        let candidates = ledger.candidates().unwrap();
        let initial = RepositoryWorkspaceTranscript::new(selected.clone(), 0o755).unwrap();
        let file = File::open(fixture.path()).unwrap();
        let io = RootIo::new(
            &file,
            io_limits(RepositoryWorkspaceMode::Archive, &selected),
        )
        .unwrap();
        let captured = sample(
            &io,
            &selected,
            RepositoryWorkspaceMode::Archive,
            initial.current(),
            &bank,
            &original_scope,
            &|| true,
        )
        .unwrap();
        let weak = RepositoryWorkspaceBody::downgrade(body(captured.entries(), "file"));
        let before = ledger_bank.snapshot();
        assert!(
            matches!(
                captured.with_body_candidates(candidates).complete_active(
                    &initial,
                    initial.request(archive()).unwrap(),
                    RepositoryWorkspaceResult::Archive([0; 32]),
                    None,
                    &|| true,
                ),
                Err(PhysicalRootError::Reservation)
            ),
            "foreign coverage origin {mismatch} must refuse before the body-covered forecast"
        );
        assert!(
            weak.upgrade().is_none(),
            "refusal must retire sampled raw bytes"
        );
        assert_eq!(
            ledger_bank.snapshot().peak_retained_bytes,
            before.peak_retained_bytes,
            "origin refusal must precede candidate/body/control admission"
        );
        drop(ledger);
        for (bank, expected) in [(&bank, baseline), (&foreign_bank, foreign_baseline)] {
            let final_usage = bank.snapshot();
            assert_eq!(
                (
                    final_usage.retained_bytes,
                    final_usage.native_fds,
                    final_usage.backing_bytes
                ),
                (expected, 0, 0)
            );
        }
    }
}
