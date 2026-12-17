//! Actual registry-selected normal Execute. Every source comes from the real
//! compiled CLI/claimed-root producer, never a synthetic process result.
use std::io::Write;
use std::time::Duration;
use std::time::Instant;

use sha2::Digest;
use slug_bzlmod_v2::HostRepositoryLabelPathValue;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_bzlmod_v2::RepositoryWorkspaceArgument;
use slug_bzlmod_v2::RepositoryWorkspaceExecute;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceReadView;
use slug_bzlmod_v2::RepositoryWorkspaceReadViewManifest;
use slug_bzlmod_v2::RepositoryWorkspaceReservation;
use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
use slug_identity_v2::CanonicalLabel;
use starlark_map::small_map::SmallMap;

use super::*;
use crate::runtime::dice::source_service::SourceServiceLimits;
use crate::runtime::repository_physical_root::PhysicalRootError;
use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
use crate::runtime::repository_physical_root::RepositoryRootResources;
use crate::runtime::repository_physical_root::RepositoryWorkspaceCommand;
use crate::runtime::repository_physical_root::ViewComparison;
use crate::runtime::repository_physical_root::SourceLinkSet;

const ARCHIVE: u64 = 2 * 1024 * 1024 * 1024;
const PROCESS: u64 = 64 * 1024 * 1024;
const SEALED_MIN_ARCHIVE: u64 = 256 * 1024;
const SEALED_MEDIUM_ARCHIVE: u64 = 256 * 1024 * 1024;
struct Fixture {
    actor: RepositoryMaterializer,
    token: RepositorySessionToken,
    command: Option<RepositoryWorkspaceCommand>,
    sources: Vec<Arc<RepositoryMaterializationRequest>>,
    results: RepositoryMaterializationResultEpoch,
    executor: reservations::ReservedRepositoryWorkspace,
    scope: Arc<SourceServiceScope>,
    bank: Arc<RepositoryRootResources>,
    retained_baseline: usize,
    runtime: tokio::runtime::Runtime,
    source_quota: u64,
    executor_quota: u64,
    _workspace: tempfile::TempDir,
}
fn spec() -> Arc<RepoSpec> {
    Arc::new(RepoSpec {
        rule_id: slug_bzlmod_v2::RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@//:repo.bzl").unwrap(),
            rule_name: "generic".into(),
        },
        attributes: Arc::new(SmallMap::new()),
    })
}
fn materialization(
    command: &RepositoryWorkspaceCommand,
    reservation: &RepositoryWorkspaceReservation,
    spec: &RepoSpec,
) -> Arc<RepositoryMaterializationRequest> {
    let t = command
        .epoch()
        .transcripts()
        .unwrap()
        .iter()
        .find(|t| t.reservation().as_ref() == reservation)
        .unwrap();
    Arc::new(RepositoryMaterializationRequest {
        id: RepositoryMaterializationRequestId {
            workspace: reservation.workspace().clone(),
            canonical_repo: reservation.repository().clone(),
        },
        repo_spec: spec.clone(),
        kind: RepositoryMaterializationKind::GeneralWorkspace(
            t.realize(t.records().len()).unwrap(),
        ),
    })
}

fn overlay_archive(directory: &Path) -> RepositoryWorkspaceOperation {
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    let body = b"alpha";
    header.set_size(body.len() as u64);
    header.set_mode(0o644);
    tar.append_data(&mut header, "data", &body[..]).unwrap();
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(&tar.into_inner().unwrap()).unwrap();
    let bytes = gzip.finish().unwrap();
    let input = directory.join("fixture.tar.gz");
    std::fs::write(&input, &bytes).unwrap();
    let url = url::Url::from_file_path(input).unwrap();
    RepositoryWorkspaceOperation::Archive(
        slug_bzlmod_v2::GeneratedRepositoryArchiveEffect::new(
            Arc::from([url.as_str().into()]),
            Some(sha2::Sha256::digest(&bytes).into()),
            "".into(),
            slug_bzlmod_v2::GeneratedRepositoryArchiveFormat::TarGz,
            "".into(),
            "".into(),
        )
        .unwrap(),
    )
}

impl Fixture {
    fn new(large: bool) -> Self {
        Self::new_with_overlay(large, false)
    }
    fn new_with_overlay(large: bool, overlay: bool) -> Self {
        Self::new_with_backings(large, overlay, false)
    }
    fn new_with_backings(large: bool, overlay: bool, layered_executor: bool) -> Self {
        let workspace = tempfile::tempdir().unwrap();
        let normalized = NormalizedAbsolutePath::new(workspace.path()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(26);
        let scope = SourceServiceScope::new_for_test(
            normalized.clone(),
            deadline,
            deadline + Duration::from_secs(1),
            SourceServiceLimits::default(),
        )
        .unwrap();
        let bank = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(512 * 1024 * 1024, 512, 4 * ARCHIVE).unwrap(),
        )
        .unwrap();
        let retained_baseline = bank.snapshot().retained_bytes;
        let actor = RepositoryMaterializer::new_scoped(normalized.clone(), scope.clone()).unwrap();
        let token = actor.begin().unwrap();
        actor.preflight_native(token, []).unwrap();
        let limits =
            RepositoryWorkspaceRetentionLimits::new(128, 16 * 1024 * 1024, ARCHIVE).unwrap();
        let lease = actor
            .begin_general_workspace(token, bank.clone(), limits, &scope)
            .unwrap();
        let owner = crate::runtime::dice::physical_root_owner_for_test();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut command = RepositoryWorkspaceCommand::new(
            normalized.clone(),
            lease,
            limits,
            bank.clone(),
            scope.clone(),
            &|| true,
        )
        .unwrap();
        let mut sources = Vec::new();
        for (ordinal, name) in ["source", "unused"].into_iter().enumerate() {
            assert_eq!(command.stage_slots_for_test(), (0, ordinal));
            let key = Arc::new(
                slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey::new(
                    normalized.clone(),
                    owner.clone(),
                    CanonicalRepoName::new(name).unwrap(),
                    ordinal,
                )
                .unwrap(),
            );
            let spec = spec();
            let ticket = actor
                .reserve_workspace(token, key, spec.clone(), &scope)
                .unwrap();
            if overlay && ordinal == 1 {
                command = command
                    .reserve_claimed_root(
                        ticket.reservation().clone(),
                        ticket.claim().clone(),
                        &scope,
                        &|| true,
                    )
                    .unwrap();
                let request = command
                    .epoch()
                    .request_at(ticket.reservation(), 0, overlay_archive(workspace.path()))
                    .unwrap();
                let links = SourceLinkSet::new(&[], &bank, &scope, &|| true).unwrap();
                command = command
                    .apply_projected_first_archive(
                        request,
                        links,
                        &runtime,
                        &crate::runtime::ArchiveDistdirPolicy::default(),
                        &scope,
                        &|| true,
                        |_| Ok(None),
                    )
                    .unwrap();
            } else {
                command = runtime
                    .block_on(command.initialize_claimed_root(
                        ticket.reservation().clone(),
                        ticket.claim().clone(),
                        bank.clone(),
                        scope.clone(),
                        &|| true,
                    ))
                    .unwrap();
            }
            for (path, body, mode) in [
                ("data", b"alpha".as_slice(), 0o666),
                ("tool", b"#!/bin/sh\nprintf tool".as_slice(), 0o755),
            ] {
                if overlay && ordinal == 1 && path == "data" {
                    continue;
                }
                let request = command
                    .request(
                        ticket.reservation(),
                        RepositoryWorkspaceOperation::File {
                            path: path.into(),
                            body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(
                                body,
                            )),
                            mode,
                        },
                        &scope,
                        &|| true,
                    )
                    .unwrap();
                command = command
                    .apply(
                        request,
                        &runtime,
                        &crate::runtime::ArchiveDistdirPolicy::default(),
                        &scope,
                        &|| true,
                    )
                    .unwrap();
            }
            if large && ordinal == 0 {
                let request = command
                    .request(
                        ticket.reservation(),
                        RepositoryWorkspaceOperation::File {
                            path: "large".into(),
                            body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(
                                vec![0x5a; 65 * 1024 * 1024],
                            )),
                            mode: 0o644,
                        },
                        &scope,
                        &|| true,
                    )
                    .unwrap();
                command = command
                    .apply(
                        request,
                        &runtime,
                        &crate::runtime::ArchiveDistdirPolicy::default(),
                        &scope,
                        &|| true,
                    )
                    .unwrap();
            }
            assert_eq!(command.stage_slots_for_test(), (1, ordinal));
            let request = materialization(&command, ticket.reservation(), &spec);
            let (next, sealed) = runtime
                .block_on(command.finalize_workspace(request.clone(), &scope, &|| true))
                .unwrap();
            command = next;
            assert_eq!(command.stage_slots_for_test(), (0, ordinal + 1));
            actor
                .adopt_workspace(
                    token,
                    &ticket,
                    RepositoryMaterializationGeneration(1),
                    sealed,
                    &scope,
                    None,
                )
                .unwrap();
            sources.push(request);
        }
        if overlay {
            sources.swap(0, 1);
        }
        let results = actor.selected_epoch(token, &sources).unwrap();
        let key = Arc::new(
            slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey::new(
                normalized,
                owner,
                CanonicalRepoName::new("executor").unwrap(),
                2,
            )
            .unwrap(),
        );
        let executor = actor.reserve_workspace(token, key, spec(), &scope).unwrap();
        if layered_executor {
            command = command
                .reserve_claimed_root(
                    executor.reservation().clone(),
                    executor.claim().clone(),
                    &scope,
                    &|| true,
                )
                .unwrap();
            let request = command
                .epoch()
                .request_at(executor.reservation(), 0, overlay_archive(workspace.path()))
                .unwrap();
            let links = SourceLinkSet::new(&[], &bank, &scope, &|| true).unwrap();
            command = command
                .apply_projected_first_archive(
                    request,
                    links,
                    &runtime,
                    &crate::runtime::ArchiveDistdirPolicy::default(),
                    &scope,
                    &|| true,
                    |_| Ok(None),
                )
                .unwrap();
        } else {
            command = runtime
                .block_on(command.initialize_claimed_root(
                    executor.reservation().clone(),
                    executor.claim().clone(),
                    bank.clone(),
                    scope.clone(),
                    &|| true,
                ))
                .unwrap();
        }
        Self {
            actor,
            token,
            command: Some(command),
            sources,
            results,
            executor,
            scope,
            bank,
            retained_baseline,
            runtime,
            source_quota: if !overlay && large {
                SEALED_MEDIUM_ARCHIVE
            } else {
                SEALED_MIN_ARCHIVE
            },
            executor_quota: if layered_executor {
                PROCESS - 4096
            } else {
                PROCESS
            },
            _workspace: workspace,
        }
    }
    fn operation(&self, omit_unused: bool) -> RepositoryWorkspaceOperation {
        let views = self
            .sources
            .iter()
            .take(if omit_unused { 1 } else { 2 })
            .map(|r| {
                let RepositoryMaterializationKind::GeneralWorkspace(realization) = &r.kind else {
                    unreachable!()
                };
                RepositoryWorkspaceReadView::new(
                    r.repo_spec.clone(),
                    // Equal foreign metadata must be admitted at its complete
                    // size, then rehomed to the canonical native data guard.
                    Arc::new((**realization.final_state()).clone()),
                )
                .unwrap()
            })
            .collect();
        let manifest =
            RepositoryWorkspaceReadViewManifest::new(self.executor.reservation(), views).unwrap();
        let RepositoryMaterializationKind::GeneralWorkspace(source) = &self.sources[0].kind else {
            unreachable!()
        };
        let quota = self.source_quota.to_string();
        let executor_quota = self.executor_quota.to_string();
        RepositoryWorkspaceOperation::Execute(RepositoryWorkspaceExecute::new(
            ["/usr/bin/python3","-c",r#"import errno,os,pathlib,subprocess,sys
a=pathlib.Path(sys.argv[1])
assert os.statvfs(a).f_blocks*os.statvfs(a).f_frsize == int(sys.argv[2])
assert os.statvfs('.').f_blocks*os.statvfs('.').f_frsize == int(sys.argv[3])
try: os.open(a/'data',os.O_WRONLY|os.O_APPEND)
except OSError as e: assert e.errno == errno.EROFS
else: raise AssertionError('source writable')
with open('repeated','ab') as f: f.write(b'x')
sys.stdout.buffer.write((a/'data').read_bytes()+b'|'+subprocess.check_output([a/'tool'])+b'|'+pathlib.Path('repeated').read_bytes())
sys.exit(7)
"#,source.reservation().display_root().as_path().to_str().unwrap(),quota.as_str(),executor_quota.as_str()].iter().map(|v|RepositoryWorkspaceArgument::String((*v).into())).collect::<Vec<_>>().into(),
            RepositoryEnvironmentSnapshot::empty(),SmallMap::new(),600,true,
            HostRepositoryLabelPathValue::new(self.executor.reservation().display_root().clone(),PathObservationNamespace::Materialization(self.executor.reservation().instance())).unwrap(),manifest,
        ).unwrap())
    }
    fn execute(&mut self, operation: RepositoryWorkspaceOperation) {
        let command = self.command.take().unwrap();
        let request = command
            .request(self.executor.reservation(), operation, &self.scope, &|| {
                true
            })
            .unwrap();
        self.command = Some(
            self.runtime
                .block_on(self.actor.execute_workspace(
                    self.token,
                    command,
                    request,
                    &self.sources,
                    &self.results,
                    &self.scope,
                    &|| true,
                ))
                .unwrap(),
        );
    }
}

#[test]
#[ignore = "actual sealed archive roots and rooted observations; finite native supervisor required"]
fn native_finalized_archive_slots_keep_both_original_paths_readable() {
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationOperation;
    use slug_workspace_v2::PathObservationResult;
    use slug_workspace_v2::PathOperationResult;

    let fixture = Fixture::new_with_overlay(false, true);
    let command = fixture.command.as_ref().unwrap();
    assert_eq!(command.stage_slots_for_test(), (1, 2));
    let mut demands = Vec::new();
    for request in &fixture.sources {
        let RepositoryMaterializationKind::GeneralWorkspace(realization) = &request.kind else {
            panic!("expected a sealed workspace");
        };
        let reservation = realization.reservation();
        let path =
            NormalizedAbsolutePath::new(reservation.display_root().as_path().join("data")).unwrap();
        demands.push(PathObservationDemand::new(
            PathObservationNamespace::Materialization(reservation.instance()),
            path,
            PathObservationOperation::FileBytes,
        ));
        assert!(matches!(
            command.request(
                reservation,
                RepositoryWorkspaceOperation::Delete("data".into()),
                &fixture.scope,
                &|| true,
            ),
            Err(PhysicalRootError::Reservation)
        ));
    }
    assert_ne!(demands[0].path(), demands[1].path());
    let observed = fixture
        .actor
        .observe_native(fixture.token, demands.clone())
        .unwrap();
    assert_eq!(observed.observations().len(), 2);
    for demand in &demands {
        assert!(matches!(
            observed.get(demand).map(AsRef::as_ref),
            Some(PathObservationResult::FileBytes(PathOperationResult::Present(body)))
                if body.as_ref() == b"alpha"
        ));
    }
}

#[test]
#[ignore = "actual sealed archive backing and two command-owned acquisition scopes"]
fn native_archive_stage_reads_exact_prior_generation_under_successor_scope() {
    use std::io::Read;
    use std::num::NonZeroU64;
    use std::num::NonZeroUsize;

    use slug_workspace_v2::FileContentDigest;
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationOperation;
    use slug_workspace_v2::PathObservationResult;
    use slug_workspace_v2::PathOperationResult;

    use crate::runtime::SourceArtifactInput;
    use crate::runtime::dice::source_service::SourceCounter;
    use crate::runtime::dice::source_service::SourceServiceError;
    use crate::runtime::dice::source_service::SourceWorkBudget;
    use crate::runtime::native_source_access::NativeSourceReader;
    use crate::runtime::native_source_access::new_reader_resources;

    let workspace = tempfile::tempdir().unwrap();
    let normalized = NormalizedAbsolutePath::new(workspace.path()).unwrap();
    const RETAINED_LIMIT: usize = 128 * 1024 * 1024;
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(RETAINED_LIMIT, 512, 4 * ARCHIVE).unwrap(),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(26);
    let source_limits = SourceServiceLimits {
        allow_network: false,
        source_attempts: 1,
        ..SourceServiceLimits::default()
    };
    let attempts = SourceCounter::SourceAttempts;
    let work =
        SourceWorkBudget::from(source_limits).with_limit(attempts, NonZeroU64::new(2).unwrap());
    let scope = SourceServiceScope::new_command_with_work_budget(
        normalized.clone(),
        deadline,
        deadline + Duration::from_secs(1),
        source_limits,
        work,
        bank.clone(),
    )
    .unwrap();
    let actor = RepositoryMaterializer::new(normalized.clone());
    let token = actor.begin_with_command_scope(Some(scope.clone())).unwrap();
    actor.preflight_native(token, []).unwrap();
    let limits = RepositoryWorkspaceRetentionLimits::new(1, 16 * 1024 * 1024, ARCHIVE).unwrap();
    let admission = super::reservations::WorkspaceAdmissionLimits::staged(
        limits,
        NonZeroUsize::new(2).unwrap(),
    )
    .unwrap();
    let lease = actor
        .begin_general_workspace(token, bank.clone(), admission, &scope)
        .unwrap();
    let owner = crate::runtime::dice::physical_root_owner_for_test();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let active = || actor.session_is_active(token);
    let distdirs = crate::runtime::ArchiveDistdirPolicy::default();
    let key = |name: &str, ordinal| {
        Arc::new(
            slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey::new(
                normalized.clone(),
                owner.clone(),
                CanonicalRepoName::new(name).unwrap(),
                ordinal,
            )
            .unwrap(),
        )
    };
    let initialize = |name: &str, ordinal, stage_scope: &Arc<SourceServiceScope>, stage_lease| {
        let spec = spec();
        let ticket = actor
            .reserve_workspace(token, key(name, ordinal), spec.clone(), stage_scope)
            .unwrap();
        let reservation = ticket.reservation();
        let archive = RepositoryWorkspaceCommand::new(
            normalized.clone(),
            stage_lease,
            limits,
            bank.clone(),
            stage_scope.clone(),
            &active,
        )
        .unwrap();
        let archive = runtime
            .block_on(archive.initialize_claimed_root(
                reservation.clone(),
                ticket.claim().clone(),
                bank.clone(),
                stage_scope.clone(),
                &active,
            ))
            .unwrap();
        assert_eq!(archive.stage_slots_for_test(), (1, 0));
        let operation = archive
            .request(
                reservation,
                overlay_archive(workspace.path()),
                stage_scope,
                &active,
            )
            .unwrap();
        let archive = archive
            .apply(operation, &runtime, &distdirs, stage_scope, &active)
            .unwrap();
        let path = reservation.display_root().as_path().to_str().unwrap();
        let file = archive
            .request(
                reservation,
                RepositoryWorkspaceOperation::File {
                    path: "original-path".into(),
                    body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(
                        path.as_bytes(),
                    )),
                    mode: 0o644,
                },
                stage_scope,
                &active,
            )
            .unwrap();
        let archive = archive
            .apply(file, &runtime, &distdirs, stage_scope, &active)
            .unwrap();
        let request = materialization(&archive, reservation, &spec);
        let (archive, seal) = runtime
            .block_on(archive.finalize_workspace(request.clone(), stage_scope, &active))
            .unwrap();
        assert_eq!(archive.stage_slots_for_test(), (0, 1));
        let access = seal.root().clone();
        actor
            .adopt_workspace(
                token,
                &ticket,
                RepositoryMaterializationGeneration(1),
                seal,
                stage_scope,
                None,
            )
            .unwrap();
        let demand = PathObservationDemand::new(
            PathObservationNamespace::Materialization(reservation.instance()),
            NormalizedAbsolutePath::new(reservation.display_root().as_path().join("original-path"))
                .unwrap(),
            PathObservationOperation::FileBytes,
        );
        (archive, request, access, demand, path.to_owned())
    };

    let (first, first_request, first_root, first_demand, first_path) =
        initialize("first", 0, &scope, lease);
    let catalog_path_bytes = || {
        let state = actor.state.lock().unwrap();
        state
            .active
            .as_ref()
            .unwrap()
            .general
            .as_ref()
            .unwrap()
            .retained_entry_path_bytes()
    };
    assert_eq!(catalog_path_bytes(), first_path.len());
    let assert_full = |scope: &Arc<SourceServiceScope>| {
        let before = bank.snapshot();
        assert!(matches!(
            actor.reserve_workspace(token, key("third", 2), spec(), scope),
            Err(RepositorySessionError::NativeWorkspace(_))
        ));
        let after = bank.snapshot();
        assert_eq!(before.retained_bytes, after.retained_bytes);
        assert_eq!(before.peak_retained_bytes, after.peak_retained_bytes);
        assert_eq!(before.native_fds, after.native_fds);
        assert_eq!(before.backing_bytes, after.backing_bytes);
    };
    assert_full(&scope);
    assert_eq!(scope.snapshot().source_attempts, 1);
    assert_eq!(scope.remaining(attempts), Ok(0));
    let retired = first.retire_workspace_stage(&runtime, &active).unwrap();
    let second = actor.advance_workspace_stage(token, retired).unwrap();
    let (second_scope, second_lease) = (second.scope().clone(), second.lease());
    drop(second);
    assert_eq!(catalog_path_bytes(), first_path.len());
    assert_ne!(lease, second_lease);
    assert_eq!(scope.work_deadline(), second_scope.work_deadline());
    assert_eq!(
        scope.check(),
        Err(crate::runtime::dice::source_service::SourceServiceError::Cancelled)
    );
    assert_eq!(second_scope.snapshot().source_attempts, 0);
    assert_eq!(second_scope.remaining(attempts), Ok(1));
    assert!(matches!(
        first_root.observe(std::slice::from_ref(&first_demand), &second_scope, &active),
        Err(PhysicalRootError::SourceService(
            crate::runtime::dice::source_service::SourceServiceError::ForeignScope
        )),
    ));

    let (second, second_request, second_root, second_demand, second_path) =
        initialize("second", 1, &second_scope, second_lease);
    let retired = second.retire_workspace_stage(&runtime, &active).unwrap();
    let third = actor.advance_workspace_stage(token, retired).unwrap();
    let (third_scope, third_lease) = (third.scope().clone(), third.lease());
    drop(third);
    assert_eq!(catalog_path_bytes(), first_path.len() + second_path.len());
    assert_ne!(second_lease, third_lease);
    assert_eq!(second_scope.snapshot().source_attempts, 1);
    assert_eq!(third_scope.snapshot().source_attempts, 0);
    assert_eq!(third_scope.remaining(attempts), Ok(0));
    assert_full(&third_scope);
    let demands = [first_demand, second_demand];
    assert_ne!(first_path, second_path);
    let requests = [first_request, second_request];
    let graph = actor.selected_epoch(token, &requests).unwrap();
    assert_eq!(graph.borrowed_entries(&normalized, 2).unwrap().len(), 2);
    let before_duplicate = third_scope.snapshot();
    let retained_before_duplicate = bank.snapshot().retained_bytes;
    let same_root_other_operation = PathObservationDemand::new(
        demands[0].namespace(),
        demands[0].path().clone(),
        PathObservationOperation::Lstat,
    );
    assert!(matches!(
        actor.observe_native(token, [
            demands[1].clone(),
            demands[0].clone(),
            same_root_other_operation.clone(),
            demands[0].clone(),
        ]),
        Err(RepositorySessionError::NativeWorkspace(reason))
            if reason.as_ref() == "physical demand refused before IO"
    ));
    assert_eq!(
        third_scope.snapshot().source_attempts,
        before_duplicate.source_attempts
    );
    assert_eq!(
        third_scope.snapshot().decoded_bytes,
        before_duplicate.decoded_bytes
    );
    assert_eq!(bank.snapshot().retained_bytes, retained_before_duplicate);
    let metadata = actor
        .observe_native(token, [same_root_other_operation.clone()])
        .unwrap();
    // Leave the whole batch no more than the recorded preflight headroom.
    // The actor tables and carried control are also paid inside this budget.
    const PREFLIGHT_HEADROOM: usize = 16_903;
    let pressure = bank
        .reserve(
            RETAINED_LIMIT - bank.snapshot().retained_bytes - PREFLIGHT_HEADROOM,
            0,
            0,
        )
        .unwrap();
    assert_eq!(
        bank.snapshot().retained_bytes,
        RETAINED_LIMIT - PREFLIGHT_HEADROOM
    );
    let tight = actor
        .observe_native(token, [same_root_other_operation])
        .unwrap();
    assert_eq!(tight, metadata);
    drop((tight, metadata, pressure));
    observe_mixed_archive_generations_at_merge_limit(
        &actor,
        token,
        &bank,
        RETAINED_LIMIT,
        &demands,
        [&first_path, &second_path],
        &workspace.path().join("fixture.tar.gz"),
    );
    reobserve_mixed_archive_certificate_at_physical_limit(
        &actor,
        token,
        &bank,
        RETAINED_LIMIT,
        &demands,
        &workspace.path().join("terminal-source"),
    );
    let observed = actor.observe_native(token, demands.clone()).unwrap();
    for (demand, path) in demands.iter().zip([&first_path, &second_path]) {
        assert!(matches!(
            observed.get(demand).map(AsRef::as_ref),
            Some(PathObservationResult::FileBytes(PathOperationResult::Present(body)))
                if body.as_ref() == path.as_bytes()
        ));
    }
    let readers = new_reader_resources().unwrap();
    // Captured Source state belongs to the request, including after writer rotation.
    let source_epoch =
        slug_bzlmod_v2::RepositorySourceSnapshotEpoch::fresh(normalized.clone(), lease).unwrap();
    let selected = actor
        .pin_selected_roots(token, &requests, &graph, &source_epoch, &readers)
        .unwrap();
    let digest = FileContentDigest::new(
        sha2::Sha256::digest(first_path.as_bytes()).into(),
        first_path.len() as u64,
    )
    .unwrap();
    let source = SourceArtifactInput::for_native_lease_test(
        CanonicalLabel::parse("@@first//:original-path").unwrap(),
        demands[0].namespace(),
        demands[0].path().clone(),
        demands[0].path().clone(),
        Some(first_root.anchor().clone()),
        digest,
    );
    let open = |scope: &Arc<SourceServiceScope>| {
        NativeSourceReader::open_selected_for_test(
            &source,
            &selected,
            Some(scope.clone()),
            readers.clone(),
        )
    };
    let foreign = SourceServiceScope::new_command(
        normalized,
        deadline,
        deadline + Duration::from_secs(1),
        source_limits,
        bank.clone(),
    )
    .unwrap();
    assert!(open(&scope).is_err());
    assert!(open(&foreign).is_err());
    let lease = selected.lease_for(&source).unwrap().unwrap();
    assert!(matches!(
        second_root.open_selected_direct_member(
            "original-path",
            digest,
            &third_scope,
            &active,
            lease.staged_workspace_read()
        ),
        Err(PhysicalRootError::SourceService(
            SourceServiceError::ForeignScope
        ))
    ));
    let mut reader = open(&third_scope).unwrap();
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, first_path.as_bytes());
    assert_eq!(
        third_scope.charge(attempts, 1),
        Err(SourceServiceError::Limit(attempts))
    );
    assert!(reader.read(&mut [0]).is_err());
    actor.discard(token).unwrap();
    assert!(actor.observe_native(token, demands).is_err());
}

fn observe_mixed_archive_generations_at_merge_limit(
    actor: &RepositoryMaterializer,
    token: RepositorySessionToken,
    bank: &Arc<RepositoryRootResources>,
    limit: usize,
    archives: &[PathObservationDemand; 2],
    content: [&str; 2],
    host_archive: &Path,
) {
    use crate::runtime::path_observation::native_batch_merge_bytes;
    use crate::runtime::repository_physical_root::NativeResourceBank;

    const REPORTED_QUOTE: usize = 5_656;
    const REPORTED_SHORTFALL: usize = 3_786;
    const BATCHES: usize = 3;
    let row_bytes = std::mem::size_of::<PathObservationDemand>();
    // The fixture must retire enough demand backing to cover the shortfall.
    // Derive the search range from the current row layout so compact demands
    // preserve the same pressure control.
    let min_rows = BATCHES.max(REPORTED_SHORTFALL.div_ceil(row_bytes));
    let target_rows = min_rows.max(REPORTED_QUOTE.div_ceil(row_bytes));
    let rows = (min_rows..=target_rows)
        .min_by_key(|&rows| {
            native_batch_merge_bytes(rows, BATCHES)
                .unwrap()
                .abs_diff(REPORTED_QUOTE)
        })
        .unwrap();
    let host = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(host_archive).unwrap(),
        PathObservationOperation::Lstat,
    );
    let mut demands = vec![archives[1].clone(), host.clone(), archives[0].clone()];
    for index in (0..rows - demands.len()).rev() {
        let archive = &archives[index % archives.len()];
        let directory = archive.path().as_path().parent().unwrap();
        demands.push(PathObservationDemand::new(
            archive.namespace(),
            NormalizedAbsolutePath::new(directory.join(format!("absent-{index:02}"))).unwrap(),
            PathObservationOperation::Lstat,
        ));
    }
    let quote = native_batch_merge_bytes(rows, BATCHES).unwrap();
    let baseline = bank.snapshot();
    let assert_refunded = || {
        let current = bank.snapshot();
        assert_eq!(current.retained_bytes, baseline.retained_bytes);
        assert_eq!(current.native_fds, baseline.native_fds);
        assert_eq!(current.backing_bytes, baseline.backing_bytes);
    };
    let limit_error = |requested: usize, free: usize| RepositorySessionError::NativeStorageLimit {
        stage: RepositoryStorageStage::ObservationMerge,
        bank: NativeResourceBank::RetainedBytes,
        used: (limit - free) as u64,
        requested: requested as u64,
        limit: limit as u64,
        replay_comparison: None,
    };
    let (prequote_bytes, backing_credit) = {
        let (collected, input_credit) = actor
            .collect_native_demands(token, demands.iter().cloned())
            .unwrap();
        let backing_credit = collected.capacity() * row_bytes;
        assert_eq!(
            input_credit.as_ref().unwrap().retained_bytes_for_test(),
            backing_credit + 64,
        );
        let mut sources = actor.split_source_demands(token, collected).unwrap();
        let physical = actor
            .split_physical_demands(token, std::mem::take(&mut sources.legacy))
            .unwrap();
        assert_eq!(sources.batch_count(), 0);
        assert_eq!(physical.batch_count(), 2);
        assert_eq!(physical.legacy.as_slice(), std::slice::from_ref(&host));
        let quoted = bank.snapshot().retained_bytes;

        // Standalone preflight pays the entire merge quote.
        let free = quote - REPORTED_SHORTFALL;
        let _filler =
            bank.reserve(limit - quoted - free, 0, 0).unwrap();

        assert_eq!(
            actor.reserve_native_batch_merge(token, rows, BATCHES).err(),
            Some(limit_error(quote, free)),
        );
        (quoted - baseline.retained_bytes, backing_credit)
    };
    assert_refunded();

    let additional = quote.checked_sub(backing_credit).unwrap();
    assert!(additional > 0);
    let reserve_filler = |free| {
        let bytes = limit - baseline.retained_bytes - prequote_bytes - free;
        bank.reserve(bytes, 0, 0).unwrap()
    };
    let observe = |after: &mut dyn FnMut()| {
        actor.observe_native_reduce(
            token,
            demands.iter().cloned(),
            None,
            false,
            &mut |_| {},
            &mut crate::runtime::path_observation::report_unassociated_charge,
            after,
            |legacy, physical, sources| {
                // Producer scratch and the input vector are gone. Before the
                // merge allocates, the full quote must still be paid.
                let split_credit = prequote_bytes - backing_credit - 64;
                assert_eq!(
                    bank.snapshot().retained_bytes,
                    baseline.retained_bytes + split_credit + quote,
                );
                let merged = merge_native_observation_epochs(
                    std::iter::once(&legacy).chain(physical).chain(sources),
                )?;
                Ok((merged, true))
            },
        )
    };

    let short = reserve_filler(additional - 1);
    assert_eq!(
        observe(&mut || panic!("a refused merge reached producer I/O")).err(),
        Some(limit_error(additional, additional - 1)),
    );
    drop(short);
    assert_refunded();

    let mut sorted = demands.clone();
    sorted.sort_unstable();
    let host_epoch = actor.observe_native(token, [host.clone()]).unwrap();
    let host_result = host_epoch.get(&host).unwrap().clone();
    drop(host_epoch);
    assert!(matches!(
        host_result.as_ref(),
        PathObservationResult::Lstat(PathOperationResult::Present(stat))
            if stat.kind() == PathNodeKind::RegularFile
    ));
    assert_refunded();
    for free in [additional, quote - REPORTED_SHORTFALL] {
        let mut filler = Some(reserve_filler(free));
        let observed = observe(&mut || {
            assert_eq!(bank.snapshot().retained_bytes, limit - free + additional);
            // Release only the artificial filler before producer I/O.
            drop(filler.take().unwrap());
        })
        .unwrap();
        assert!(filler.is_none());
        assert!(observed.observations().keys().eq(sorted.iter()));
        assert_eq!(observed.get(&host), Some(&host_result));
        for (archive, content) in archives.iter().zip(content) {
            assert!(matches!(
                observed.get(archive).map(AsRef::as_ref),
                Some(PathObservationResult::FileBytes(PathOperationResult::Present(body)))
                    if body.as_ref() == content.as_bytes()
            ));
        }
        for absent in &demands[3..] {
            assert!(matches!(
                observed.get(absent).map(AsRef::as_ref),
                Some(PathObservationResult::Lstat(PathOperationResult::Missing))
            ));
        }
        drop(observed);
        assert_refunded();
    }

    // A legacy producer refusal after admission releases both merge debits.
    let duplicated = demands.into_iter().chain(std::iter::once(host.clone()));
    assert!(matches!(
        actor.observe_native(token, duplicated),
        Err(RepositorySessionError::NativeObservation(
            crate::runtime::path_observation::PathObservationKernelError::DuplicateDemand(key)
        )) if key == host
    ));
    assert_refunded();
}

fn reobserve_mixed_archive_certificate_at_physical_limit(
    actor: &RepositoryMaterializer,
    token: RepositorySessionToken,
    bank: &Arc<RepositoryRootResources>,
    limit: usize,
    archives: &[PathObservationDemand; 2],
    host_file: &Path,
) {
    use crate::runtime::path_observation::report_unassociated_charge;
    use crate::runtime::repository_physical_root::NativeResourceBank;

    std::fs::write(host_file, b"old").unwrap();
    let host = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(host_file).unwrap(),
        PathObservationOperation::Lstat,
    );
    let mut demands = vec![host.clone()];
    for archive in archives {
        let directory = archive.path().as_path().parent().unwrap();
        for index in 0..512 {
            let path = directory.join(format!("terminal-absent-{index}"));
            demands.push(PathObservationDemand::new(
                archive.namespace(),
                NormalizedAbsolutePath::new(path).unwrap(),
                PathObservationOperation::Lstat,
            ));
        }
    }
    demands.sort_unstable();
    let certificate = actor.observe_native(token, demands.iter().cloned()).unwrap();
    let baseline = bank.snapshot();
    let owning_debit = {
        let (demands, _input) = actor
            .collect_native_demands(token, demands.iter().cloned())
            .unwrap();
        let physical = actor.split_physical_demands(token, demands).unwrap();
        assert_eq!(physical.batch_count(), 2);
        assert_eq!(physical.legacy.as_slice(), std::slice::from_ref(&host));
        bank.snapshot().retained_bytes - baseline.retained_bytes
    };
    let reobserve = || {
        actor.reobserve_native_certificate(
            token,
            &certificate,
            &mut |_| {},
            &mut report_unassociated_charge,
        )
    };

    let filler = bank
        .reserve(limit - baseline.retained_bytes - owning_debit + 1, 0, 0)
        .unwrap();
    let original = actor.observe_native(token, demands.iter().cloned()).unwrap_err();
    assert!(matches!(
        &original,
        RepositorySessionError::NativeStorageLimit {
            stage: RepositoryStorageStage::PhysicalObservation,
            bank: NativeResourceBank::RetainedBytes,
            used,
            requested,
            limit,
            ..
        } if used + requested == limit + 1
    ));
    let pressured = bank.snapshot();
    let unchanged = reobserve().unwrap();
    assert!(certificate.shares_observations(&unchanged));

    std::fs::write(host_file, b"changed host bytes").unwrap();
    assert_eq!(reobserve().unwrap_err(), original);
    let refunded = bank.snapshot();
    assert_eq!(refunded.retained_bytes, pressured.retained_bytes);
    assert_eq!(refunded.native_fds, pressured.native_fds);
    assert_eq!(refunded.backing_bytes, pressured.backing_bytes);

    drop(filler);
    let changed = reobserve().unwrap();
    assert!(!certificate.shares_observations(&changed));
    assert!(changed.observations().keys().eq(certificate.observations().keys()));
    assert_ne!(changed.get(&host), certificate.get(&host));
    assert_eq!(bank.snapshot().retained_bytes, baseline.retained_bytes);
}

#[test]
#[ignore = "installed runner and two layered Archive publications in the same writer stage"]
fn native_writer_retirement_packs_archives_and_preserves_live_readers() {
    use std::io::Read;
    use std::num::NonZeroUsize;

    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationOperation;
    use slug_workspace_v2::PathObservationResult;
    use slug_workspace_v2::PathOperationResult;

    let workspace = tempfile::tempdir().unwrap();
    let normalized = NormalizedAbsolutePath::new(workspace.path()).unwrap();
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(128 * 1024 * 1024, 512, 4 * ARCHIVE).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot();
    let deadline = Instant::now() + Duration::from_secs(26);
    let scope = SourceServiceScope::new_command(
        normalized.clone(),
        deadline,
        deadline + Duration::from_secs(1),
        SourceServiceLimits::default(),
        bank.clone(),
    )
    .unwrap();
    let actor = RepositoryMaterializer::new(normalized.clone());
    let token = actor.begin_with_command_scope(Some(scope.clone())).unwrap();
    actor.preflight_native(token, []).unwrap();
    let limits = RepositoryWorkspaceRetentionLimits::new(3, 16 * 1024 * 1024, ARCHIVE).unwrap();
    let admission =
        reservations::WorkspaceAdmissionLimits::staged(limits, NonZeroUsize::new(3).unwrap())
            .unwrap();
    let lease = actor
        .begin_general_workspace(token, bank.clone(), admission, &scope)
        .unwrap();
    let active = || actor.session_is_active(token);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut writer = RepositoryWorkspaceCommand::new(
        normalized.clone(),
        lease,
        limits,
        bank.clone(),
        scope.clone(),
        &active,
    )
    .unwrap();
    let owner = crate::runtime::dice::physical_root_owner_for_test();
    let distdirs = crate::runtime::ArchiveDistdirPolicy::default();
    let mut roots = Vec::new();
    let mut demands = Vec::new();
    for (ordinal, name) in ["seed", "first", "second"].into_iter().enumerate() {
        let spec = spec();
        let key = Arc::new(
            slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey::new(
                normalized.clone(),
                owner.clone(),
                CanonicalRepoName::new(name).unwrap(),
                ordinal,
            )
            .unwrap(),
        );
        let ticket = actor
            .reserve_workspace(token, key, spec.clone(), &scope)
            .unwrap();
        let reservation = ticket.reservation();
        if ordinal == 0 {
            // As in the normal driver, an ordinary initial root establishes
            // the writer's domain before it can project layered Archives.
            writer = runtime
                .block_on(writer.initialize_claimed_root(
                    reservation.clone(),
                    ticket.claim().clone(),
                    bank.clone(),
                    scope.clone(),
                    &active,
                ))
                .unwrap();
        } else {
            writer = writer
                .reserve_claimed_root(reservation.clone(), ticket.claim().clone(), &scope, &active)
                .unwrap();
            let operation = writer
                .epoch()
                .request_at(reservation, 0, overlay_archive(workspace.path()))
                .unwrap();
            let links = SourceLinkSet::new(&[], &bank, &scope, &active).unwrap();
            writer = writer
                .apply_projected_first_archive(
                    operation,
                    links,
                    &runtime,
                    &distdirs,
                    &scope,
                    &active,
                    |_| Ok(None),
                )
                .unwrap();
        }
        let label = writer
            .request(
                reservation,
                RepositoryWorkspaceOperation::File {
                    path: "label".into(),
                    body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(
                        name.as_bytes(),
                    )),
                    mode: 0o644,
                },
                &scope,
                &active,
            )
            .unwrap();
        writer = writer
            .apply(label, &runtime, &distdirs, &scope, &active)
            .unwrap();
        let request = materialization(&writer, reservation, &spec);
        let (command, seal) = runtime
            .block_on(writer.finalize_workspace(request, &scope, &active))
            .unwrap();
        writer = command;
        roots.push(seal.root().clone());
        demands.push(PathObservationDemand::new(
            PathObservationNamespace::Materialization(reservation.instance()),
            NormalizedAbsolutePath::new(reservation.display_root().as_path().join("label"))
                .unwrap(),
            PathObservationOperation::FileBytes,
        ));
        actor
            .adopt_workspace(
                token,
                &ticket,
                RepositoryMaterializationGeneration(1),
                seal,
                &scope,
                None,
            )
            .unwrap();
    }
    let mut held = roots[1].open_member("label", &scope, &active).unwrap();
    let retired = writer.retire_workspace_stage(&runtime, &active).unwrap();
    let mut contents = Vec::new();
    held.read_to_end(&mut contents).unwrap();
    assert_eq!(contents, b"first");
    let with_reader = bank.snapshot().native_fds;
    drop(held);
    assert_eq!(bank.snapshot().native_fds, with_reader - 2);
    assert_eq!(bank.snapshot().native_fds, baseline.native_fds + 2);

    let successor = actor.advance_workspace_stage(token, retired).unwrap();
    assert_eq!(successor.scope().work_deadline(), deadline);
    drop(successor);
    let observed = actor.observe_native(token, demands.clone()).unwrap();
    for (demand, expected) in demands
        .iter()
        .zip([b"seed".as_slice(), b"first", b"second"])
    {
        assert!(matches!(
            observed.get(demand).map(AsRef::as_ref),
            Some(PathObservationResult::FileBytes(PathOperationResult::Present(body)))
                if body.as_ref() == expected
        ));
    }
    drop(observed);
    actor.discard(token).unwrap();
    drop(roots);
    assert_eq!(bank.snapshot().native_fds, baseline.native_fds);
    assert_eq!(bank.snapshot().backing_bytes, baseline.backing_bytes);
}

#[test]
fn workspace_snapshot_retires_selection_credit_before_followup_admission() {
    const BANK: usize = 16 * 1024 * 1024;
    const SELECTION_BYTES: usize = 4096;
    let workspace = NormalizedAbsolutePath::new("/operation-selection").unwrap();
    let work = Instant::now() + Duration::from_secs(5);
    let scope = SourceServiceScope::new_for_test(
        workspace.clone(),
        work,
        work + Duration::from_secs(1),
        SourceServiceLimits::default(),
    )
    .unwrap();
    let bank =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(BANK, 32, ARCHIVE).unwrap())
            .unwrap();
    let actor = RepositoryMaterializer::new_scoped(workspace.clone(), scope.clone()).unwrap();
    let token = actor.begin().unwrap();
    actor.preflight_native(token, []).unwrap();
    let limits = RepositoryWorkspaceRetentionLimits::new(128, 16 * 1024 * 1024, ARCHIVE).unwrap();
    let lease = actor
        .begin_general_workspace(token, bank.clone(), limits, &scope)
        .unwrap();
    let mut command = RepositoryWorkspaceCommand::new(
        workspace.clone(), lease, limits, bank.clone(), scope.clone(), &|| true,
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;

    let selection = |workspace| {
        OperationSelection::new(
            Vec::new(),
            RepositoryMaterializationResultEpoch::new(workspace, []).unwrap(),
            bank.reserve(SELECTION_BYTES, 0, 0).unwrap(),
        )
    };
    let foreign = selection(NormalizedAbsolutePath::new("/foreign-selection").unwrap());
    assert!(matches!(
        foreign.into_workspace_snapshot(&actor, token, &[], &scope, &|| true, &mut command),
        Err(PhysicalRootError::Reservation)
    ));
    assert_eq!(bank.snapshot().retained_bytes, baseline);

    let selected = selection(workspace.clone());
    assert_eq!(bank.snapshot().retained_bytes, baseline + SELECTION_BYTES);
    let snapshot_bytes = std::mem::size_of::<SelectedProcessSources>();
    let comparison_bytes = ViewComparison::control_bytes();
    let comparison_debit = comparison_bytes as u64;
    let selection_peak = SELECTION_BYTES + snapshot_bytes + 4096 + comparison_bytes;
    let pressure = bank.reserve(BANK - baseline - selection_peak, 0, 0).unwrap();
    let extra = bank.reserve(1, 0, 0).unwrap();
    let checked = |command: Option<&mut RepositoryWorkspaceCommand>| {
        actor.selected_process_sources(
            token, &selected.requests, &selected.epoch, &[], &scope, &|| true, command,
        )
    };
    assert!(matches!(
        checked(Some(&mut command)),
        Err(PhysicalRootError::ResourceLimit { used, requested, limit, .. })
            if requested == comparison_debit && used + requested == limit + 1
    ));
    drop(extra);
    assert!(matches!(
        checked(None),
        Err(PhysicalRootError::ResourceLimit { used, requested, limit, .. })
            if used + comparison_debit == limit && requested > comparison_debit
    ));
    let exact = checked(Some(&mut command)).unwrap();
    exact.recheck(&actor).unwrap();
    assert_eq!(bank.snapshot().peak_retained_bytes, BANK);
    drop((exact, pressure));

    let foreign_scope = SourceServiceScope::new_for_test(
        workspace,
        work,
        work + Duration::from_secs(1),
        SourceServiceLimits::default(),
    )
    .unwrap();
    assert!(command.with_view_comparison(
        lease, &bank, &foreign_scope, &|| true, |_| -> Result<(), PhysicalRootError> {
            panic!("foreign scope must not obtain a decoder loan");
        },
    ).is_err());
    assert!(matches!(
        command.with_view_comparison(lease + 1, &bank, &scope, &|| true, |_| Ok(())),
        Err(PhysicalRootError::Reservation)
    ));
    let borrowed = actor
        .selected_process_sources(
            token,
            &selected.requests,
            &selected.epoch,
            &[],
            &scope,
            &|| true,
            None,
        )
        .unwrap();
    let combined = bank.snapshot().retained_bytes;
    assert_eq!(combined, baseline + SELECTION_BYTES + snapshot_bytes + 4096);
    borrowed.recheck(&actor).unwrap();
    drop(borrowed);

    let snapshot = selected
        .into_workspace_snapshot(&actor, token, &[], &scope, &|| true, &mut command)
        .unwrap();
    let retained = bank.snapshot().retained_bytes;
    assert_eq!(retained, baseline + snapshot_bytes);
    assert_eq!(combined - retained, SELECTION_BYTES + 4096);
    let next = bank
        .reserve(BANK - baseline - snapshot_bytes, 0, 0)
        .unwrap();
    assert_eq!(bank.snapshot().retained_bytes, BANK);
    assert!(matches!(
        bank.reserve(1, 0, 0),
        Err(PhysicalRootError::ResourceLimit { .. })
    ));
    snapshot.recheck(&actor).unwrap();
    drop((next, snapshot));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
    actor.discard(token).unwrap();
}

#[test]
#[ignore = "actual installed helper, layered source and registry-selected Execute"]
fn native_selected_execute_renews_the_adopted_layered_read_view() {
    use std::io::Read;

    let mut fixture = Fixture::new_with_overlay(false, true);
    let selected = fixture
        .actor
        .selected_process_sources(
            fixture.token,
            &fixture.sources,
            &fixture.results,
            &[],
            &fixture.scope,
            &|| true,
            None,
        )
        .unwrap();
    let RetainedRootOwner::Physical(root) = &selected.rows[0].root else {
        panic!("expected the selected layered Archive root");
    };
    let mut held_reader = root.open_member("data", &fixture.scope, &|| true).unwrap();
    drop(selected);
    let operation = fixture.operation(false);
    fixture.execute(operation.clone());
    fixture.execute(operation);
    let mut held_bytes = Vec::new();
    held_reader.read_to_end(&mut held_bytes).unwrap();
    assert_eq!(held_bytes, b"alpha");
    let command = fixture.command.as_ref().unwrap();
    let records = command
        .epoch()
        .transcripts()
        .unwrap()
        .iter()
        .find(|transcript| transcript.reservation() == fixture.executor.reservation())
        .unwrap()
        .records();
    assert_eq!(records.len(), 2);
    for (record, stdout) in records
        .iter()
        .zip([b"alpha|tool|x".as_slice(), b"alpha|tool|xx".as_slice()])
    {
        let slug_bzlmod_v2::RepositoryWorkspaceResult::Execute(result) = record.result() else {
            panic!("expected actual Execute record");
        };
        assert_eq!(result.return_code(), 7);
        assert_eq!(result.stdout(), stdout);
    }
}

#[test]
#[ignore = "actual CLI/actor-selected views and normal records; finite native supervisor required"]
fn native_selected_execute_records_replays_and_retains_data_after_controller_drop() {
    let mut fixture = Fixture::new(true);
    let operation = fixture.operation(false);
    let RepositoryWorkspaceOperation::Execute(execute) = &operation else {
        unreachable!()
    };
    for view in execute.read_views().views() {
        let original = fixture
            .sources
            .iter()
            .find_map(|source| match &source.kind {
                RepositoryMaterializationKind::GeneralWorkspace(realization)
                    if realization.reservation()
                        == view
                            .workspace_state()
                            .expect("General view fixture")
                            .reservation() =>
                {
                    Some(realization.final_state())
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(
            view.workspace_state().expect("General view fixture"),
            original
        );
        assert!(!Arc::ptr_eq(
            view.workspace_state().expect("General view fixture"),
            original
        ));
    }
    let unused = match &fixture.sources[1].kind {
        RepositoryMaterializationKind::GeneralWorkspace(r) => {
            r.reservation().display_root().as_path().to_str().unwrap()
        }
        _ => unreachable!(),
    };
    assert!(
        execute
            .argv()
            .iter()
            .all(|arg| !arg.text().contains(unused)),
        "the unused declared source must not be inferred from argv"
    );
    fixture.execute(operation.clone());
    let before = fixture.command.as_ref().unwrap().epoch().clone();
    let command = fixture.command.take().unwrap();
    let replay = command
        .request_at(
            fixture.executor.reservation(),
            0,
            operation.clone(),
            &fixture.scope,
            &|| true,
        )
        .unwrap();
    fixture.command = Some(
        fixture
            .runtime
            .block_on(fixture.actor.execute_workspace(
                fixture.token,
                command,
                replay,
                &fixture.sources,
                &fixture.results,
                &fixture.scope,
                &|| true,
            ))
            .unwrap(),
    );
    assert_eq!(fixture.command.as_ref().unwrap().epoch(), &before);
    drop(before);
    fixture.execute(operation);
    let command = fixture.command.take().unwrap();
    let t = command
        .epoch()
        .transcripts()
        .unwrap()
        .iter()
        .find(|t| t.reservation() == fixture.executor.reservation())
        .unwrap();
    assert_eq!(t.records().len(), 2);
    for (record, expected) in t
        .records()
        .iter()
        .zip([b"alpha|tool|x".as_slice(), b"alpha|tool|xx".as_slice()])
    {
        let slug_bzlmod_v2::RepositoryWorkspaceResult::Execute(result) = record.result() else {
            panic!("actual Execute record")
        };
        assert_eq!(result.return_code(), 7);
        assert_eq!(result.stdout(), expected);
        let RepositoryWorkspaceOperation::Execute(e) = record.request().operation() else {
            unreachable!()
        };
        assert_eq!(e.read_views().views().len(), 2);
        for view in e.read_views().views() {
            let canonical = fixture
                .sources
                .iter()
                .find_map(|source| match &source.kind {
                    RepositoryMaterializationKind::GeneralWorkspace(realization)
                        if realization.reservation()
                            == view
                                .workspace_state()
                                .expect("General view fixture")
                                .reservation() =>
                    {
                        Some(realization.final_state())
                    }
                    _ => None,
                })
                .unwrap();
            assert!(
                Arc::ptr_eq(
                    view.workspace_state().expect("General view fixture"),
                    canonical
                ),
                "accepted history must retain the canonical credited source state"
            );
        }
    }
    let terminal = materialization(&command, fixture.executor.reservation(), &spec());
    let (command, sealed) = fixture
        .runtime
        .block_on(command.finalize_workspace(terminal.clone(), &fixture.scope, &|| true))
        .unwrap();
    let prior_root = sealed.root().clone();
    let mut reader = sealed
        .root()
        .open_member("repeated", &fixture.scope, &|| true)
        .unwrap();
    fixture
        .actor
        .adopt_workspace(
            fixture.token,
            &fixture.executor,
            RepositoryMaterializationGeneration(1),
            sealed,
            &fixture.scope,
            None,
        )
        .unwrap();
    let actor = &fixture.actor;
    let legacy = Arc::new(RepositoryMaterializationRequest {
        id: RepositoryMaterializationRequestId {
            workspace: actor.workspace().clone(),
            canonical_repo: CanonicalRepoName::new("local").unwrap(),
        },
        repo_spec: spec().as_ref().clone(),
        kind: RepositoryMaterializationKind::Local {
            logical_root: actor.workspace().clone(),
        },
    });
    actor
        .materialize_with_scope(
            fixture.token,
            legacy.clone(),
            RepositoryMaterializationGeneration(1),
            Some(&fixture.scope),
            || RepositoryMaterializationAttempt::Local,
        )
        .unwrap();
    let instance = fixture.executor.reservation().instance();
    let general_demand = PathObservationDemand::new(
        PathObservationNamespace::Materialization(instance),
        NormalizedAbsolutePath::new(
            prior_root
                .reservation()
                .display_root()
                .as_path()
                .join("absent"),
        )
        .unwrap(),
        PathObservationOperation::Lstat,
    );
    let legacy_demand = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(actor.workspace().as_path().join("absent")).unwrap(),
        PathObservationOperation::Lstat,
    );
    let missing = PathObservationResult::Lstat(PathOperationResult::Missing);
    let selected = [terminal.clone(), legacy.clone()];
    assert_eq!(
        actor.accept(
            fixture.token,
            &selected,
            vec![RepositoryValidation::new(
                terminal.clone(),
                vec![(
                    general_demand.clone(),
                    PathObservationResult::FileBytes(PathOperationResult::Missing)
                )],
            )],
        ),
        Err(RepositorySessionError::InvalidValidation(
            terminal.id.canonical_repo.clone()
        )),
    );
    let general_validation =
        RepositoryValidation::new(terminal.clone(), vec![(general_demand, missing.clone())]);
    let general_observations = Arc::downgrade(&general_validation.observations);
    let mut legacy_validation = RepositoryValidation::new(
        legacy.clone(),
        vec![(legacy_demand.clone(), missing.clone())],
    );
    let validation_bank =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(64 * 1024, 8, 1).unwrap())
            .unwrap();
    let validation_baseline = validation_bank.snapshot().retained_bytes;
    let mut validation_credit = validation_bank.reserve(512, 0, 0).unwrap();
    let legacy_credit = Arc::new(RepositoryReusableValidationCredit {
        _rows: validation_credit.split_retained_bytes(64).unwrap(),
        _paths: Arc::new(validation_credit.split_retained_bytes(64).unwrap()),
    });
    legacy_validation.retain_selection_credit(legacy_credit.clone());
    let reusable = Arc::downgrade(&legacy_credit);
    drop(legacy_credit);
    assert_eq!(
        validation_bank.snapshot().retained_bytes,
        validation_baseline + 512
    );
    let accepted_dynamic = {
        let state = actor.state.lock().unwrap();
        let active = state.active.as_ref().unwrap();
        cloned_epoch_dynamic_storage(
            active
                .entries
                .iter()
                .filter(|entry| selected.iter().any(|request| request.id == entry.request.id)),
        )
        .unwrap()
    };
    actor
        .accept(
            fixture.token,
            &selected,
            RepositoryAcceptanceValidation {
                rows: vec![general_validation, legacy_validation],
                construction_credit: Some(validation_credit.split_retained_bytes(384).unwrap()),
            },
        )
        .unwrap();
    assert!(general_observations.upgrade().is_none());
    assert!(reusable.upgrade().is_some());
    assert_eq!(
        validation_bank.snapshot().retained_bytes,
        validation_baseline + 128
    );
    {
        let state = actor.state.lock().unwrap();
        assert_eq!(state.accepted.len(), 2);
        assert_eq!(state.accepted_roots.len(), 1);
        let controls = state.accepted.len() * 128 + 256;
        let owned_paths = state
            .accepted
            .iter()
            .map(|row| match &row.success {
                RepositoryMaterializationSuccess::Immutable { generation_root, .. } => {
                    generation_root.capacity()
                }
                RepositoryMaterializationSuccess::Local => 0,
            })
            .sum::<usize>();
        assert!(owned_paths < accepted_dynamic);
        let charged = state
            .accepted_roots_credit
            .as_ref()
            .unwrap()
            .retained_bytes_for_test();
        assert_eq!(
            charged,
            state.accepted.capacity() * std::mem::size_of::<AcceptedRepository>()
                + state.accepted_roots.capacity() * std::mem::size_of::<RetainedRepositoryRoot>()
                + controls
                + owned_paths,
        );
        assert!(
            charged
                < 4 * state.accepted.len()
                    * (std::mem::size_of::<AcceptedRepository>()
                        + std::mem::size_of::<RetainedRepositoryRoot>())
                    + controls
                    + accepted_dynamic
        );
        assert!(state.accepted_roots.iter().any(|row| {
            row.observation_instance == instance
                && row
                    .root
                    .same_owner(&RetainedRootOwner::Physical(prior_root.clone()))
                && row.guard.is_some()
        }));
    }
    drop(prior_root);
    let next = actor.begin().unwrap();
    let observations = std::cell::Cell::new(0);
    actor
        .validate(next, &mut |demand, root| {
            assert_eq!(demand, &legacy_demand);
            assert!(root.is_none());
            observations.set(observations.get() + 1);
            missing.clone()
        })
        .unwrap();
    assert_eq!(observations.get(), 1);
    assert!(actor.selected_epoch(next, &[legacy]).is_ok());
    assert!(matches!(
        actor.selected_epoch(next, &[terminal.clone()]),
        Err(RepositorySessionError::UnknownSelection(repo)) if repo == terminal.id.canonical_repo
    ));
    actor.discard(next).unwrap();
    drop(selected);
    drop(command);
    drop(terminal);
    fixture.sources.clear();
    fixture.results =
        RepositoryMaterializationResultEpoch::new(fixture.actor.workspace().clone(), []).unwrap();
    assert_eq!(
        fixture.bank.snapshot().backing_bytes,
        SEALED_MEDIUM_ARCHIVE + SEALED_MIN_ARCHIVE + PROCESS,
        "B's native history keeps both sealed Archive source roots after their rows and controllers retire"
    );
    assert_eq!(
        fixture.bank.snapshot().native_fds,
        4,
        "three data roots and one reader; no setup namespaces or mount tokens"
    );
    let Fixture {
        actor,
        bank,
        retained_baseline,
        scope,
        runtime,
        executor,
        sources,
        results,
        command,
        _workspace,
        token: _,
        source_quota: _,
        executor_quota: _,
    } = fixture;
    drop(actor);
    assert_eq!(
        validation_bank.snapshot().retained_bytes,
        validation_baseline
    );
    drop((
        scope, runtime, executor, sources, results, command, _workspace,
    ));
    assert_eq!(
        bank.snapshot().backing_bytes,
        PROCESS,
        "B's data root itself has no history/dependency edge"
    );
    assert_eq!(bank.snapshot().native_fds, 2);
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut reader, &mut bytes).unwrap();
    assert_eq!(bytes, b"xx");
    drop(reader);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(bank.snapshot().backing_bytes, 0);
    assert_eq!(bank.snapshot().retained_bytes, retained_baseline);
}

#[test]
#[ignore = "actual claimed selected roots, complete-set prelaunch refusal; finite native supervisor required"]
fn native_selected_execute_refuses_omitted_declared_source_before_helper() {
    for case in 0..3 {
        let mut fixture = Fixture::new(false);
        let operation = fixture.operation(case == 0);
        let command = fixture.command.take().unwrap();
        let request = command
            .request(
                fixture.executor.reservation(),
                operation,
                &fixture.scope,
                &|| true,
            )
            .unwrap();
        let mut selected = fixture.sources.clone();
        let results = if case == 2 {
            let mut entries = fixture
                .actor
                .state
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .entries
                .clone();
            entries[1].result = RepositoryMaterializationResult::MaterializationError {
                generation: RepositoryMaterializationGeneration(2),
                message: "stale selected result".into(),
            };
            RepositoryMaterializationResultEpoch::new(fixture.actor.workspace().clone(), entries)
                .unwrap()
        } else {
            fixture.results.clone()
        };
        if case == 1 {
            let mut foreign = (*selected[0]).clone();
            foreign.repo_spec.rule_id.rule_name = "different_spec".into();
            selected[0] = Arc::new(foreign);
        }
        let before = fixture.bank.snapshot().peak_native_fds;
        let refused = fixture.runtime.block_on(fixture.actor.execute_workspace(
            fixture.token,
            command,
            request,
            &selected,
            &results,
            &fixture.scope,
            &|| true,
        ));
        assert!(matches!(refused, Err(PhysicalRootError::Reservation)));
        assert_eq!(
            fixture.bank.snapshot().peak_native_fds,
            before,
            "case {case} must fail before helper admission"
        );
        let bank = fixture.bank.clone();
        let baseline = fixture.retained_baseline;
        drop((selected, results, fixture));
        assert_eq!(bank.snapshot().native_fds, 0);
        assert_eq!(bank.snapshot().backing_bytes, 0);
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }
}

#[test]
#[ignore = "actual normal selected execution then same-token association replacement; finite native supervisor required"]
fn native_selected_execute_rechecks_unused_source_after_actual_record_before_publication() {
    let mut fixture = Fixture::new(false);
    let operation = fixture.operation(false);
    let command = fixture.command.take().unwrap();
    let request = command
        .request(
            fixture.executor.reservation(),
            operation,
            &fixture.scope,
            &|| true,
        )
        .unwrap();
    let called = std::cell::Cell::new(false);
    let refused =
        fixture
            .runtime
            .block_on(fixture.actor.execute_workspace_with_recheck_hook_for_test(
                fixture.token,
                command,
                request,
                &fixture.sources,
                &fixture.results,
                &fixture.scope,
                &|| true,
                |private| {
                    let t = private
                        .epoch()
                        .transcripts()
                        .unwrap()
                        .iter()
                        .find(|t| t.reservation() == fixture.executor.reservation())
                        .unwrap();
                    assert_eq!(t.records().len(), 1);
                    let slug_bzlmod_v2::RepositoryWorkspaceResult::Execute(result) =
                        t.records()[0].result()
                    else {
                        panic!("actual private record")
                    };
                    assert_eq!(result.stdout(), b"alpha|tool|x");
                    assert_eq!(result.return_code(), 7);
                    called.set(true);
                    fixture.actor.replace_source_identity_for_test(
                        fixture.token,
                        &fixture.sources[1].id.canonical_repo,
                    );
                },
            ));
    assert!(called.get());
    assert!(matches!(refused, Err(PhysicalRootError::Reservation)));
    assert!(fixture.actor.session_is_active(fixture.token));
    assert!(
        fixture
            .actor
            .state
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .all(|e| e.request.id.canonical_repo != *fixture.executor.reservation().repository()),
        "the privately completed executor must not become a materialized success"
    );
}

#[test]
#[ignore = "installed helper and rolling layered Process root"]
fn native_layered_executor_retains_history_and_rolls_same_root() {
    let mut fixture = Fixture::new_with_backings(false, true, true);
    let operation = fixture.operation(false);
    let before = fixture.bank.snapshot().backing_bytes;
    fixture.execute(operation.clone());
    assert_eq!(
        fixture.bank.snapshot().backing_bytes,
        before + fixture.executor_quota - 256 * 1024
    );
    let command = fixture.command.take().unwrap();
    let write = command
        .request(
            fixture.executor.reservation(),
            RepositoryWorkspaceOperation::File {
                path: "data".into(),
                body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(&b"private"[..])),
                mode: 0o640,
            },
            &fixture.scope,
            &|| true,
        )
        .unwrap();
    fixture.command = Some(
        command
            .apply(
                write,
                &fixture.runtime,
                &crate::runtime::ArchiveDistdirPolicy::default(),
                &fixture.scope,
                &|| true,
            )
            .unwrap(),
    );
    fixture.execute(operation);
    let command = fixture.command.take().unwrap();
    let retirement = command.retirement_observer();
    let transcript = command
        .epoch()
        .transcripts()
        .unwrap()
        .iter()
        .find(|transcript| transcript.reservation() == fixture.executor.reservation())
        .unwrap();
    assert_eq!(transcript.records().len(), 4);
    for (index, stdout) in [
        (1, b"alpha|tool|x".as_slice()),
        (3, b"alpha|tool|xx".as_slice()),
    ] {
        let slug_bzlmod_v2::RepositoryWorkspaceResult::Execute(result) =
            transcript.records()[index].result()
        else {
            panic!("expected actual Execute record");
        };
        assert_eq!(result.return_code(), 7);
        assert_eq!(result.stdout(), stdout);
    }
    let terminal = materialization(&command, fixture.executor.reservation(), &spec());
    let (command, sealed) = fixture
        .runtime
        .block_on(command.finalize_workspace(terminal, &fixture.scope, &|| true))
        .unwrap();
    assert_eq!(
        sealed.root().state().mode(),
        slug_bzlmod_v2::RepositoryWorkspaceMode::Process
    );
    let mut reader = sealed
        .root()
        .open_member("data", &fixture.scope, &|| true)
        .unwrap();
    let mut value = Vec::new();
    std::io::Read::read_to_end(&mut reader, &mut value).unwrap();
    assert_eq!(value, b"private");
    fixture.actor.discard(fixture.token).unwrap();
    drop((sealed, command));
    assert!(retirement.wait_until(fixture.scope.cleanup_deadline()));
    assert_eq!(fixture.bank.snapshot().native_fds, 2);
    drop(reader);
    drop(retirement);
    let bank = fixture.bank.clone();
    let baseline = fixture.retained_baseline;
    drop(fixture);
    assert_eq!(bank.snapshot().backing_bytes, 0);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
#[ignore = "installed helper, deleted layered Archive history and Process refusal"]
fn native_layered_executor_charges_deleted_history_before_process() {
    let mut fixture = Fixture::new_with_backings(false, false, true);
    let operation = fixture.operation(false);
    let command = fixture.command.take().unwrap();
    let retirement = command.retirement_observer();
    let size = (PROCESS + 1) as usize;
    let producer = fixture.bank.reserve(2 * size + 4096, 0, 0).unwrap();
    let mut command = command;
    for operation in [
        RepositoryWorkspaceOperation::File {
            path: "retired".into(),
            body: slug_bzlmod_v2::RepositoryWorkspaceBody::from_arc(Arc::from(vec![b'x'; size])),
            mode: 0o644,
        },
        RepositoryWorkspaceOperation::Delete("retired".into()),
    ] {
        let request = command
            .request(
                fixture.executor.reservation(),
                operation,
                &fixture.scope,
                &|| true,
            )
            .unwrap();
        command = command
            .apply(
                request,
                &fixture.runtime,
                &crate::runtime::ArchiveDistdirPolicy::default(),
                &fixture.scope,
                &|| true,
            )
            .unwrap();
    }
    drop(producer);
    let before = fixture.bank.snapshot().backing_bytes;
    assert!(matches!(
        command.request(
            fixture.executor.reservation(),
            operation,
            &fixture.scope,
            &|| true
        ),
        Err(PhysicalRootError::Protocol(
            slug_bzlmod_v2::RepositoryWorkspaceError::RetentionLimit
        ))
    ));
    assert_eq!(fixture.bank.snapshot().backing_bytes, before);
    let terminal = materialization(&command, fixture.executor.reservation(), &spec());
    let (command, sealed) = fixture
        .runtime
        .block_on(command.finalize_workspace(terminal, &fixture.scope, &|| true))
        .unwrap();
    assert_eq!(
        sealed.root().state().mode(),
        slug_bzlmod_v2::RepositoryWorkspaceMode::Archive
    );
    assert!(sealed.root().state().entry("retired").is_none());
    fixture.actor.discard(fixture.token).unwrap();
    drop((sealed, command));
    assert!(retirement.wait_until(fixture.scope.cleanup_deadline()));
    drop(retirement);
    let bank = fixture.bank.clone();
    let baseline = fixture.retained_baseline;
    drop(fixture);
    assert_eq!(bank.snapshot().backing_bytes, 0);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}
