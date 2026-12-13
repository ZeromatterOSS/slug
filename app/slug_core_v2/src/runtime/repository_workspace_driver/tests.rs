use std::time::Duration;
use std::time::Instant;

use super::*;
use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
use crate::runtime::repository_physical_root::RepositoryRootResources;

fn bank() -> Arc<RepositoryRootResources> {
    RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(512 * 1024 * 1024, 512, 8 * 1024 * 1024 * 1024).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn terminal_handoff_resumes_with_the_exact_permit_and_cleans_up_after_cancellation() {
    let scope = source_service::SourceServiceScope::new_installed_command(
        NormalizedAbsolutePath::new("/terminal-handoff").unwrap(),
        source_service::SourceServiceLimits::default(),
        source_service::SourceWorkBudget::staged_cquery_qualification(),
        bank(),
        source_service::InstalledCommandClock::BootstrapBuild,
    )
    .unwrap();
    let handoff = TerminalSourceHandoff::default();
    let terminal_deadline = command_attempt_source_work(Some(&scope), &handoff, async {
        assert!(scope.terminal_permit().is_none());
        let work = Duration::from_secs(1_679);
        let start = Instant::now();
        let permit = scope
            .admit_terminal(std::num::NonZeroUsize::new(1_379).unwrap())
            .unwrap();
        assert!((start + work..=Instant::now() + work).contains(&permit.work_deadline()));
        handoff.enter(permit.clone()).await?;
        assert!(scope.terminal_permit().is_some());
        assert_eq!(scope.work_deadline(), permit.work_deadline());
        assert_eq!(
            scope.check_acquisition(),
            Err(source_service::SourceServiceError::AcquisitionClosed)
        );
        Ok(permit.cleanup_deadline())
    })
    .await
    .unwrap();
    assert!(scope.terminal_permit().is_none());

    scope.cancel();
    command_source_cleanup_with_terminal(Some(&scope), handoff.permit(), async {
        assert_eq!(scope.cleanup_deadline(), terminal_deadline);
        Ok(())
    })
    .await
    .unwrap();
}

fn limits() -> slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits {
    slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(
        128,
        16 * 1024 * 1024,
        1024 * 1024 * 1024,
    )
    .unwrap()
}
fn scoped(workspace: &std::path::Path) -> WorkspaceRuntime {
    scoped_for(workspace, Duration::from_secs(26))
}
fn scoped_for(workspace: &std::path::Path, work: Duration) -> WorkspaceRuntime {
    let workspace = NormalizedAbsolutePath::new(workspace.canonicalize().unwrap()).unwrap();
    let deadline = Instant::now() + work;
    let scope = source_service::SourceServiceScope::new_for_test(
        workspace.clone(),
        deadline,
        deadline + Duration::from_secs(1),
        source_service::SourceServiceLimits::default(),
    )
    .unwrap();
    WorkspaceRuntime::new_with_source_services(
        workspace.as_path(),
        crate::runtime::ProcessHostOwner::native(),
        source_service::WorkspaceSourceServices::Diagnostic(scope),
    )
    .unwrap()
}

fn original_workspace(source: &str, member: &str) -> (tempfile::TempDir, BzlmodCommandPolicyKey) {
    // Use the existing authentic original/archive fixture's declared builtin
    // prerequisites. Nothing replaces or injects its mapping producer.
    use crate::runtime::dice::tests::configured_test_command_policy;
    use crate::runtime::dice::tests::configured_test_module;
    use crate::runtime::dice::tests::general_repository_archive_tests::BUILTIN_MODULE_PREREQUISITES;
    let workspace = tempfile::tempdir().unwrap();
    let policy = configured_test_command_policy(workspace.path());
    let mut module = configured_test_module(
        "module(name='general_process_fixture')\ne=use_extension('//:ext.bzl','ext')\nuse_repo(e, proof='proof')\n",
    );
    for (name, version) in BUILTIN_MODULE_PREREQUISITES {
        let relative = format!(".general_test_modules/{name}");
        let directory = workspace.path().join(&relative);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("MODULE.bazel"),
            format!("module(name='{name}',version='{version}')\n"),
        )
        .unwrap();
        module.push_str(&format!(
            "local_path_override(module_name='{name}',path='{relative}')\n"
        ));
        if matches!(
            *name,
            "bazel_features" | "rules_apple" | "rules_swift" | "abseil-cpp"
        ) {
            module.push_str(&format!("bazel_dep(name='{name}',version='{version}')\n"));
        }
    }
    std::fs::write(workspace.path().join("MODULE.bazel"), module).unwrap();
    std::fs::write(
        workspace.path().join("BUILD.bazel"),
        format!("filegroup(name='use', srcs=['@proof//:{member}'])\n"),
    )
    .unwrap();
    std::fs::write(workspace.path().join("ext.bzl"), source).unwrap();
    (workspace, policy)
}

#[test]
fn unretired_queued_owner_refuses_cleanup_and_keeps_session_busy() {
    let workspace = tempfile::tempdir().unwrap();
    let mut runtime = scoped_for(workspace.path(), Duration::from_millis(500));
    let resources = bank();
    let baseline = resources.snapshot().retained_bytes;
    runtime
        .enable_general_repository_workspaces_for_test(resources.clone(), limits())
        .unwrap();
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let command = guard
        .command
        .as_mut()
        .unwrap()
        .workspace_progress
        .as_mut()
        .unwrap()
        .command
        .take()
        .unwrap();
    let observer = command.retirement_observer();
    let (send, receive) = tokio::sync::oneshot::channel();
    assert!(send.send(command).is_ok());
    let refused = guard.abort::<()>(refusal("primary cancellation"));
    assert!(refused.is_err());
    assert!(!observer.wait_until(Instant::now()));
    assert!(matches!(
        runtime.native_demand_sessions.state.lock().unwrap().phase,
        NativeDemandLeasePhase::Open { .. }
    ));
    assert!(
        !runtime
            .native_demand_sessions
            .take_trace()
            .contains(&NativeDemandTestTrace::LeaseClosed)
    );
    drop(receive);
    assert!(observer.wait_until(Instant::now() + Duration::from_secs(1)));
    drop(observer);
    drop(guard);
    drop(runtime);
    assert_eq!(resources.snapshot().retained_bytes, baseline);
    assert_eq!(resources.snapshot().native_fds, 0);
}

#[test]
fn generic_policy_is_disabled_by_default_and_scopes_native_commands_without_replacing_acquisition()
{
    let workspace = tempfile::tempdir().unwrap();
    let mut runtime =
        WorkspaceRuntime::new(workspace.path(), crate::runtime::ProcessHostOwner::native())
            .unwrap();
    assert_eq!(
        runtime.repository_workspace_policy(),
        slug_bzlmod_v2::RepositoryWorkspaceExecutionPolicy::Disabled
    );
    assert!(runtime.source_scope.is_none());
    let mut disabled = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    assert!(disabled.command().command_source_scope().is_none());
    disabled.discard().unwrap();
    drop(disabled);
    let resources = bank();
    runtime
        .enable_general_repository_workspaces_for_test(resources.clone(), limits())
        .unwrap();
    assert_eq!(
        runtime.repository_workspace_policy(),
        slug_bzlmod_v2::RepositoryWorkspaceExecutionPolicy::LinuxReadOnlyHostV1
    );
    let mut leases = Vec::new();
    let mut scopes = Vec::new();
    for _ in 0..2 {
        let mut guard = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        let scope = guard.command().command_source_scope().unwrap().clone();
        assert!(guard.command().owns_command_scope);
        assert!(
            runtime.source_scope.is_none(),
            "permanent Native acquisition owner must stay unscoped"
        );
        assert!(Arc::ptr_eq(
            &scope,
            &runtime
                .repository_materializer
                .command_source_scope(guard.command().repository_session)
                .unwrap()
                .unwrap()
        ));
        assert!(scopes.iter().all(|old| !Arc::ptr_eq(old, &scope)));
        assert_eq!(scope.snapshot().source_attempts, 0);
        scope
            .charge(source_service::SourceCounter::SourceAttempts, 1)
            .unwrap();
        guard.begin_attempt().unwrap();
        let (policy, epoch) = runtime.runtime.block_on(async {
            let mut updater = runtime
                .dice
                .updater_with_data(guard.attempt_user_computation_data().unwrap());
            guard.inject_attempt(&mut updater).unwrap();
            let mut transaction = runtime.request_revision.commit(updater).await;
            let workspace = runtime.repository_materializer.workspace().clone();
            (
                transaction
                    .compute(&slug_bzlmod_v2::RepositoryWorkspaceExecutionPolicyKey::new(
                        workspace.clone(),
                    ))
                    .await
                    .unwrap(),
                transaction
                    .compute(&slug_bzlmod_v2::RepositoryWorkspaceObservationKey::new(
                        workspace,
                    ))
                    .await
                    .unwrap(),
            )
        });
        assert_eq!(
            policy,
            slug_bzlmod_v2::RepositoryWorkspaceExecutionPolicy::LinuxReadOnlyHostV1
        );
        assert!(epoch.transcripts().unwrap().is_empty());
        assert!(!leases.contains(&epoch.lease().unwrap()));
        leases.push(epoch.lease().unwrap());
        guard.discard().unwrap();
        assert_eq!(
            scope.check(),
            Err(source_service::SourceServiceError::Cancelled)
        );
        scopes.push(scope);
    }
}

#[test]
fn diagnostic_command_scope_keeps_the_original_owner_without_refresh() {
    let workspace = tempfile::tempdir().unwrap();
    let mut runtime = scoped(workspace.path());
    let original = runtime.source_scope.as_ref().unwrap().clone();
    runtime
        .enable_general_repository_workspaces_for_test(bank(), limits())
        .unwrap();
    for _ in 0..2 {
        let mut guard = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        assert!(!guard.command().owns_command_scope);
        assert!(Arc::ptr_eq(
            guard.command().command_source_scope().unwrap(),
            &original
        ));
        guard.discard().unwrap();
        original.check().unwrap();
    }
}

#[test]
fn native_command_cancellation_interrupts_pending_work_and_drains_with_original_cleanup_clock() {
    let workspace = tempfile::tempdir().unwrap();
    let mut runtime =
        WorkspaceRuntime::new(workspace.path(), crate::runtime::ProcessHostOwner::native())
            .unwrap();
    let resources = bank();
    let baseline = resources.snapshot().retained_bytes;
    runtime
        .enable_general_repository_workspaces_for_test(resources.clone(), limits())
        .unwrap();
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let scope = guard.command().command_source_scope().unwrap().clone();
    let cleanup = scope.cleanup_deadline();
    let args_a = super::super::source_execution::RequestArgsContext::new(Some(scope.as_ref()));
    assert!(!slug_build_api_v2::ArgsDirectoryContext::is_cancelled(
        &args_a
    ));
    let result: Result<(), _> = runtime.runtime.block_on(async {
        let cancel = scope.clone();
        let task = tokio::spawn(async move {
            tokio::task::yield_now().await;
            cancel.cancel();
        });
        let result = command_source_work(Some(&scope), std::future::pending()).await;
        task.await.unwrap();
        result
    });
    assert!(matches!(
        result,
        Err(NativeDemandSessionError::SourceService(
            source_service::SourceServiceError::Cancelled
        ))
    ));
    runtime
        .runtime
        .block_on(command_source_cleanup(Some(&scope), async { Ok(()) }))
        .unwrap();
    assert_eq!(scope.cleanup_deadline(), cleanup);
    assert_eq!(
        scope.check(),
        Err(source_service::SourceServiceError::Cancelled)
    );
    assert!(slug_build_api_v2::ArgsDirectoryContext::is_cancelled(
        &args_a
    ));
    guard.discard().unwrap();
    drop(guard);
    let mut next = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    assert!(!Arc::ptr_eq(
        &scope,
        next.command().command_source_scope().unwrap()
    ));
    next.command().check_source_scope().unwrap();
    let args_b = super::super::source_execution::RequestArgsContext::new(
        next.command().command_source_scope().map(Arc::as_ref),
    );
    assert!(!slug_build_api_v2::ArgsDirectoryContext::is_cancelled(
        &args_b
    ));
    assert!(slug_build_api_v2::ArgsDirectoryContext::is_cancelled(
        &args_a
    ));
    drop(args_b);
    next.discard().unwrap();
    drop(next);
    drop(args_a);
    drop(scope);
    drop(runtime);
    assert_eq!(resources.snapshot().retained_bytes, baseline);
    assert_eq!(resources.snapshot().native_fds, 0);
    assert_eq!(resources.snapshot().backing_bytes, 0);
}

#[test]
fn enabled_policy_rejects_legacy_realizations_in_complete_frontier_before_setup() {
    use slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan;
    use slug_bzlmod_v2::RepositoryFilesystemCallId;
    use slug_bzlmod_v2::RepositoryFilesystemOperation;
    use slug_bzlmod_v2::RepositoryFilesystemRecord;
    use slug_bzlmod_v2::RepositoryFilesystemRequest;
    use slug_bzlmod_v2::RepositoryFilesystemResult;
    let workspace = tempfile::tempdir().unwrap();
    let mut runtime =
        WorkspaceRuntime::new(workspace.path(), crate::runtime::ProcessHostOwner::native())
            .unwrap();
    let resources = bank();
    runtime
        .enable_general_repository_workspaces_for_test(resources.clone(), limits())
        .unwrap();
    let owner = physical_root_owner_for_test();
    let spec = Arc::new(slug_bzlmod_v2::RepoSpec {
        rule_id: slug_bzlmod_v2::RepoRuleId {
            bzl_file: slug_identity_v2::CanonicalLabel::parse("@@//:rules.bzl").unwrap(),
            rule_name: "ordinary".into(),
        },
        attributes: Arc::new(SmallMap::new()),
    });
    let prefix = GeneratedRepositoryFileEffectPlan::builder().finish();
    let operation = RepositoryFilesystemOperation::Delete("old".into());
    let legacy = Arc::new(RepositoryFilesystemRequest::new(
        RepositoryFilesystemCallId::new(owner.clone(), 0, 0),
        "legacy".into(),
        operation.clone(),
        prefix.clone(),
    ));
    let transcript = RepositoryFilesystemTranscript::empty()
        .append(RepositoryFilesystemRecord::new(
            legacy,
            RepositoryFilesystemResult::Delete(false),
        ))
        .unwrap();
    let realization = slug_bzlmod_v2::RepositoryFilesystemRealization::new(
        1,
        owner.clone(),
        0,
        transcript,
        prefix.with_operation(&operation).unwrap(),
    )
    .unwrap();
    for kind in [
        RepositoryMaterializationKind::GeneratedFileEffects(prefix),
        RepositoryMaterializationKind::GeneratedFilesystemEffects(realization),
    ] {
        let mut guard = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        let normalized = runtime.repository_materializer.workspace().clone();
        let key = Arc::new(
            slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey::new(
                normalized.clone(),
                owner.clone(),
                slug_identity_v2::CanonicalRepoName::new("claimed").unwrap(),
                0,
            )
            .unwrap(),
        );
        let reserve =
            slug_bzlmod_v2::RepositoryWorkspaceReservationDemand::new(key, spec.clone()).unwrap();
        let terminal = RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: normalized,
                canonical_repo: slug_identity_v2::CanonicalRepoName::new("legacy").unwrap(),
            },
            repo_spec: (*spec).clone(),
            kind,
        };
        let need = slug_bzlmod_v2::SourcePreparationNeeds::repository_workspace_reservation(
            Arc::new(reserve),
        )
        .try_union(&slug_bzlmod_v2::SourcePreparationNeeds::repository(
            terminal,
        ))
        .unwrap();
        let before = resources.snapshot();
        assert!(guard.progress(&need).is_err());
        assert!(
            guard
                .command()
                .current_workspace_epoch()
                .transcripts()
                .unwrap()
                .is_empty()
        );
        assert_eq!(resources.snapshot().native_fds, 0);
        assert_eq!(resources.snapshot().peak_native_fds, before.peak_native_fds);
        assert_eq!(resources.snapshot().backing_bytes, 0);
        guard.discard().unwrap();
    }
}

#[test]
fn staged_graph_retry_limits_reservations_after_validating_the_full_frontier() {
    use std::num::NonZeroUsize;

    use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
    use slug_bzlmod_v2::SourcePreparationNeeds;
    use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;

    let workspace = tempfile::tempdir().unwrap();
    let mut runtime =
        WorkspaceRuntime::new(workspace.path(), crate::runtime::ProcessHostOwner::native())
            .unwrap();
    let resources = bank();
    let policy = limits();
    runtime
        .enable_general_repository_workspaces_for_test(
            resources.clone(),
            slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(
                2,
                policy.metadata_bytes(),
                policy.archive_body_bytes(),
            )
            .unwrap(),
        )
        .unwrap();
    runtime.enable_repository_writer_stages_for_test(
        NonZeroUsize::new(1).unwrap(),
        NonZeroUsize::new(3).unwrap(),
        source_service::SourceServiceLimits::default().into(),
        false,
    );
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let normalized = runtime.repository_materializer.workspace();
    let owner = physical_root_owner_for_test();
    let spec = Arc::new(slug_bzlmod_v2::RepoSpec {
        rule_id: slug_bzlmod_v2::RepoRuleId {
            bzl_file: slug_identity_v2::CanonicalLabel::parse("@@//:ext.bzl").unwrap(),
            rule_name: "ordinary".into(),
        },
        attributes: Arc::new(SmallMap::new()),
    });
    let reservation = |root: &NormalizedAbsolutePath, name, ordinal| {
        let key = RepositoryWorkspaceStableKey::new(
            root.clone(),
            owner.clone(),
            slug_identity_v2::CanonicalRepoName::new(name).unwrap(),
            ordinal,
        )
        .unwrap();
        SourcePreparationNeeds::repository_workspace_reservation(Arc::new(
            RepositoryWorkspaceReservationDemand::new(Arc::new(key), spec.clone()).unwrap(),
        ))
    };
    let first = reservation(normalized, "first", 0);
    let second = reservation(normalized, "second", 1);
    let third = reservation(normalized, "third", 2);
    let remaining = second.try_union(&third).unwrap();
    let offered = first.try_union(&remaining).unwrap();
    let foreign = NormalizedAbsolutePath::new(normalized.as_path().join("foreign")).unwrap();
    let malformed = offered
        .try_union(&reservation(&foreign, "foreign", 3))
        .unwrap();
    assert!(matches!(
        guard.progress_graph_retry(&malformed),
        Err(NativeDemandSessionError::Computation(error))
            if error.to_string() == "foreign workspace reservation demand"
    ));
    assert!(
        guard
            .command()
            .current_workspace_epoch()
            .transcripts()
            .unwrap()
            .is_empty()
    );

    for (needs, expected) in [(&offered, 1), (&remaining, 2)] {
        assert!(matches!(
            guard.progress_graph_retry(needs).unwrap(),
            NativeDemandProgress::Workspaces
        ));
        let transcripts = guard
            .command()
            .current_workspace_epoch()
            .transcripts()
            .unwrap();
        assert_eq!(transcripts.len(), expected);
        assert!(
            transcripts
                .iter()
                .all(|transcript| transcript.records().is_empty())
        );
        assert_eq!(resources.snapshot().backing_bytes, 0);
    }
    assert!(matches!(
        guard.progress_graph_retry(&third),
        Err(NativeDemandSessionError::Computation(error))
            if error.to_string() == "workspace demand count exceeds policy"
    ));
    let command = guard.command();
    let epoch = command.current_workspace_epoch();
    let ledger = &command.workspace_input_ledger;
    assert!(
        ledger
            .prepare_workspace_handoff(epoch, normalized, &third)
            .unwrap()
            .1
    );
    assert!(
        !ledger
            .prepare_workspace_handoff(epoch, normalized, &remaining)
            .unwrap()
            .1
    );
    guard.discard().unwrap();
}

#[test]
fn combined_root_frontier_exact_capacity_and_plus_one_precede_native_setup() {
    use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
    use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;
    let workspace = tempfile::tempdir().unwrap();
    let mut runtime = scoped(workspace.path());
    let resources = bank();
    let baseline = resources.snapshot().retained_bytes;
    runtime
        .enable_general_repository_workspaces_for_test(
            resources.clone(),
            slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(
                2,
                16 * 1024 * 1024,
                1024 * 1024 * 1024,
            )
            .unwrap(),
        )
        .unwrap();
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let progress = guard.command().workspace_progress.as_ref().unwrap();
    let lease = progress.source_epoch.lease().unwrap();
    // Only a genuine mapping producer supplies this source request. No native
    // root, source state, claim or completion is fabricated for capacity tests.
    let source = workspace_source_request_for_test(workspace.path(), lease);
    let owner = physical_root_owner_for_test();
    let spec = Arc::new(slug_bzlmod_v2::RepoSpec {
        rule_id: slug_bzlmod_v2::RepoRuleId {
            bzl_file: slug_identity_v2::CanonicalLabel::parse("@@//:ext.bzl").unwrap(),
            rule_name: "ordinary".into(),
        },
        attributes: Arc::new(SmallMap::new()),
    });
    let reservation = |name: &str, ordinal| {
        slug_bzlmod_v2::SourcePreparationNeeds::repository_workspace_reservation(Arc::new(
            RepositoryWorkspaceReservationDemand::new(
                Arc::new(
                    RepositoryWorkspaceStableKey::new(
                        runtime.repository_materializer.workspace().clone(),
                        owner.clone(),
                        slug_identity_v2::CanonicalRepoName::new(name).unwrap(),
                        ordinal,
                    )
                    .unwrap(),
                ),
                spec.clone(),
            )
            .unwrap(),
        ))
    };
    let exact = slug_bzlmod_v2::SourcePreparationNeeds::source_snapshot(source)
        .try_union(&reservation("first", 0))
        .unwrap();
    let overflow = exact.try_union(&reservation("second", 1)).unwrap();
    let before = resources.snapshot();
    progress
        .preflight_root_capacity(
            runtime.repository_materializer.workspace(),
            &exact,
            native::WorkspaceDispatch::Standard,
        )
        .unwrap();
    assert!(matches!(
        guard.progress(&overflow),
        Err(NativeDemandSessionError::Computation(error))
            if error.to_string() == "combined source root count exceeds policy"
    ));
    let progress = guard.command().workspace_progress.as_ref().unwrap();
    assert!(progress.source_epoch.states().unwrap().is_empty());
    assert!(
        guard
            .command()
            .current_workspace_epoch()
            .transcripts()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        runtime.native_demand_sessions.workspace_stage(),
        "frontier_preflight"
    );
    let after = resources.snapshot();
    assert_eq!(after.retained_bytes, before.retained_bytes);
    assert_eq!(after.native_fds, 0);
    assert_eq!(after.peak_native_fds, before.peak_native_fds);
    assert_eq!(after.backing_bytes, 0);
    assert_eq!(after.peak_backing_bytes, before.peak_backing_bytes);
    guard.discard().unwrap();
    drop(guard);
    drop(runtime);
    assert_eq!(resources.snapshot().retained_bytes, baseline);
}

#[test]
fn queued_and_refused_result_delivery_keep_retirement_armed_until_command_drop() {
    for queued in [true, false] {
        let workspace = tempfile::tempdir().unwrap();
        let mut runtime = scoped(workspace.path());
        let resources = bank();
        let baseline = resources.snapshot().retained_bytes;
        runtime
            .enable_general_repository_workspaces_for_test(resources.clone(), limits())
            .unwrap();
        let mut guard = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        let command = guard
            .command
            .as_mut()
            .unwrap()
            .workspace_progress
            .as_mut()
            .unwrap()
            .command
            .take()
            .unwrap();
        let observer = command.retirement_observer();
        let (send, receive) = tokio::sync::oneshot::channel();
        if queued {
            assert!(send.send(command).is_ok());
            assert!(!observer.wait_until(Instant::now()));
            drop(receive);
        } else {
            drop(receive);
            let refused = send.send(command).err().unwrap();
            assert!(!observer.wait_until(Instant::now()));
            drop(refused);
        }
        assert!(observer.wait_until(Instant::now() + Duration::from_secs(1)));
        drop(observer);
        guard.discard().unwrap();
        drop(guard);
        drop(runtime);
        assert_eq!(resources.snapshot().retained_bytes, baseline);
        assert_eq!(resources.snapshot().native_fds, 0);
        assert_eq!(resources.snapshot().backing_bytes, 0);
    }
}

const ORIGINAL: &str = r#"
def _repository(ctx):
    print("before")
    root = str(ctx.path("."))
    if not root.startswith("/__slug_repositories__/v1/"): fail("unreserved path")
    ctx.file("root.txt", root, executable=False)
    ctx.file("seed", "seed", executable=False)
    first = ctx.execute(["/usr/bin/python3", "-c", "import pathlib,sys; pathlib.Path('out').write_text('written'); print('first'); sys.exit(7)"], quiet=False)
    if type(first) != "exec_result" or first.return_code != 7: fail("nonzero result")
    print("middle")
    if not ctx.path("out").exists or ctx.read(ctx.path("out")) != "written": fail("actual process tree")
    ctx.template("rendered", ctx.path("out"), {"written": "rendered"}, executable=False)
    if not ctx.delete(ctx.path("out")): fail("actual delete")
    second = ctx.execute(["/usr/bin/python3", "-c", "import pathlib; pathlib.Path('out').write_text(pathlib.Path('rendered').read_text()+'!'); print('second')"])
    if second.return_code != 0 or ctx.read("out") != "rendered!": fail("second tree")
    ctx.file("BUILD.bazel", "exports_files(['out'])", executable=False)
    print("after")
repository = repository_rule(implementation=_repository)
def _extension(ctx):
    repository(name="proof")
ext = module_extension(implementation=_extension)
"#;

#[test]
#[ignore = "actual compiled CLI + original general Starlark + same-root adoption; finite native supervisor required"]
fn native_original_starlark_uses_general_needs_normal_records_and_same_root_adoption() {
    let (workspace, policy) = original_workspace(ORIGINAL, "out");
    let mut runtime =
        WorkspaceRuntime::new(workspace.path(), crate::runtime::ProcessHostOwner::native())
            .unwrap();
    let resources = bank();
    runtime
        .enable_general_repository_workspaces_for_test(resources.clone(), limits())
        .unwrap();
    let mut prior_binding = None;
    for ordinal in 0..2 {
        let accepted = runtime
            .cquery_command_with_bzlmod_inputs(
                "//:use",
                true,
                true,
                policy.clone(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                CommandConfigurationOverlay::new(Arc::from([])),
            )
            .unwrap_or_else(|error| {
                panic!(
                    "original command {ordinal} failed at {}: {error}; source={:?}; native={:?}",
                    runtime.native_demand_sessions.workspace_stage(),
                    runtime.source_scope.as_ref().map(|scope| scope.snapshot()),
                    resources.snapshot()
                )
            });
        assert!(
            accepted.terminal_for_test().as_ref().is_ok(),
            "{:#?}",
            accepted.terminal_for_test()
        );
        assert!(
            runtime
                .native_demand_sessions
                .take_trace()
                .contains(&NativeDemandTestTrace::OrderedFileWriteAdvanced,),
            "the second original File must advance in the first write's frontier"
        );
        let state = runtime.native_demand_sessions.state.lock().unwrap();
        assert!(matches!(state.phase, NativeDemandLeasePhase::Idle));
        let requests = state.accepted.selected.repository_requests();
        let request = requests
            .iter()
            .find(|request| {
                matches!(
                    request.kind,
                    RepositoryMaterializationKind::GeneralWorkspace(_)
                )
            })
            .expect("original generated repository must select GeneralWorkspace");
        let RepositoryMaterializationKind::GeneralWorkspace(realization) = &request.kind else {
            unreachable!()
        };
        let binding = (
            realization.reservation().lease(),
            realization.reservation().instance(),
            realization.reservation().display_root().clone(),
        );
        if let Some((lease, instance, display)) = &prior_binding {
            assert_ne!(lease, &binding.0);
            assert_ne!(instance, &binding.1);
            assert_eq!(display, &binding.2);
        }
        let forwarded = accepted
            .batches_for_test()
            .iter()
            .flat_map(|batch| batch.events())
            .filter_map(|event| match event {
                slug_events_v2::EvaluationEvent::RepositoryExecuteOutput {
                    command_lease,
                    stdout,
                    stderr,
                    ..
                } => Some((*command_lease, stdout.as_ref(), stderr.as_ref())),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            forwarded,
            [(binding.0, b"first\n".as_slice(), b"".as_slice())],
            "quiet=False completion forwards exactly once despite Need retries, and again for a fresh command"
        );
        let original_events = accepted
            .batches_for_test()
            .iter()
            .flat_map(|batch| batch.events())
            .filter_map(|event| match event {
                slug_events_v2::EvaluationEvent::StarlarkPrint { text, .. }
                    if matches!(text.as_str(), "before" | "middle" | "after") =>
                {
                    Some(text.as_str())
                }
                slug_events_v2::EvaluationEvent::RepositoryExecuteOutput { .. } => {
                    Some("first-output")
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            original_events,
            ["before", "first-output", "middle", "after"],
            "original prints and quiet=False output each publish once, in evaluation order, across Need retries and fresh commands"
        );
        // This original callback's batch contains command-fresh process output.
        // No quiet=True-only or file-only event reconciliation policy is changed.
        prior_binding = Some(binding);
        assert!(!realization.reservation().display_root().as_path().exists());
        let mut executes = 0;
        for record in realization.transcript().records() {
            if let slug_bzlmod_v2::RepositoryWorkspaceResult::Execute(result) = record.result() {
                assert_eq!(result.return_code(), if executes == 0 { 7 } else { 0 });
                assert_eq!(
                    result.stdout(),
                    if executes == 0 {
                        b"first\n".as_slice()
                    } else {
                        b"second\n".as_slice()
                    }
                );
                executes += 1;
            }
        }
        assert_eq!(executes, 2);
        let body = |path: &str| match realization
            .final_state()
            .entries()
            .iter()
            .find(|entry| entry.path() == path)
            .unwrap()
            .node()
        {
            slug_bzlmod_v2::RepositoryWorkspaceNode::File(body) => {
                let mut bytes = vec![0; body.len()];
                assert!(body.copy_into(0, &mut bytes));
                bytes
            }
            _ => panic!("regular final file"),
        };
        assert_eq!(body("out"), b"rendered!");
        assert_eq!(
            body("root.txt"),
            realization
                .reservation()
                .display_root()
                .as_path()
                .to_str()
                .unwrap()
                .as_bytes()
        );
        drop(state);
        drop(accepted);
    }
    drop(runtime);
    assert_eq!(resources.snapshot().native_fds, 0);
    assert_eq!(resources.snapshot().backing_bytes, 0);
}

#[test]
#[ignore = "installed native archive helper and original configured graph across acquisition scopes"]
fn configured_original_archives_replay_across_acquisition_stages() {
    assert_configured_workspace_stage(false, false);
}

#[test]
#[ignore = "installed native archive helper and sealed body coverage across writer scopes"]
fn configured_staged_archives_share_verified_pinned_bodies() {
    assert_configured_workspace_stage(false, true);
}

#[test]
#[ignore = "installed Process finalization and Source-linked configured replay across writer scopes"]
fn configured_completed_process_replays_with_source_dependencies() {
    assert_configured_workspace_stage(true, false);
}

fn assert_configured_workspace_stage(process: bool, shared_archive: bool) {
    use std::fs;
    use std::num::NonZeroUsize;

    use crate::runtime::dice::tests::general_repository_archive_tests::write_archive;

    let downloads = tempfile::tempdir().unwrap();
    let first = downloads.path().join("first.tar.xz");
    let second = downloads.path().join("second.tar.xz");
    let inputs: &[u8] = if process {
        b"deps = ['@proof//:process-output', '@proof//:linked-source', '@other//:payload']\n"
    } else {
        b"deps = ['@proof//:payload', '@other//:payload']\n"
    };
    let first_sha = write_archive(
        &first,
        &[
            ("BUILD.bazel", b"exports_files(['payload'])\n"),
            ("inputs.bzl", inputs),
            ("payload", b"first"),
        ],
    );
    let second_sha = if shared_archive {
        fs::copy(&first, &second).unwrap();
        first_sha.clone()
    } else {
        write_archive(
            &second,
            &[
                ("BUILD.bazel", b"exports_files(['payload'])\n"),
                ("payload", b"second"),
            ],
        )
    };
    let first_url = url::Url::from_file_path(first).unwrap();
    let second_url = url::Url::from_file_path(&second).unwrap();
    let process_steps = if process {
        r#"
    ctx.symlink(ctx.path(Label("//data:first.txt")), "linked-source")
    result = ctx.execute(["/usr/bin/python3", "-c", "import pathlib,sys; pathlib.Path('process-output').write_text(pathlib.Path('linked-source').read_text()); print('completed stage process'); sys.exit(7)"], quiet=False)
    if result.return_code != 7: fail("expected recorded nonzero exit")
    ctx.file("BUILD.bazel", "exports_files(['process-output','linked-source'])\n")
"#
    } else {
        ""
    };
    let successor_process_steps = if process {
        r#"
    result = ctx.execute(["/usr/bin/python3", "-c", "import pathlib,sys; pathlib.Path('process-output').write_text(pathlib.Path('linked-successor').read_text()); print('completed successor process'); sys.exit(7)"], quiet=False)
    if result.return_code != 7: fail("expected recorded successor exit")
"#
    } else {
        ""
    };
    let original = format!(
        r#"
def _first(ctx):
    ctx.download_and_extract("{first_url}", sha256="{first_sha}", type="tar.xz")
    ctx.file("original-path", str(ctx.path("payload")))
    ctx.file("source-bytes", ctx.read(Label("//data:first.txt")))
{process_steps}
def _second(ctx):
    ctx.download_and_extract("{second_url}", sha256="{second_sha}", type="tar.xz")
    ctx.file("original-path", str(ctx.path("payload")))
    ctx.symlink(ctx.path(Label("//data:second.txt")), "linked-successor")
    ctx.file("linked-source-bytes", ctx.read("linked-successor"))
    ctx.file("source-bytes", ctx.read(Label("//data:second.txt")))
{successor_process_steps}
first = repository_rule(implementation=_first)
second = repository_rule(implementation=_second)
def _extension(ctx):
    first(name="proof")
    second(name="other")
ext = module_extension(implementation=_extension)
"#
    );
    let (workspace, policy) = original_workspace(&original, "payload");
    let source = workspace.path().join("data");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("BUILD.bazel"), "").unwrap();
    fs::write(source.join("first.txt"), "read by first writer").unwrap();
    fs::write(source.join("second.txt"), "read by successor writer").unwrap();
    let module = workspace.path().join("MODULE.bazel");
    fs::write(
        &module,
        fs::read_to_string(&module)
            .unwrap()
            .replace("proof='proof'", "proof='proof', other='other'"),
    )
    .unwrap();
    // Loading the first archive's .bzl must finish before package evaluation
    // asks for the independently authored second repository.
    fs::write(
        workspace.path().join("BUILD.bazel"),
        "load('@proof//:inputs.bzl', 'deps')\nfilegroup(name='use', srcs=deps)\n",
    )
    .unwrap();
    let mut runtime =
        WorkspaceRuntime::new(workspace.path(), crate::runtime::ProcessHostOwner::native())
            .unwrap();
    let resources = bank();
    runtime
        .enable_general_repository_workspaces_for_test(
            resources.clone(),
            slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(
                2,
                limits().metadata_bytes(),
                limits().archive_body_bytes(),
            )
            .unwrap(),
        )
        .unwrap();
    runtime.enable_repository_writer_stages_for_test(
        NonZeroUsize::new(1).unwrap(),
        NonZeroUsize::new(2).unwrap(),
        source_service::SourceServiceLimits::default().into(),
        true,
    );
    let cquery = || {
        runtime.cquery_command_with_bzlmod_inputs(
            "deps(//:use)",
            false,
            true,
            policy.clone(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[],
            CommandConfigurationOverlay::new(Arc::from([])),
        )
    };
    let archive_bytes = fs::metadata(&second).unwrap().len();
    let archive_work = crate::runtime::repository_archive_checksum::work_for_test::begin();
    let accepted = cquery().unwrap_or_else(|error| panic!("configured archive replay: {error:#?}"));
    assert!(
        runtime
            .native_demand_sessions
            .take_trace()
            .windows(2)
            .any(|pair| pair
                == [
                    NativeDemandTestTrace::WorkspaceWriterStageAdvanced,
                    NativeDemandTestTrace::WorkspaceWriterStageReserved,
                ])
    );
    let archive_work = {
        let snapshot = archive_work.snapshot();
        drop(archive_work);
        snapshot
    };
    if shared_archive {
        assert_eq!(
            archive_work.hashed + archive_work.verified,
            2 * archive_bytes
        );
        assert_eq!(
            archive_work.copied, archive_bytes,
            "the successor must verify its input without copying it into a new capture"
        );
    }
    drop(
        resources
            .enable_archive_replay(1)
            .expect("request retired replay"),
    );
    let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
    assert!(evaluation.analyses().count() >= 3);
    let prior = runtime
        .native_demand_sessions
        .state
        .lock()
        .unwrap()
        .accepted
        .clone();
    let mut leases = Vec::new();
    let mut payloads = Vec::new();
    let mut source_values = Vec::new();
    let mut process_count = 0;
    let mut staged_link_count = 0;
    for request in prior.selected.repository_requests() {
        let RepositoryMaterializationKind::GeneralWorkspace(realization) = &request.kind else {
            continue;
        };
        let state = realization.final_state();
        if let Some(link) = state.entry("linked-successor") {
            let slug_bzlmod_v2::RepositoryWorkspaceNode::Link(target) = link.node() else {
                panic!("expected a retained Source symlink");
            };
            let [source] = state.source_bindings() else {
                panic!("expected the exact symlink Source");
            };
            assert_ne!(source.lease(), realization.reservation().lease());
            assert_eq!(
                source.display_root().as_path().join("data/second.txt"),
                std::path::Path::new(target.as_str())
            );
            assert!(matches!(
                state.entry("linked-source-bytes").unwrap().node(),
                slug_bzlmod_v2::RepositoryWorkspaceNode::File(body)
                    if body.equals_slice(b"read by successor writer")
            ));
            staged_link_count += 1;
        }
        let slug_bzlmod_v2::RepositoryWorkspaceNode::File(payload) =
            state.entry("payload").unwrap().node()
        else {
            panic!("expected the original archive payload");
        };
        payloads.push(payload);
        let marker = state.entry("original-path").unwrap();
        let slug_bzlmod_v2::RepositoryWorkspaceNode::File(body) = marker.node() else {
            panic!("expected the original marker file");
        };
        let mut bytes = vec![0; body.len()];
        assert!(body.copy_into(0, &mut bytes));
        assert_eq!(
            bytes,
            realization
                .reservation()
                .display_root()
                .as_path()
                .join("payload")
                .as_os_str()
                .as_encoded_bytes(),
        );
        assert_eq!(
            realization
                .transcript()
                .records()
                .iter()
                .filter(|record| matches!(
                    record.result(),
                    slug_bzlmod_v2::RepositoryWorkspaceResult::Archive(_)
                ))
                .count(),
            1
        );
        leases.push(realization.reservation().lease());
        let slug_bzlmod_v2::RepositoryWorkspaceNode::File(source_body) =
            state.entry("source-bytes").unwrap().node()
        else {
            panic!("expected a captured Source file");
        };
        let mut bytes = vec![0; source_body.len()];
        assert!(source_body.copy_into(0, &mut bytes));
        source_values.push(String::from_utf8(bytes).unwrap());
        for record in realization.transcript().records() {
            if let slug_bzlmod_v2::RepositoryWorkspaceResult::Execute(result) = record.result() {
                process_count += 1;
                assert_eq!(
                    state.mode(),
                    slug_bzlmod_v2::RepositoryWorkspaceMode::Process
                );
                assert_eq!(state.source_bindings().len(), 1);
                assert_eq!(result.return_code(), 7);
                let staged = state.entry("linked-successor").is_some();
                let (stdout, expected_body): (&[u8], &[u8]) = if staged {
                    (
                        b"completed successor process\n",
                        b"read by successor writer",
                    )
                } else {
                    (b"completed stage process\n", b"read by first writer")
                };
                assert_eq!(result.stdout(), stdout);
                let slug_bzlmod_v2::RepositoryWorkspaceNode::File(body) =
                    state.entry("process-output").unwrap().node()
                else {
                    panic!("expected the Process output file");
                };
                let mut bytes = vec![0; body.len()];
                assert!(body.copy_into(0, &mut bytes));
                assert_eq!(bytes, expected_body);
            }
        }
    }
    assert_eq!(process_count, 2 * usize::from(process));
    assert_eq!(staged_link_count, 1);
    assert_eq!(
        accepted.batches_for_test().iter().flat_map(|batch| batch.events()).filter(|event| {
            matches!(event, slug_events_v2::EvaluationEvent::RepositoryExecuteOutput { stdout, .. }
                if stdout.as_ref() == b"completed stage process\n"
                    || stdout.as_ref() == b"completed successor process\n")
        }).count(),
        process_count,
    );
    assert_eq!(leases.len(), 2);
    assert_ne!(
        leases[0], leases[1],
        "configured closure must span two writer stages"
    );
    assert_eq!(payloads.len(), 2);
    assert_eq!(
        payloads[0].ptr_eq(payloads[1]),
        shared_archive,
        "only a verified identical archive should share body storage"
    );
    source_values.sort_unstable();
    assert_eq!(
        source_values,
        ["read by first writer", "read by successor writer"]
    );
    let source_namespace = |name: &str| {
        let mut reads = prior
            .path_observations
            .observations()
            .keys()
            .filter(|demand| {
                demand.operation() == slug_workspace_v2::PathObservationOperation::FileBytes
                    && demand.path().as_path().ends_with(name)
                    && matches!(
                        demand.namespace(),
                        slug_workspace_v2::PathObservationNamespace::Materialization(_)
                    )
            });
        let namespace = reads
            .next()
            .expect("selected captured Source read")
            .namespace();
        assert!(reads.next().is_none());
        namespace
    };
    assert_eq!(
        source_namespace("data/first.txt"),
        source_namespace("data/second.txt")
    );

    fs::write(second, b"changed archive").unwrap();
    let error = cquery().err().expect("changed second archive must fail");
    assert!(
        matches!(&error, CqueryCommandError::Infrastructure(message)
            if message.contains("generated archive") && message.contains("SHA-256 SRI mismatch")),
        "{error:?}"
    );
    drop(
        resources
            .enable_archive_replay(1)
            .expect("rollback retired replay"),
    );
    let state = runtime.native_demand_sessions.state.lock().unwrap();
    assert!(matches!(state.phase, NativeDemandLeasePhase::Idle));
    assert_eq!(state.accepted.repository_results, prior.repository_results);
    assert_eq!(state.accepted.path_observations, prior.path_observations);
}

#[test]
#[ignore = "claimed reservation and malformed full frontier before any helper launch"]
fn native_frontier_refuses_foreign_predecessor_and_future_index_before_new_root_setup() {
    use slug_bzlmod_v2::RepositoryWorkspaceOperation;
    use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
    use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
    use slug_bzlmod_v2::RepositoryWorkspaceResult;
    use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
    use slug_bzlmod_v2::source_preparation::RepositoryMaterializationRequestId;
    let fixture = selected_tool_source::tests::Fixture::new(ORIGINAL);
    let mut runtime = scoped(fixture.workspace.path());
    let resources = bank();
    let baseline = resources.snapshot().retained_bytes;
    runtime
        .enable_general_repository_workspaces_for_test(resources.clone(), limits())
        .unwrap();
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let normalized = runtime.repository_materializer.workspace().clone();
    let spec = Arc::new(slug_bzlmod_v2::RepoSpec {
        rule_id: slug_bzlmod_v2::RepoRuleId {
            bzl_file: slug_identity_v2::CanonicalLabel::parse("@@//:ext.bzl").unwrap(),
            rule_name: "repository".into(),
        },
        attributes: Arc::new(SmallMap::new()),
    });
    let demand = |name: &str, ordinal| {
        Arc::new(
            RepositoryWorkspaceReservationDemand::new(
                Arc::new(
                    slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey::new(
                        normalized.clone(),
                        fixture.key.owner().clone(),
                        slug_identity_v2::CanonicalRepoName::new(name).unwrap(),
                        ordinal,
                    )
                    .unwrap(),
                ),
                spec.clone(),
            )
            .unwrap(),
        )
    };
    guard
        .progress(
            &slug_bzlmod_v2::SourcePreparationNeeds::repository_workspace_reservation(demand(
                "ready", 0,
            )),
        )
        .unwrap();
    let initial = guard
        .command()
        .current_workspace_epoch()
        .transcripts()
        .unwrap()[0]
        .clone();
    assert_eq!(resources.snapshot().native_fds, 0);
    assert_eq!(resources.snapshot().backing_bytes, 0);
    {
        use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
        use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;

        let demand_command = guard.command();
        let scope = demand_command.command_source_scope().unwrap();
        let command = demand_command
            .workspace_progress
            .as_ref()
            .unwrap()
            .command
            .as_ref()
            .unwrap();
        let operation = RepositoryWorkspaceOperation::Archive(
            GeneratedRepositoryArchiveEffect::new(
                Arc::from(["file:///unread-frontier-fixture.tar.gz".into()]),
                Some([7; 32]),
                "".into(),
                GeneratedRepositoryArchiveFormat::TarGz,
                "".into(),
                "".into(),
            )
            .unwrap(),
        );
        let request = initial.request(operation.clone()).unwrap();
        let equal_foreign = RepositoryWorkspaceTranscript::new(initial.reservation().clone(), 0o755)
            .unwrap()
            .request(operation)
            .unwrap();
        assert_eq!(request, equal_foreign);
        assert!(!Arc::ptr_eq(request.predecessor(), equal_foreign.predecessor()));
        let active = || {
            runtime
                .repository_materializer
                .session_is_active(demand_command.repository_session)
        };
        let mut comparison = None;
        const OCCUPIED: usize = 536_867_434;
        let before = resources.snapshot();
        let pressure = resources
            .reserve(OCCUPIED - before.retained_bytes, 0, 0)
            .unwrap();
        assert_eq!(
            resources.retained_descriptor_budget().limit_bytes() - OCCUPIED,
            3_478,
        );
        command
            .validate_frontier_request(&request, scope, &active, &mut comparison)
            .unwrap();
        assert!(comparison.is_none());
        assert_eq!(resources.snapshot().retained_bytes, OCCUPIED);
        assert!(matches!(
            command.validate_frontier_request(
                &equal_foreign,
                scope,
                &active,
                &mut comparison,
            ),
            Err(error) if error.is_resource()
        ));
        assert!(comparison.is_none());
        assert_eq!(resources.snapshot().retained_bytes, OCCUPIED);
        drop(pressure);
        command
            .validate_frontier_request(&equal_foreign, scope, &active, &mut comparison)
            .unwrap();
        assert!(comparison.is_some());
        drop(comparison);
        assert_eq!(resources.snapshot().retained_bytes, before.retained_bytes);
        assert_eq!(resources.snapshot().peak_native_fds, before.peak_native_fds);
        assert_eq!(resources.snapshot().backing_bytes, before.backing_bytes);
    }
    let foreign_transcript =
        RepositoryWorkspaceTranscript::new(initial.reservation().clone(), 0o700).unwrap();
    let foreign = foreign_transcript
        .request(RepositoryWorkspaceOperation::Exists("absent".into()))
        .unwrap();
    let first = initial
        .request(RepositoryWorkspaceOperation::Exists("absent".into()))
        .unwrap();
    // Deliberately untrusted pure observations cannot advance the actual native
    // epoch. No native completion capability or result is constructed here.
    let invented = initial
        .complete(
            first,
            RepositoryWorkspaceResult::Exists(false),
            initial.current().mode(),
            initial.current().entries().to_vec(),
        )
        .unwrap();
    let future = invented
        .request(RepositoryWorkspaceOperation::Exists("absent".into()))
        .unwrap();
    for (index, request) in [foreign, future].into_iter().enumerate() {
        let before = resources.snapshot();
        let operation =
            RepositoryWorkspaceOperationDemand::new(Arc::new(request), Arc::from([])).unwrap();
        let need = slug_bzlmod_v2::SourcePreparationNeeds::repository_workspace_reservation(
            demand(&format!("uninitialized{index}"), index + 1),
        )
        .try_union(
            &slug_bzlmod_v2::SourcePreparationNeeds::repository_workspace_operation(Arc::new(
                operation,
            )),
        )
        .unwrap();
        assert!(guard.progress(&need).is_err());
        let epoch = guard.command().current_workspace_epoch();
        assert_eq!(epoch.transcripts().unwrap().len(), 1);
        assert!(epoch.transcripts().unwrap()[0].records().is_empty());
        assert_eq!(resources.snapshot().native_fds, before.native_fds);
        assert_eq!(resources.snapshot().peak_native_fds, before.peak_native_fds);
        assert_eq!(resources.snapshot().backing_bytes, before.backing_bytes);
    }
    let before = resources.snapshot();
    let foreign_terminal =
        slug_bzlmod_v2::SourcePreparationNeeds::repository(RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: normalized,
                canonical_repo: initial.reservation().repository().clone(),
            },
            repo_spec: spec.as_ref().clone(),
            kind: RepositoryMaterializationKind::GeneralWorkspace(
                foreign_transcript.realize(0).unwrap(),
            ),
        });
    assert!(guard.progress(&foreign_terminal).is_err());
    assert_eq!(resources.snapshot().peak_native_fds, before.peak_native_fds);
    assert_eq!(resources.snapshot().backing_bytes, 0);

    drop(initial);
    guard.discard().unwrap();
    drop(guard);
    drop(runtime);
    assert_eq!(resources.snapshot().native_fds, 0);
    assert_eq!(resources.snapshot().backing_bytes, 0);
    assert_eq!(resources.snapshot().retained_bytes, baseline);
}

#[test]
#[ignore = "actual native root lifecycle with a bank that fits one writable root"]
fn native_frontier_finishes_ready_root_before_bootstrapping_another() {
    use std::num::NonZeroUsize;

    use sha2::Digest;
    use slug_bzlmod_v2::RepositoryMaterializationResult;
    use slug_bzlmod_v2::RepositoryMaterializationSuccess;
    use slug_bzlmod_v2::RepositoryWorkspaceBody;
    use slug_bzlmod_v2::RepositoryWorkspaceOperation;
    use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
    use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
    use slug_bzlmod_v2::SourcePreparationNeeds;
    use slug_bzlmod_v2::source_preparation::RepositoryMaterializationRequestId;
    use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;
    use slug_workspace_v2::AnchoredResolvedPathObservationKey;
    use slug_workspace_v2::MaterializationPathAnchor;

    const WRITABLE: u64 = 2 * 1024 * 1024 * 1024;
    let workspace = tempfile::tempdir().unwrap();
    let mut runtime =
        WorkspaceRuntime::new(workspace.path(), crate::runtime::ProcessHostOwner::native())
            .unwrap();
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(512 * 1024 * 1024, 512, WRITABLE + WRITABLE / 2).unwrap(),
    )
    .unwrap();
    let baseline = resources.snapshot().retained_bytes;
    runtime
        .enable_general_repository_workspaces_for_test(resources.clone(), limits())
        .unwrap();
    runtime.enable_repository_writer_stages_for_test(
        NonZeroUsize::new(1).unwrap(),
        NonZeroUsize::new(3).unwrap(),
        source_service::SourceServiceLimits::default().into(),
        false,
    );
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let normalized = runtime.repository_materializer.workspace();
    let spec = Arc::new(slug_bzlmod_v2::RepoSpec {
        rule_id: slug_bzlmod_v2::RepoRuleId {
            bzl_file: slug_identity_v2::CanonicalLabel::parse("@@//:ext.bzl").unwrap(),
            rule_name: "repository".into(),
        },
        attributes: Arc::new(SmallMap::new()),
    });
    let reserve = |workspace: &NormalizedAbsolutePath, name, ordinal| {
        let key = RepositoryWorkspaceStableKey::new(
            workspace.clone(),
            physical_root_owner_for_test(),
            slug_identity_v2::CanonicalRepoName::new(name).unwrap(),
            ordinal,
        )
        .unwrap();
        SourcePreparationNeeds::repository_workspace_reservation(Arc::new(
            RepositoryWorkspaceReservationDemand::new(Arc::new(key), spec.clone()).unwrap(),
        ))
    };
    let first = reserve(normalized, "first", 0);
    let second = reserve(normalized, "second", 1);
    assert!(matches!(
        guard.progress(&first.try_union(&second).unwrap()).unwrap(),
        NativeDemandProgress::Workspaces
    ));
    let transcripts = guard
        .command()
        .current_workspace_epoch()
        .transcripts()
        .unwrap();
    assert_eq!(transcripts.len(), 2);
    assert_eq!(transcripts[0].reservation().repository().as_str(), "first");
    assert_eq!(transcripts[1].reservation().repository().as_str(), "second");
    assert!(
        transcripts
            .iter()
            .all(|transcript| transcript.records().is_empty())
    );
    assert_eq!(resources.snapshot().native_fds, 0);
    assert_eq!(resources.snapshot().backing_bytes, 0);
    let first_request = transcripts[0]
        .request(RepositoryWorkspaceOperation::File {
            path: "out".into(),
            body: RepositoryWorkspaceBody::from_arc(Arc::from(b"ready".as_slice())),
            mode: 0o644,
        })
        .unwrap();
    let second_request = transcripts[1]
        .request(RepositoryWorkspaceOperation::Exists("out".into()))
        .unwrap();
    let operation = |request| {
        SourcePreparationNeeds::repository_workspace_operation(Arc::new(
            RepositoryWorkspaceOperationDemand::new(Arc::new(request), Arc::from([])).unwrap(),
        ))
    };
    let first_operation = operation(first_request);
    let second_operation = operation(second_request);
    assert!(matches!(
        guard
            .progress(&first_operation.try_union(&second_operation).unwrap())
            .unwrap(),
        NativeDemandProgress::Workspaces
    ));
    assert_eq!(resources.snapshot().backing_bytes, WRITABLE);

    let transcripts = guard
        .command()
        .current_workspace_epoch()
        .transcripts()
        .unwrap();
    assert_eq!(transcripts[0].records().len(), 1);
    assert!(transcripts[1].records().is_empty());
    let next_first = operation(
        transcripts[0]
            .request(RepositoryWorkspaceOperation::Exists("out".into()))
            .unwrap(),
    );
    let mixed = second_operation.try_union(&next_first).unwrap();
    let writer = guard
        .command()
        .workspace_progress
        .as_ref()
        .unwrap()
        .command
        .as_ref()
        .unwrap();
    assert!(writer.bound_roots_waiting(&second_operation));
    assert!(!writer.bound_roots_waiting(&mixed));
    assert!(matches!(
        guard.progress(&mixed).unwrap(),
        NativeDemandProgress::Workspaces
    ));
    assert_eq!(resources.snapshot().backing_bytes, WRITABLE);
    let terminal = |realization: slug_bzlmod_v2::RepositoryWorkspaceRealization| {
        SourcePreparationNeeds::repository(RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: normalized.clone(),
                canonical_repo: realization.reservation().repository().clone(),
            },
            repo_spec: spec.as_ref().clone(),
            kind: RepositoryMaterializationKind::GeneralWorkspace(realization),
        })
    };
    let transcripts = guard
        .command()
        .current_workspace_epoch()
        .transcripts()
        .unwrap();
    assert!(transcripts[1].records().is_empty());
    let first_terminal = terminal(transcripts[0].realize(2).unwrap());
    assert!(matches!(
        guard
            .progress(&first_terminal.try_union(&second_operation).unwrap())
            .unwrap(),
        NativeDemandProgress::Repositories
    ));
    let sealed = resources.snapshot().backing_bytes;
    assert!(sealed > 0 && sealed < WRITABLE / 2);

    assert!(matches!(
        guard.progress(&second_operation).unwrap(),
        NativeDemandProgress::Workspaces
    ));
    // While the second writer is bound, a staged path turn can finish a
    // leading file read against the already published first generation.
    let third = reserve(normalized, "third", 2);
    let published = guard
        .command()
        .repository_results
        .entry_for_repository(&slug_identity_v2::CanonicalRepoName::new("first").unwrap())
        .unwrap();
    let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
        generation_root,
        observation_instance,
        ..
    }) = &published.result
    else {
        panic!("first workspace must be published");
    };
    let namespace = PathObservationNamespace::Materialization(*observation_instance);
    let root = NormalizedAbsolutePath::new(generation_root.clone()).unwrap();
    let file = NormalizedAbsolutePath::new(root.as_path().join("out")).unwrap();
    let key = AnchoredResolvedPathObservationKey::new(
        MaterializationPathAnchor::new(namespace, root.clone()).unwrap(),
        file.as_path(),
    )
    .unwrap();
    let PathOutcome::Need(initial) = runtime.runtime.block_on(async {
        let dice = dice::Dice::builder().build(dice::DetectCycles::Enabled);
        dice.updater().commit().await.compute(&key).await.unwrap()
    }) else {
        panic!("unobserved file must produce an exact path demand");
    };
    let paths = key.prepare_file_read(initial);
    let missing = paths.file_read().unwrap().first_missing().clone();
    let file_bytes =
        PathObservationDemand::new(namespace, file.clone(), PathObservationOperation::FileBytes);
    let paths = SourcePreparationNeeds::path(paths);
    let foreign = NormalizedAbsolutePath::new(normalized.as_path().join("foreign")).unwrap();
    let malformed = paths.try_union(&reserve(&foreign, "foreign", 3)).unwrap();
    let scope = guard.command().command_source_scope().unwrap().clone();
    let before = scope.snapshot().source_attempts;
    assert!(guard.progress_graph_retry(&malformed).is_err());
    assert!(guard.command().path_observations.get(&missing).is_none());
    assert_eq!(scope.snapshot().source_attempts, before);
    drop(scope);

    let mixed = paths.try_union(&third).unwrap();
    assert!(matches!(
        guard.progress_graph_retry(&mixed).unwrap(),
        NativeDemandProgress::Paths
    ));
    let published = &guard.command().path_observations;
    assert!(published.get(&missing).is_some());
    assert!(matches!(published.get(&file_bytes).map(Arc::as_ref),
        Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes)))
        if bytes.as_ref() == b"ready"));

    let digest = PathObservationDemand::new(namespace, file, PathObservationOperation::FileDigest);
    let host = PathObservationDemand::new(
        PathObservationNamespace::Host,
        normalized.clone(),
        PathObservationOperation::Lstat,
    );
    let outside = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(normalized.as_path().parent().unwrap()).unwrap(),
        PathObservationOperation::Lstat,
    );
    let host_bytes = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(normalized.as_path().join("BUILD.bazel")).unwrap(),
        PathObservationOperation::FileBytes,
    );
    let host_probe = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(normalized.as_path().join("missing")).unwrap(),
        PathObservationOperation::Lstat,
    );
    let materialized_lstat = |path: &Path| {
        PathObservationDemand::new(
            namespace,
            NormalizedAbsolutePath::new(root.as_path().join(path)).unwrap(),
            PathObservationOperation::Lstat,
        )
    };
    let extra: Vec<_> = (0..31)
        .map(|index| materialized_lstat(Path::new(&format!("zz-extra-{index:02}"))))
        .collect();
    let path_needs = |demands: Vec<PathObservationDemand>| {
        SourcePreparationNeeds::path(
            slug_workspace_v2::NeedPathObservations::try_from_iter(demands).unwrap(),
        )
    };
    let capped = path_needs(
        [host_probe.clone(), digest.clone()]
            .into_iter()
            .chain(extra.iter().cloned())
            .collect(),
    );
    let leading = materialized_lstat(Path::new("y"));
    let overlong = materialized_lstat(Path::new(&format!("z0{}", "x".repeat(4096))));
    let beyond_barrier = materialized_lstat(Path::new("z1"));
    let blocked_host = path_needs(vec![
        host.clone(),
        outside.clone(),
        host_bytes.clone(),
        digest.clone(),
    ]);
    let blocked_materialization = path_needs(vec![
        leading.clone(),
        overlong.clone(),
        beyond_barrier.clone(),
    ]);
    for (index, paths) in [blocked_host, capped, blocked_materialization]
        .into_iter()
        .enumerate()
    {
        let transcripts = guard
            .command()
            .current_workspace_epoch()
            .transcripts()
            .unwrap();
        let ready = operation(
            transcripts[1]
                .request(RepositoryWorkspaceOperation::Exists("out".into()))
                .unwrap(),
        );
        assert!(matches!(
            guard
                .progress_graph_retry(&ready.try_union(&paths).unwrap())
                .unwrap(),
            NativeDemandProgress::Workspaces
        ));
        let published = &guard.command().path_observations;
        assert!(matches!(
            published.get(&host).map(Arc::as_ref),
            Some(PathObservationResult::Lstat(PathOperationResult::Present(
                _
            )))
        ));
        assert!(published.get(&outside).is_none());
        assert!(published.get(&host_bytes).is_none());
        if index == 0 {
            assert!(published.get(&digest).is_none());
            assert!(published.get(&host_probe).is_none());
        } else {
            let expected: [u8; 32] = sha2::Sha256::digest(b"ready").into();
            assert!(matches!(published.get(&digest).map(Arc::as_ref),
                Some(PathObservationResult::FileDigest(PathOperationResult::Present(actual)))
                    if actual.sha256() == &expected && actual.size_bytes() == 5));
            assert!(matches!(
                published.get(&host_probe).map(Arc::as_ref),
                Some(PathObservationResult::Lstat(PathOperationResult::Missing))
            ));
            assert!(
                extra[..30]
                    .iter()
                    .all(|demand| published.get(demand).is_some())
            );
            assert!(published.get(&extra[30]).is_none());
        }
        assert_eq!(published.get(&leading).is_some(), index == 2);
        assert!(published.get(&overlong).is_none());
        assert!(published.get(&beyond_barrier).is_none());
    }

    let transcripts = guard
        .command()
        .current_workspace_epoch()
        .transcripts()
        .unwrap();
    assert_eq!(transcripts.len(), 2);
    assert_eq!(resources.snapshot().backing_bytes, sealed + WRITABLE);
    let second_terminal = terminal(transcripts[1].realize(4).unwrap());
    assert!(matches!(
        guard.progress(&second_terminal).unwrap(),
        NativeDemandProgress::Repositories
    ));

    // A repository which issues no effects first binds its empty physical root
    // on its authenticated terminal demand.
    let sealed = resources.snapshot().backing_bytes;
    assert!(matches!(
        guard.progress(&third).unwrap(),
        NativeDemandProgress::Workspaces
    ));
    assert_eq!(resources.snapshot().backing_bytes, sealed);
    let transcripts = guard
        .command()
        .current_workspace_epoch()
        .transcripts()
        .unwrap();
    let empty_terminal = terminal(transcripts[2].realize(0).unwrap());
    assert!(matches!(
        guard.progress(&empty_terminal).unwrap(),
        NativeDemandProgress::Repositories
    ));
    assert!(resources.snapshot().backing_bytes > sealed);
    assert!(resources.snapshot().backing_bytes < sealed + WRITABLE);

    drop(empty_terminal);
    drop(second_terminal);
    drop(first_terminal);
    drop(next_first);
    drop(second_operation);
    drop(first_operation);
    guard.discard().unwrap();
    drop(guard);
    drop(runtime);
    assert_eq!(resources.snapshot().retained_bytes, baseline);
    assert_eq!(resources.snapshot().native_fds, 0);
    assert_eq!(resources.snapshot().backing_bytes, 0);
}

const CANCELLING_ORIGINAL: &str = r#"
def _repository(ctx):
    ctx.file("seed", "before", executable=False)
    ctx.execute(["/usr/bin/python3", "-c", "import pathlib,time; print('running',flush=True); time.sleep(1000); pathlib.Path('late').write_text('forbidden')"])
    ctx.file("BUILD.bazel", "exports_files(['late'])", executable=False)
repository = repository_rule(implementation=_repository)
def _extension(ctx):
    repository(name="proof")
ext = module_extension(implementation=_extension)
"#;

#[test]
#[ignore = "actual CLI pre-HELLO/payload cancellation and command-retirement barrier; finite native supervisor required"]
fn native_original_cancellation_keeps_session_open_until_bootstrap_or_payload_retires() {
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    for (target, hold) in [(1, true), (3, false)] {
        let (workspace, policy) = original_workspace(CANCELLING_ORIGINAL, "late");
        let mut runtime =
            WorkspaceRuntime::new(workspace.path(), crate::runtime::ProcessHostOwner::native())
                .unwrap();
        let resources = bank();
        let baseline = resources.snapshot().retained_bytes;
        runtime
            .enable_general_repository_workspaces_for_test(resources.clone(), limits())
            .unwrap();
        let stage = Arc::new(AtomicUsize::new(0));
        let retirement = runtime.observe_general_processes_for_test(stage.clone(), hold);
        let materializer = runtime.repository_materializer.clone();
        let done = AtomicBool::new(false);
        std::thread::scope(|threads| {
            let sessions = &runtime.native_demand_sessions;
            let watcher = threads.spawn(|| {
                let until = Instant::now() + Duration::from_secs(15);
                while stage.load(Ordering::Acquire) < target {
                    if done.load(Ordering::Acquire) {
                        return Err("command returned before native gate");
                    }
                    if Instant::now() >= until {
                        return Err("native gate deadline");
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                let observer = retirement
                    .lock()
                    .unwrap()
                    .as_ref()
                    .expect("command observer published before launch")
                    .clone();
                assert!(matches!(
                    sessions.state.lock().unwrap().phase,
                    NativeDemandLeasePhase::Open { .. }
                ));
                let token = match sessions.state.lock().unwrap().phase {
                    NativeDemandLeasePhase::Open {
                        repository: Some(token),
                        ..
                    } => token,
                    _ => panic!("native gate must retain its actor token"),
                };
                let scope = materializer.command_source_scope(token).unwrap().unwrap();
                scope.cancel();
                let until = Instant::now() + Duration::from_secs(10);
                while !observer.wait_until(Instant::now() + Duration::from_millis(1)) {
                    if !matches!(
                        sessions.state.lock().unwrap().phase,
                        NativeDemandLeasePhase::Open { .. }
                    ) {
                        // Retirement may race the phase read after the timed
                        // wait; a closed lease must already have reached zero.
                        assert!(
                            observer.wait_until(Instant::now()),
                            "lease closed before actual native retirement"
                        );
                    }
                    if Instant::now() >= until {
                        return Err("actual native retirement deadline");
                    }
                }
                Ok(observer)
            });
            let outcome = runtime.cquery_command_with_bzlmod_inputs(
                "//:use",
                true,
                true,
                policy.clone(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                CommandConfigurationOverlay::new(Arc::from([])),
            );
            done.store(true, Ordering::Release);
            let observed = watcher.join().unwrap();
            assert!(
                observed.is_ok(),
                "stage {target}: {:?}; query {outcome:?}",
                observed.err()
            );
            assert!(
                outcome.is_err(),
                "cancelled original must not publish a terminal"
            );
        });
        assert!(
            runtime
                .native_demand_sessions
                .state
                .lock()
                .unwrap()
                .accepted
                .selected
                .repository_requests()
                .is_empty()
        );
        let trace = runtime.native_demand_sessions.take_trace();
        assert!(!trace.contains(&NativeDemandTestTrace::MaterializerAccepted));
        assert!(!trace.contains(&NativeDemandTestTrace::AcceptedSnapshotReplaced));
        assert_eq!(resources.snapshot().native_fds, 0);
        assert_eq!(resources.snapshot().backing_bytes, 0);
        drop(retirement);
        drop(materializer);
        drop(runtime);
        assert_eq!(resources.snapshot().retained_bytes, baseline);
    }
}

#[path = "source_snapshot_tests.rs"]
mod source_snapshot_tests;

#[path = "source_link_tests.rs"]
mod source_link_tests;

#[path = "legacy_execute_retirement_tests.rs"]
mod legacy_execute_retirement_tests;

#[path = "rust_toolchain_tests.rs"]
mod rust_toolchain_tests;

#[path = "optional_archive_tests.rs"]
mod optional_archive_tests;

#[path = "body_coverage_tests.rs"]
mod body_coverage_tests;

#[path = "repository_glob_tests.rs"]
mod repository_glob_tests;
