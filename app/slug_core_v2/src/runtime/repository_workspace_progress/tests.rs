use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;

use slug_bzlmod_v2::HostRepositoryLabelPathValue;
use slug_workspace_v2::NormalizedAbsolutePath;
use starlark_map::small_map::SmallMap;

use super::*;
use crate::runtime::repository_physical_root::native_fixture;
use crate::runtime::repository_physical_root::native_tests::reservation;
use crate::runtime::repository_physical_root::tests::resources;
use crate::runtime::repository_physical_root::tests::scope;

#[test]
fn equal_transcripts_only_share_credit_when_their_allocations_match() {
    let reservation = reservation(Path::new("/shared-epoch-history"), 456);
    let transcript = RepositoryWorkspaceTranscript::new(reservation.clone(), 0o755).unwrap();
    let independently_owned = RepositoryWorkspaceTranscript::new(reservation, 0o755).unwrap();
    assert_eq!(transcript, independently_owned);
    assert!(!same_transcript_allocations(&transcript, &independently_owned));
    assert!(same_transcript_allocations(&transcript, &transcript.clone()));
}

pub(super) fn empty_builder(
    reservation: Arc<RepositoryWorkspaceReservation>,
    resources: Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
) -> RepositoryPhysicalRootBuilder {
    let file = native_fixture::root(RepositoryWorkspaceMode::Archive);
    // Trusted fixture preparation, before handing over the exclusive builder.
    let io = RootIo::new(
        &file,
        io_limits(RepositoryWorkspaceMode::Archive, &reservation),
    )
    .unwrap();
    let mut work = DeleteWork::default();
    for path in ["dir", "link"] {
        crate::runtime::repository_filesystem_progress::deletion::delete_at(
            &io,
            path,
            &mut work,
            &|| true,
            Some(scope),
        )
        .unwrap();
    }
    RepositoryPhysicalRootBuilder::from_quiescent_tmpfs(
        file,
        reservation,
        RepositoryWorkspaceMode::Archive,
        resources,
        scope,
        &|| true,
    )
    .unwrap()
}

pub(super) fn write(path: &str, body: &[u8]) -> RepositoryWorkspaceOperation {
    RepositoryWorkspaceOperation::File {
        path: path.into(),
        body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(body)),
        mode: 0o644,
    }
}
pub(super) fn apply(
    progress: RepositoryWorkspaceProgress,
    operation: RepositoryWorkspaceOperation,
    scope: &Arc<SourceServiceScope>,
) -> RepositoryWorkspaceProgress {
    let request = progress.transcript().request(operation).unwrap();
    progress.apply(request, scope, &|| true).unwrap()
}
pub(super) fn assert_released(resources: &RepositoryRootResources, baseline: usize, fd: i32) {
    assert_eq!(unsafe { libc::fcntl(fd, libc::F_GETFD) }, -1);
    assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EBADF));
    let now = resources.snapshot();
    assert_eq!(now.retained_bytes, baseline);
    assert_eq!(now.native_fds, 0);
    assert_eq!(now.backing_bytes, 0);
}

// Pure comparison inputs only: callers prepay codec, graph and body overlap.
// Reconstructing a transcript here confers no physical-root authority.
pub(super) fn packed_file_operation() -> RepositoryWorkspaceOperation {
    let mut builder = slug_bzlmod_v2::RepositoryWorkspaceBodyBuilder::new(1024).unwrap();
    builder
        .append(&[b'p'; 1024], &mut |_| Ok::<_, ()>(()))
        .unwrap();
    RepositoryWorkspaceOperation::File {
        path: "out".into(),
        body: builder.finish().unwrap(),
        mode: 0o644,
    }
}

pub(super) fn foreign_file_realization(
    native: &RepositoryWorkspaceTranscript,
    extra_history: bool,
) -> (
    RepositoryWorkspaceRealization,
    slug_bzlmod_v2::RepositoryWorkspaceBodyWeak,
) {
    assert_eq!(native.records().len(), 1);
    let RepositoryWorkspaceNode::File(original) = native.current().entry("out").unwrap().node()
    else {
        panic!()
    };
    assert!(original.raw_arc().is_none());
    assert!(original.native_storage_bytes() < original.len());
    let mut bytes = vec![0; original.len()];
    assert!(original.copy_into(0, &mut bytes));
    let mut builder = slug_bzlmod_v2::RepositoryWorkspaceBodyBuilder::new(bytes.len()).unwrap();
    for chunk in bytes.chunks(64 * 1024) {
        builder.append(chunk, &mut |_| Ok::<_, ()>(())).unwrap();
    }
    let body = builder.finish().unwrap();
    assert!(body.raw_arc().is_none());
    assert!(body.native_storage_bytes() < body.len());
    assert!(!body.ptr_eq(original));
    let weak = body.downgrade();
    let entries = native
        .current()
        .entries()
        .iter()
        .map(|entry| {
            slug_bzlmod_v2::RepositoryWorkspaceEntry::new(
                entry.path().into(),
                entry.mode(),
                if entry.path() == "out" {
                    RepositoryWorkspaceNode::File(body.clone())
                } else {
                    entry.node().clone()
                },
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    let initial = RepositoryWorkspaceTranscript::new(
        native.reservation().clone(),
        native.current().entries()[0].mode(),
    )
    .unwrap();
    let request = initial
        .request(RepositoryWorkspaceOperation::File {
            path: "out".into(),
            body,
            mode: 0o644,
        })
        .unwrap();
    let mut foreign = initial
        .complete(
            request,
            RepositoryWorkspaceResult::Unit,
            RepositoryWorkspaceMode::Archive,
            entries.clone(),
        )
        .unwrap();
    assert_eq!(&foreign, native);
    assert!(!Arc::ptr_eq(foreign.current(), native.current()));
    if extra_history {
        let request = foreign
            .request(RepositoryWorkspaceOperation::Exists("absent".into()))
            .unwrap();
        foreign = foreign
            .complete(
                request,
                RepositoryWorkspaceResult::Exists(false),
                RepositoryWorkspaceMode::Archive,
                entries,
            )
            .unwrap();
        assert_ne!(&foreign, native);
        assert_eq!(foreign.current().entries(), native.current().entries());
    }
    (foreign.realize(foreign.records().len()).unwrap(), weak)
}

#[test]
#[ignore = "requires the explicit trusted bwrap tmpfs/SCM_RIGHTS fixture"]
fn native_progress_closed_realization_keeps_canonical_owners_and_record_validation() {
    for extra_history in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let selected = reservation(&directory.path().join("root"), 946);
        let bank = resources();
        let baseline = bank.snapshot().retained_bytes;
        let scope = scope();
        let producer = bank.reserve(4 * 1024 * 1024, 0, 0).unwrap();
        let builder = empty_builder(selected, bank.clone(), &scope);
        let fd = builder.file.as_raw_fd();
        let progress = RepositoryWorkspaceProgress::new(builder, &scope, &|| true).unwrap();
        let progress = apply(progress, packed_file_operation(), &scope);
        let state = progress.transcript().current().clone();
        let (foreign, weak) = foreign_file_realization(progress.transcript(), extra_history);
        let identity = progress
            .transcript()
            .realize(1)
            .unwrap()
            .source_identity()
            .clone();
        assert_eq!(foreign.source_identity(), &identity);
        let result = progress.seal_realization(&foreign, &scope, &|| true, None);
        if extra_history {
            assert!(matches!(
                result,
                Err(PhysicalRootError::Protocol(
                    slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor
                ))
            ));
        } else {
            let root = result.unwrap();
            assert!(Arc::ptr_eq(root.state(), &state));
            drop(foreign);
            assert!(weak.upgrade().is_none());
            let mut actual = Vec::new();
            root.open_member("out", &scope, &|| true)
                .unwrap()
                .read_to_end(&mut actual)
                .unwrap();
            assert_eq!(actual, [b'p'; 1024]);
            drop(root);
            drop(state);
            drop(producer);
            assert_released(&bank, baseline, fd);
            continue;
        }
        drop((foreign, state));
        assert!(weak.upgrade().is_none());
        drop(producer);
        assert_released(&bank, baseline, fd);
    }
    let directory = tempfile::tempdir().unwrap();
    let selected = reservation(&directory.path().join("root"), 947);
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let builder = empty_builder(selected, bank.clone(), &scope);
    let fd = builder.file.as_raw_fd();
    let progress = RepositoryWorkspaceProgress::new(builder, &scope, &|| true).unwrap();
    let progress = apply(progress, write("out", b"one"), &scope);
    assert!(matches!(
        progress.seal(0, &scope, &|| true),
        Err(PhysicalRootError::Protocol(
            slug_bzlmod_v2::RepositoryWorkspaceError::UnusedRecords
        ))
    ));
    assert_released(&bank, baseline, fd);
}

#[test]
fn filesystem_replay_admits_comparison_only_for_independent_owners_or_old_index() {
    const LIMIT: usize = 2 * 1024 * 1024;
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(LIMIT, 1, 1).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let selected = reservation(Path::new("/absent/filesystem-replay"), 950);
    let history = |reservation, mode| {
        let initial = RepositoryWorkspaceTranscript::new(reservation, mode).unwrap();
        let prior = initial
            .request(RepositoryWorkspaceOperation::Exists("missing".into()))
            .unwrap();
        let completed = initial
            .complete(
                prior.clone(),
                RepositoryWorkspaceResult::Exists(false),
                RepositoryWorkspaceMode::Archive,
                initial.current().entries().to_vec(),
            )
            .unwrap();
        (completed, prior)
    };
    let (transcript, replay) = history(selected.clone(), 0o755);
    let (equal, _) = history(Arc::new(selected.as_ref().clone()), 0o755);
    let (different, _) = history(selected, 0o700);
    let request = |owner: &RepositoryWorkspaceTranscript| {
        owner
            .request(RepositoryWorkspaceOperation::Delete("missing".into()))
            .unwrap()
    };
    let exact = request(&transcript);
    let foreign = request(&equal);
    let invalid = request(&different);
    assert_eq!(exact, foreign);
    let compare = |request| {
        filesystem_request_already_replayed(&transcript, request, &bank, &scope, None)
    };

    let full = bank.reserve(LIMIT - baseline, 0, 0).unwrap();
    assert!(!compare(&exact).unwrap());
    assert_eq!(bank.snapshot().retained_bytes, LIMIT);
    drop(full);

    let working = 2 * RepositoryWorkspaceBody::decode_scratch_bytes();
    let pressure = bank.reserve(LIMIT - baseline - working, 0, 0).unwrap();
    let extra = bank.reserve(1, 0, 0).unwrap();
    for request in [&replay, &foreign] {
        assert!(matches!(
            compare(request),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes, used, requested, limit,
            }) if used + requested == limit + 1 && requested == working as u64
        ));
    }
    drop(extra);
    assert!(compare(&replay).unwrap());
    assert!(!compare(&foreign).unwrap());
    assert!(matches!(
        compare(&invalid),
        Err(PhysicalRootError::Protocol(
            slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor
        ))
    ));
    assert_eq!(bank.snapshot().retained_bytes, LIMIT - working);
    let mut workspace = CommandComparisonWorkspace::new(&bank).unwrap();
    assert!(
        filesystem_request_already_replayed(&transcript, &replay, &bank, &scope, Some(&mut workspace))
            .unwrap()
    );
    assert_eq!(bank.snapshot().retained_bytes, LIMIT);
    drop(workspace);
    drop(pressure);
    assert_eq!(bank.snapshot().retained_bytes, baseline);

    let mut parked = CommandComparisonWorkspace::new_parked(&bank).unwrap();
    let inline = RepositoryWorkspaceBody::inline_comparison_scratch_bytes();
    let pressure = bank.reserve(LIMIT - baseline - inline, 0, 0).unwrap();
    let extra = bank.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        filesystem_request_already_replayed(&transcript, &replay, &bank, &scope, Some(&mut parked)),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if used + requested == limit + 1 && requested == inline as u64
    ));
    drop(extra);
    assert!(
        filesystem_request_already_replayed(&transcript, &replay, &bank, &scope, Some(&mut parked))
            .unwrap()
    );
    assert_eq!(bank.snapshot().retained_bytes, LIMIT - inline);
    drop((pressure, parked));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
#[ignore = "requires the explicit trusted bwrap tmpfs/SCM_RIGHTS fixture"]
fn native_delete_releases_preflight_scratch_before_scoped_discovery() {
    use std::time::Duration;
    use std::time::Instant;

    const LIMIT: usize = 8 * 1024 * 1024;
    for (command, room) in [(true, 5_895), (false, IO_METADATA_SCRATCH - 1)] {
        let fixture = tempfile::tempdir().unwrap();
        let display = fixture.path().join("logical-root");
        let selected = reservation(&display, 949);
        let bank = resources();
        let baseline = bank.snapshot().retained_bytes;
        let deadline = Instant::now() + Duration::from_secs(10);
        let scope = SourceServiceScope::new_command(
            selected.workspace().clone(),
            deadline,
            deadline + Duration::from_secs(1),
            Default::default(),
            bank.clone(),
        )
        .unwrap();
        let builder = empty_builder(selected, bank.clone(), &scope);
        let fd = builder.file.as_raw_fd();
        let progress = RepositoryWorkspaceProgress::new(builder, &scope, &|| true).unwrap();
        let mut progress = apply(progress, write("tree/child", b"payload"), &scope);
        let survivor = if command {
            // Keep many distinct bodies in history and just one small file
            // in the captured successor after Delete.
            for value in 0..96u8 {
                progress = apply(progress, write("keep", &[value]), &scope);
            }
            let keep = progress.transcript().current().entry("keep").unwrap();
            let RepositoryWorkspaceNode::File(body) = keep.node() else {
                panic!("expected the retained canonical file");
            };
            Some(body.allocation_identity())
        } else {
            None
        };
        let mut incoming = IncomingOperation {
            request: progress
                .transcript()
                .request(RepositoryWorkspaceOperation::Delete("tree".into()))
                .unwrap(),
            candidates: progress.body_ledger().candidates().unwrap(),
        };
        // The trusted command already has the incoming transcript bodies and
        // current link authority before entering this physical operation.
        incoming.cover(&|| true).unwrap();
        progress
            .admit_link_sources(SourceLinkSet::empty(&bank, &scope, &|| true).unwrap())
            .unwrap();
        assert!(progress.transcript().is_exact_next_request(&incoming.request));
        if command {
            let transcript = progress.transcript();
            let prior = transcript.current();
            let foreign: slug_bzlmod_v2::RepositoryWorkspaceBody =
                Arc::<[u8]>::from([95u8].as_slice()).into();
            let entries = [
                prior.entries()[0].clone(),
                slug_bzlmod_v2::RepositoryWorkspaceEntry::new(
                    "keep".into(), 0o644, RepositoryWorkspaceNode::File(foreign),
                ).unwrap(),
            ];
            let (_, scratch) = transcript.completion_body_covered_storage_parts(
                &incoming.request, &RepositoryWorkspaceResult::Delete(true), prior.mode(), &entries,
            ).unwrap();
            assert!(scratch > room);
        }
        let record = progress.transcript().records().len();
        let mut workspace = command.then(|| CommandComparisonWorkspace::new(&bank).unwrap());
        let fill = bank
            .reserve(LIMIT - bank.snapshot().retained_bytes - room, 0, 0)
            .unwrap();
        let result = progress.apply_with_candidates(
            incoming.request,
            incoming.candidates,
            &scope,
            &|| true,
            None,
            None,
            workspace.as_mut(),
        );
        if let Some(workspace) = &mut workspace {
            let progress = result.unwrap();
            assert_eq!(progress.transcript().records().len(), record + 1);
            assert_eq!(progress.completion_scratch_bytes(), 0);
            assert!(matches!(
                progress.transcript().records()[record].result(),
                RepositoryWorkspaceResult::Delete(true)
            ));
            assert!(progress.transcript().current().entry("tree").is_none());
            assert!(progress.transcript().current().entry("tree/child").is_none());
            let keep = progress.transcript().current().entry("keep").unwrap();
            let RepositoryWorkspaceNode::File(body) = keep.node() else {
                panic!("expected the surviving canonical file");
            };
            assert_eq!(Some(body.allocation_identity()), survivor);
            assert!(workspace.loan(&bank).is_ok());
        } else {
            assert!(matches!(
                result,
                Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes,
                    used,
                    requested,
                    limit,
                }) if requested == IO_METADATA_SCRATCH as u64 && used + requested == limit + 1
            ));
        }
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        drop((fill, workspace, scope));
        assert_released(&bank, baseline, fd);
    }
}

#[test]
#[ignore = "requires the explicit trusted bwrap tmpfs/SCM_RIGHTS fixture"]
fn native_symlink_snapshot_releases_mutation_comparison_credit() {
    let fixture = tempfile::tempdir().unwrap();
    let display = fixture.path().join("logical-root");
    let selected = reservation(&display, 948);
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let builder = empty_builder(selected, bank.clone(), &scope);
    let fd = builder.file.as_raw_fd();
    let progress = RepositoryWorkspaceProgress::new(builder, &scope, &|| true).unwrap();
    let progress = apply(progress, write("out", b"payload"), &scope);
    let target = NormalizedAbsolutePath::new(display.join("out")).unwrap();
    let request = progress
        .transcript()
        .request(RepositoryWorkspaceOperation::Symlink {
            path: "link".into(),
            target: target.clone(),
            source: None,
        })
        .unwrap();

    let decode = RepositoryWorkspaceBody::decode_scratch_bytes();
    // Leave room for rooted capture and its small fixture, but less than
    // replay and completion's combined pair of two-decoder allowances.
    let room = 3 * decode + IO_SCRATCH + 64 * 1024;
    assert!(room < 4 * decode);
    let fill = bank
        .reserve(8 * 1024 * 1024 - bank.snapshot().retained_bytes - room, 0, 0)
        .unwrap();
    let progress = progress.apply(request.clone(), &scope, &|| true).unwrap();
    assert_eq!(progress.transcript().records().len(), 2);
    assert!(matches!(
        progress.transcript().current().entry("link").unwrap().node(),
        RepositoryWorkspaceNode::Link(literal) if Path::new(literal.as_str()) == target.as_path()
    ));
    let progress = progress.apply(request, &scope, &|| true).unwrap();
    assert_eq!(progress.transcript().records().len(), 2);

    drop(progress);
    drop(fill);
    assert_released(&bank, baseline, fd);
}

#[test]
#[ignore = "requires the explicit trusted bwrap tmpfs/SCM_RIGHTS fixture"]
fn native_file_and_template_separate_replay_and_mutation_credits() {
    const LIMIT: usize = 8 * 1024 * 1024;
    const CONTROL_FILL: usize = LIMIT / 2;
    const MODE: u16 = 0o640;

    let fixture = tempfile::tempdir().unwrap();
    let selected = reservation(&fixture.path().join("root"), 949);
    let decode = RepositoryWorkspaceBody::decode_scratch_bytes();
    let run = |template, command_workspace: bool, headroom: Option<usize>, refuse| {
        let bank = resources();
        let baseline = bank.snapshot().retained_bytes;
        let scope = scope();
        let builder = empty_builder(selected.clone(), bank.clone(), &scope);
        let fd = builder.file.as_raw_fd();
        let identity = builder.identity;
        let progress = RepositoryWorkspaceProgress::new(builder, &scope, &|| true).unwrap();
        let progress = apply(progress, packed_file_operation(), &scope);
        let entry = progress.transcript().current().entry("out").unwrap();
        let RepositoryWorkspaceNode::File(body) = entry.node() else {
            panic!("expected the authenticated packed File predecessor");
        };
        assert_eq!(entry.mode(), 0o644);
        assert!(body.raw_arc().is_none() && body.native_storage_bytes() < body.len());
        let operation = if template {
            RepositoryWorkspaceOperation::Template {
                path: "out".into(),
                mode: MODE,
                body: body.clone(),
                source: HostRepositoryLabelPathValue::new(
                    NormalizedAbsolutePath::new("/tracked/template-source").unwrap(),
                    PathObservationNamespace::Host,
                )
                .unwrap(),
                source_body: body.clone(),
                substitutions: SmallMap::new(),
            }
        } else {
            RepositoryWorkspaceOperation::File {
                path: "out".into(),
                mode: MODE,
                body: body.clone(),
            }
        };
        let body = body.downgrade();
        let request = progress.transcript().request(operation).unwrap();
        let mut workspace = command_workspace
            .then(|| CommandComparisonWorkspace::new(&bank).unwrap());

        // Make this operation, rather than predecessor construction, set the
        // peak on each fresh bank. The request reuses the already paid body.
        let settled = bank.snapshot().retained_bytes;
        let fill = bank
            .reserve(
                headroom.map_or(CONTROL_FILL, |room| LIMIT - settled - room),
                0,
                0,
            )
            .unwrap();
        let before = bank.snapshot();
        assert_eq!(before.peak_retained_bytes, before.retained_bytes);
        let result = if let Some(workspace) = &mut workspace {
            let candidates = progress.body_ledger().candidates().unwrap();
            progress.apply_with_candidates(
                request, candidates, &scope, &|| true, None, None, Some(workspace),
            )
        } else {
            progress.apply(request, &scope, &|| true)
        };
        let peak = bank.snapshot().peak_retained_bytes;
        drop(fill);
        if refuse {
            let error = result.err().expect("one byte below exact headroom");
            assert!(matches!(
                error,
                PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes,
                    used,
                    requested,
                    limit,
                } if used + requested == limit + 1 && limit == LIMIT as u64
            ));
            drop(workspace);
            assert!(body.upgrade().is_none());
            assert_released(&bank, baseline, fd);
            return 0;
        }

        let progress = result.unwrap();
        let additional = peak - before.retained_bytes;
        if let Some(workspace) = &mut workspace {
            assert!(additional < IO_SCRATCH + decode);
            workspace.loan(&bank).unwrap();
        } else {
            assert!(additional >= 2 * decode);
            assert!(additional < IO_SCRATCH + 3 * decode);
        }
        drop(workspace);
        if let Some(room) = headroom {
            assert_eq!(additional, room);
            assert_eq!(peak, LIMIT);
        }
        assert_eq!(progress.transcript().records().len(), 2);
        let entry = progress.transcript().current().entry("out").unwrap();
        assert_eq!(entry.mode(), MODE);
        assert!(matches!(
            entry.node(),
            RepositoryWorkspaceNode::File(file) if file.ptr_eq(&body.upgrade().unwrap())
        ));
        let root = progress.seal(2, &scope, &|| true).unwrap();
        assert_eq!(root.identity, identity);
        let mut bytes = Vec::new();
        root.open_member("out", &scope, &|| true)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, [b'p'; 1024]);
        drop(root);
        assert!(body.upgrade().is_none());
        assert_released(&bank, baseline, fd);
        additional
    };

    for template in [false, true] {
        for command_workspace in [false, true] {
            let headroom = run(template, command_workspace, None, false);
            run(template, command_workspace, Some(headroom), false);
            run(template, command_workspace, Some(headroom - 1), true);
        }
    }
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[test]
#[ignore = "requires the explicit trusted bwrap tmpfs/SCM_RIGHTS fixture"]
fn native_parked_file_and_template_preflight_the_actual_write_decoder() {
    use crate::runtime::dice::source_service::InstalledCommandClock;

    const LIMIT: usize = 8 << 20;
    let fixture = tempfile::tempdir().unwrap();
    let selected = reservation(&fixture.path().join("root"), 949);
    let single = RepositoryWorkspaceBody::decode_scratch_bytes();
    for template in [false, true] {
        for raw in [false, true] {
            let bank = resources();
            let baseline = bank.snapshot().retained_bytes;
            let scope = SourceServiceScope::new_installed_command(
                selected.workspace().clone(),
                Default::default(),
                crate::runtime::dice::source_service::SourceServiceLimits::default().into(),
                bank.clone(),
                InstalledCommandClock::BootstrapBuild,
            )
            .unwrap();
            let builder = empty_builder(selected.clone(), bank.clone(), &scope);
            let fd = builder.file.as_raw_fd();
            let progress = RepositoryWorkspaceProgress::new(builder, &scope, &|| true).unwrap();
            let mut progress = apply(progress, packed_file_operation(), &scope);
            let RepositoryWorkspaceNode::File(predecessor) =
                progress.transcript().current().entry("out").unwrap().node()
            else {
                panic!("expected the real packed predecessor");
            };
            assert!(predecessor.raw_arc().is_none());
            assert!(predecessor.native_storage_bytes() < predecessor.len());
            let body = if raw {
                RepositoryWorkspaceBody::from_arc(Arc::from(b"raw output".as_slice()))
            } else {
                predecessor.clone()
            };
            let operation = if template {
                RepositoryWorkspaceOperation::Template {
                    path: "out".into(),
                    mode: 0o640,
                    body,
                    source: HostRepositoryLabelPathValue::new(
                        NormalizedAbsolutePath::new("/tracked/template-source").unwrap(),
                        PathObservationNamespace::Host,
                    )
                    .unwrap(),
                    source_body: predecessor.clone(),
                    substitutions: SmallMap::new(),
                }
            } else {
                RepositoryWorkspaceOperation::File {
                    path: "out".into(),
                    mode: 0o640,
                    body,
                }
            };
            let mut incoming = IncomingOperation {
                request: progress.transcript().request(operation).unwrap(),
                candidates: progress.body_ledger().candidates().unwrap(),
            };
            incoming.cover(&|| true).unwrap();
            progress
                .admit_link_sources(SourceLinkSet::empty(&bank, &scope, &|| true).unwrap())
                .unwrap();
            assert!(
                progress
                    .transcript()
                    .is_exact_next_request(&incoming.request)
            );
            let mut workspace = CommandComparisonWorkspace::new_parked(&bank).unwrap();
            let room = IO_METADATA_SCRATCH + if raw { 0 } else { single - 1 };
            let fill = bank
                .reserve_optional(LIMIT - bank.snapshot().retained_bytes - room, 0, 0)
                .unwrap();
            let error = progress
                .apply_with_candidates(
                    incoming.request,
                    incoming.candidates,
                    &scope,
                    &|| true,
                    None,
                    None,
                    Some(&mut workspace),
                )
                .err()
                .expect("the pressure must refuse decoder admission or later capture");
            if raw {
                // The same actual File/Template write and final frame completed
                // at zero free decoder bytes. Only the next snapshot needs work.
                assert!(matches!(
                    error,
                    PhysicalRootError::ResourceLimitAt {
                        phase: WorkspaceAllocationPhase::SnapshotCaptureWorking,
                        bank: NativeResourceBank::RetainedBytes,
                        requested,
                        ..
                    } if requested == IO_SCRATCH as u64
                ));
            } else {
                assert!(matches!(
                    error,
                    PhysicalRootError::ResourceLimitAt {
                        phase: WorkspaceAllocationPhase::OperationWriteDecode,
                        bank: NativeResourceBank::RetainedBytes,
                        used, requested, limit, ..
                    } if used + requested == limit + 1 && requested == single as u64
                ));
            }
            drop((workspace, fill, scope));
            assert_released(&bank, baseline, fd);
        }
    }
}

#[test]
#[ignore = "requires the explicit trusted bwrap tmpfs/SCM_RIGHTS fixture"]
fn native_ordered_progress_samples_replays_and_seals_without_host_path() {
    let host = tempfile::tempdir().unwrap();
    let reference = host.path().join("reference-dir");
    std::fs::create_dir(&reference).unwrap();
    let expected_parent_mode = (std::fs::metadata(&reference).unwrap().mode() & 0o777) as u16;
    let display = host.path().join("foreign-display");
    std::fs::create_dir(&display).unwrap();
    std::fs::write(display.join("sentinel"), b"foreign host").unwrap();
    let reservation = reservation(&display, 941);
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    let builder = empty_builder(reservation.clone(), bank.clone(), &scope);
    let fd = builder.file.as_raw_fd();
    let progress = RepositoryWorkspaceProgress::new(builder, &scope, &|| true).unwrap();
    let first = progress
        .transcript()
        .request(write("nested/body", b"first\0\xff"))
        .unwrap();
    let progress = progress.apply(first.clone(), &scope, &|| true).unwrap();
    assert_eq!(
        progress
            .transcript()
            .current()
            .entry("nested")
            .unwrap()
            .mode(),
        expected_parent_mode
    );
    let progress = apply(progress, write("nested/body", b"second"), &scope);
    let records = progress.transcript().records().len();
    let progress = progress.apply(first, &scope, &|| true).unwrap();
    assert_eq!(progress.transcript().records().len(), records);
    assert!(
        matches!(progress.transcript().current().entry("nested/body").unwrap().node(), RepositoryWorkspaceNode::File(body) if body.equals_slice(b"second"))
    );
    let source = HostRepositoryLabelPathValue::new(
        NormalizedAbsolutePath::new("/tracked/template-source").unwrap(),
        PathObservationNamespace::Host,
    )
    .unwrap();
    let progress = apply(
        progress,
        RepositoryWorkspaceOperation::Template {
            path: "rendered".into(),
            body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(
                b"literal template".as_slice(),
            )),
            mode: 0o755,
            source,
            source_body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(
                b"literal template".as_slice(),
            )),
            substitutions: SmallMap::new(),
        },
        &scope,
    );
    let progress = apply(
        progress,
        RepositoryWorkspaceOperation::Read("nested/body".into()),
        &scope,
    );
    assert!(
        matches!(progress.transcript().records().last().unwrap().result(), RepositoryWorkspaceResult::Read(body) if body.equals_slice(b"second"))
    );
    let progress = apply(
        progress,
        RepositoryWorkspaceOperation::Exists("absent".into()),
        &scope,
    );
    assert!(matches!(
        progress.transcript().records().last().unwrap().result(),
        RepositoryWorkspaceResult::Exists(false)
    ));
    let progress = apply(
        progress,
        RepositoryWorkspaceOperation::Exists("rendered/child".into()),
        &scope,
    );
    assert!(matches!(
        progress.transcript().records().last().unwrap().result(),
        RepositoryWorkspaceResult::Exists(false)
    ));
    let progress = apply(
        progress,
        RepositoryWorkspaceOperation::Delete("nested".into()),
        &scope,
    );
    let progress = apply(
        progress,
        RepositoryWorkspaceOperation::Delete("nested".into()),
        &scope,
    );
    assert!(matches!(
        progress.transcript().records().last().unwrap().result(),
        RepositoryWorkspaceResult::Delete(false)
    ));
    let count = progress.transcript().records().len();
    let sealed = progress.seal(count, &scope, &|| true).unwrap();
    assert_eq!(sealed.state().entry("rendered").unwrap().mode(), 0o755);
    assert!(sealed.state().entry("nested").is_none());
    assert_eq!(
        std::fs::read(display.join("sentinel")).unwrap(),
        b"foreign host"
    );
    assert!(!display.join("rendered").exists());
    drop(sealed);
    assert_released(&bank, baseline, fd);
}

#[test]
#[ignore = "requires the explicit trusted bwrap tmpfs/SCM_RIGHTS fixture"]
fn native_progress_refusals_retire_the_entire_generation() {
    let directory = tempfile::tempdir().unwrap();
    let reservation = reservation(&directory.path().join("absent"), 942);
    let bank = resources();
    let baseline = bank.snapshot().retained_bytes;
    let scope = scope();
    // A nonempty imported root cannot fabricate an initial transcript.
    let input = native_fixture::root(RepositoryWorkspaceMode::Archive);
    let fd = input.as_raw_fd();
    let builder = RepositoryPhysicalRootBuilder::from_quiescent_tmpfs(
        input,
        reservation.clone(),
        RepositoryWorkspaceMode::Archive,
        bank.clone(),
        &scope,
        &|| true,
    )
    .unwrap();
    assert!(matches!(
        RepositoryWorkspaceProgress::new(builder, &scope, &|| true),
        Err(PhysicalRootError::Snapshot)
    ));
    assert_released(&bank, baseline, fd);
    // RootIo may have created a parent before an unadmitted mode is rejected;
    // consuming refusal drops that partially mutated backing and every credit.
    let builder = empty_builder(reservation.clone(), bank.clone(), &scope);
    let fd = builder.file.as_raw_fd();
    let progress = RepositoryWorkspaceProgress::new(builder, &scope, &|| true).unwrap();
    let bad = progress
        .transcript()
        .request(RepositoryWorkspaceOperation::File {
            path: "partial/body".into(),
            body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(b"bytes".as_slice())),
            mode: 0o4644,
        })
        .unwrap();
    assert!(progress.apply(bad, &scope, &|| true).is_err());
    assert_released(&bank, baseline, fd);
    let builder = empty_builder(reservation.clone(), bank.clone(), &scope);
    let fd = builder.file.as_raw_fd();
    let progress = RepositoryWorkspaceProgress::new(builder, &scope, &|| true).unwrap();
    let request = progress
        .transcript()
        .request(write("cancelled", b"bytes"))
        .unwrap();
    assert!(matches!(
        progress.apply(request, &scope, &|| false),
        Err(PhysicalRootError::Inactive)
    ));
    assert_released(&bank, baseline, fd);
    let builder = empty_builder(reservation, bank.clone(), &scope);
    let fd = builder.file.as_raw_fd();
    let progress = RepositoryWorkspaceProgress::new(builder, &scope, &|| true).unwrap();
    let first = progress
        .transcript()
        .request(write("body", b"first"))
        .unwrap();
    let progress = progress.apply(first, &scope, &|| true).unwrap();
    let conflict = progress
        .transcript()
        .request_at(0, write("body", b"conflict"))
        .unwrap();
    assert!(matches!(
        progress.apply(conflict, &scope, &|| true),
        Err(PhysicalRootError::Protocol(
            slug_bzlmod_v2::RepositoryWorkspaceError::ReplayConflict
        ))
    ));
    assert_released(&bank, baseline, fd);
}
