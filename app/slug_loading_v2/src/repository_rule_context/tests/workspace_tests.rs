//! Actual original evaluation against immutable accepted-prefix observations.
use slug_bzlmod_v2::RepositoryMaterializationEpochEntry;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationResultEpoch;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::RepositoryWorkspaceEntry;
use slug_bzlmod_v2::RepositoryWorkspaceEpoch;
use slug_bzlmod_v2::RepositoryWorkspaceMode;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceReservation;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_bzlmod_v2::RepositoryWorkspaceResult;
use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;

use super::*;

#[path = "workspace_tests/archive_tests.rs"]
mod archive_tests;

pub(super) async fn binding(
    lease: u64,
) -> (
    RepositoryWorkspaceEpoch,
    RepositoryWorkspaceReservationDemand,
) {
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let owner = crate::module_extension_repository_file_effect::workspace_owner_for_test().await;
    let repository = slug_identity_v2::CanonicalRepoName::new("repo").unwrap();
    let spec = Arc::new(slug_bzlmod_v2::RepoSpec {
        rule_id: slug_bzlmod_v2::RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@//:repository_rule.bzl").unwrap(),
            rule_name: "ordinary".into(),
        },
        attributes: Arc::new(SmallMap::new()),
    });
    let limits =
        RepositoryWorkspaceRetentionLimits::new(128, 16 * 1024 * 1024, 1024 * 1024 * 1024).unwrap();
    let key = Arc::new(
        RepositoryWorkspaceStableKey::new(workspace.clone(), owner.clone(), repository.clone(), 0)
            .unwrap(),
    );
    let reservation = Arc::new(
        RepositoryWorkspaceReservation::new(
            workspace.clone(),
            owner,
            repository,
            0,
            spec.clone(),
            NormalizedAbsolutePath::new("/__slug_repositories__/ordinary").unwrap(),
            slug_workspace_v2::PathObservationInstanceId::new(lease),
            lease,
            limits,
        )
        .unwrap(),
    );
    let demand = RepositoryWorkspaceReservationDemand::new(key, spec).unwrap();
    (
        RepositoryWorkspaceEpoch::fresh(workspace, lease, limits)
            .unwrap()
            .reserve(reservation, 0o755)
            .unwrap(),
        demand,
    )
}
fn workspace_input(
    epoch: &RepositoryWorkspaceEpoch,
    demand: &RepositoryWorkspaceReservationDemand,
) -> Result<RepositoryRuleInvocationInput, RepositoryRuleInvocationError> {
    let observed =
        slug_bzlmod_v2::RepositoryWorkspaceTranscriptObservation::from_epoch(epoch, demand)
            .map_err(RepositoryRuleInvocationError::Workspace)?;
    RepositoryRuleInvocationInput::new(
        "repo".into(),
        None,
        Arc::new(SmallMap::new()),
        Arc::from([]),
    )
    .unwrap()
    .with_workspace(observed, demand.clone())
}
fn attempt(
    source: &str,
    epoch: &RepositoryWorkspaceEpoch,
    demand: &RepositoryWorkspaceReservationDemand,
) -> RepositoryRuleInvocationAttempt {
    attempt_selected(
        source,
        epoch,
        demand,
        &SmallMap::new(),
        RepositoryMaterializationResultEpoch::new(demand.key().workspace().clone(), []).unwrap(),
    )
}
fn attempt_selected(
    source: &str,
    epoch: &RepositoryWorkspaceEpoch,
    demand: &RepositoryWorkspaceReservationDemand,
    paths: &PreparedRepositoryLabelPaths,
    selected: RepositoryMaterializationResultEpoch,
) -> RepositoryRuleInvocationAttempt {
    let mut bindings = PreparedRepositoryWorkspaceBindings::new();
    for address in paths.keys() {
        if let Some(entry) = selected.entry_for_repository(address.repo()) {
            bindings.insert(
                address.repo().clone(),
                RepositoryWorkspaceSourceBinding::Materialized(entry.clone()),
            );
        }
    }
    let input = workspace_input(epoch, demand)
        .unwrap()
        .with_workspace_bindings(bindings);
    invoke_with_prepared(source, input, paths, &SmallMap::new())
}

fn invoke_with_prepared(
    source: &str,
    input: RepositoryRuleInvocationInput,
    paths: &PreparedRepositoryLabelPaths,
    sources: &PreparedRepositoryLabelSources,
) -> RepositoryRuleInvocationAttempt {
    let manifest = invocation_manifest();
    let module = freeze_bzl(&manifest, source, None);
    let implementation = unsafe {
        module
            .get("implementation")
            .unwrap()
            .unchecked_frozen_value()
    };
    invoke_repository_rule_with_host_paths(
        implementation,
        &manifest,
        paths,
        sources,
        &SmallMap::new(),
        &SmallMap::new(),
        input,
        RepositoryPlatform::new("linux", "x86_64"),
        RepositoryEnvironmentSnapshot::from_canonical(Arc::from([
            RepositoryEnvironmentEntry::new("DROP", "old"),
        ]))
        .unwrap(),
        None,
    )
}
fn entry(path: &str, mode: u16, node: RepositoryWorkspaceNode) -> RepositoryWorkspaceEntry {
    RepositoryWorkspaceEntry::new(path.into(), mode, node).unwrap()
}

fn complete_file(
    epoch: &RepositoryWorkspaceEpoch,
    need: &slug_bzlmod_v2::RepositoryWorkspaceOperationDemand,
) -> RepositoryWorkspaceEpoch {
    assert!(need.file_tail().is_empty());
    let request = need.request();
    let RepositoryWorkspaceOperation::File { path, body, mode } = request.operation() else {
        panic!("expected a File observation");
    };
    let mut rows = request.predecessor().entries().to_vec();
    rows.push(entry(
        path,
        *mode,
        RepositoryWorkspaceNode::File(body.clone()),
    ));
    epoch
        .complete(
            request.as_ref().clone(),
            RepositoryWorkspaceResult::Unit,
            RepositoryWorkspaceMode::Archive,
            rows,
        )
        .unwrap()
}
#[tokio::test]
async fn ordered_files_preserve_the_first_observation_and_replay() {
    let (mut epoch, reservation) = binding(7).await;
    let source = r#"
def implementation(ctx):
    ctx.file("a", "A", False)
    ctx.file("b", "B", True)
    if hasattr(ctx.path("b"), "exists"):
        if ctx.path("b").exists:
            ctx.file("c", "C", False)
"#;
    let Err(RepositoryRuleInvocationError::WorkspaceNeed(need)) =
        attempt(source, &epoch, &reservation).result
    else {
        panic!("the first files must suspend before Exists");
    };
    assert_eq!(need.file_tail().len(), 1);
    let request = need.request();
    for (offset, operation) in std::iter::once(request.operation())
        .chain(need.file_tail())
        .enumerate()
    {
        let actual = epoch
            .request_at(
                request.reservation(),
                request.index() + offset,
                operation.clone(),
            )
            .unwrap();
        let RepositoryWorkspaceOperation::File { path, body, mode } = actual.operation() else {
            panic!("only File can enter the ordered writes");
        };
        assert_eq!(path.as_str(), ["a", "b"][offset]);
        assert_eq!(*mode, [0o644, 0o755][offset]);
        let mut rows = actual.predecessor().entries().to_vec();
        rows.push(entry(
            path,
            *mode,
            RepositoryWorkspaceNode::File(body.clone()),
        ));
        epoch = epoch
            .complete(
                actual,
                RepositoryWorkspaceResult::Unit,
                RepositoryWorkspaceMode::Archive,
                rows,
            )
            .unwrap();
    }
    let Err(RepositoryRuleInvocationError::WorkspaceNeed(need)) =
        attempt(source, &epoch, &reservation).result
    else {
        panic!("Exists needs an actual observation");
    };
    assert!(need.file_tail().is_empty());
    assert_eq!(need.request().index(), 2);
    assert!(
        matches!(need.request().operation(), RepositoryWorkspaceOperation::Exists(path) if path == "b")
    );
    assert!(need.request().predecessor().entry("b").is_some());
    for changed in [
        r#"ctx.file("a", "Z", False)"#,
        r#"ctx.file("elsewhere", "A", False)"#,
        r#"ctx.file("a", "A", True)"#,
    ] {
        let changed = source.replace(r#"ctx.file("a", "A", False)"#, changed);
        assert!(matches!(
            attempt(&changed, &epoch, &reservation).result,
            Err(RepositoryRuleInvocationError::WorkspaceReplay)
        ));
    }
}

#[tokio::test]
async fn ordered_files_bound_conflicts_and_stop_at_environment_enumeration() {
    let (epoch, reservation) = binding(7).await;
    for (source, tail_len) in [
        (
            r#"
def implementation(ctx):
    ctx.file("a", "A")
    ctx.file("a/nested", "B")
    ctx.file("c", "C")
"#,
            0,
        ),
        (
            r#"
def implementation(ctx):
    ctx.file("a", "A")
    ctx.file("too-large", "b" * 65536)
    ctx.file("c", "C")
"#,
            0,
        ),
        (
            r#"
def implementation(ctx):
    ctx.file("a", "A")
    ctx.file("b", "B")
    if hasattr(ctx.os, "environ"):
        ctx.file("late", str(ctx.os.environ))
    ctx.file("c", "C")
"#,
            1,
        ),
        (
            r#"
def implementation(ctx):
    for i in range(9):
        ctx.file(str(i), "a")
"#,
            7,
        ),
        (
            r#"
def implementation(ctx):
    ctx.file("a", "A")
    for i in range(10000):
        text = str(i)
    ctx.file("b", text)
"#,
            0,
        ),
    ] {
        let attempt = attempt(source, &epoch, &reservation);
        assert!(!attempt.environment_enumerated);
        let Err(RepositoryRuleInvocationError::WorkspaceNeed(need)) = attempt.result else {
            panic!("the admitted prefix must suspend");
        };
        assert_eq!(need.request().index(), 0);
        assert_eq!(need.file_tail().len(), tail_len, "{source}");
    }
}

#[tokio::test]
async fn general_readdir_uses_current_names_and_keeps_the_requested_path_spelling() {
    let (epoch, demand) = binding(7).await;
    let source = r#"
def implementation(ctx):
    ctx.execute(["generator"])
    root = ctx.path("")
    if [p.basename for p in root.readdir()] != ["alias", "build", "build-other"]:
        fail("root listing")
    direct = root.get_child("build").readdir()
    via_link = root.get_child("alias").readdir(watch = "no")
    expected = [".hidden", "a", "sub"]
    if [p.basename for p in direct] != expected or [p.basename for p in via_link] != expected:
        fail("direct child names")
    if via_link[2] != root.get_child("alias", "sub"):
        fail("routed child lost the requested path")
"#;
    let Err(RepositoryRuleInvocationError::WorkspaceNeed(process)) =
        attempt(source, &epoch, &demand).result
    else {
        panic!("expected an Execute observation");
    };
    let file = || RepositoryWorkspaceNode::File(Arc::<[u8]>::from(&b"data"[..]).into());
    let completed = epoch
        .complete(
            process.request().as_ref().clone(),
            RepositoryWorkspaceResult::Execute(slug_bzlmod_v2::RepositoryExecuteResult::new(
                0,
                Arc::from([]),
                Arc::from([]),
            )),
            RepositoryWorkspaceMode::Process,
            vec![
                entry("", 0o755, RepositoryWorkspaceNode::Directory),
                entry(
                    "alias",
                    0o777,
                    RepositoryWorkspaceNode::Link("build".into()),
                ),
                entry("build", 0o755, RepositoryWorkspaceNode::Directory),
                entry("build-other", 0o644, file()),
                entry("build/.hidden", 0o644, file()),
                entry("build/a", 0o644, file()),
                entry("build/sub", 0o755, RepositoryWorkspaceNode::Directory),
                entry("build/sub/nested", 0o644, file()),
            ],
        )
        .unwrap();
    let invocation = attempt(source, &completed, &demand).result.unwrap();
    assert_eq!(
        invocation
            .workspace_realization
            .unwrap()
            .transcript()
            .records()
            .len(),
        1
    );
    for (expression, expected) in [
        ("ctx.path('build/a').readdir()", "not a directory"),
        (
            "ctx.path('build').readdir(watch = 'yes')",
            "inside the repository",
        ),
        (
            "ctx.path('build').readdir(watch = 'typo')",
            "invalid watch mode",
        ),
    ] {
        let source =
            format!("def implementation(ctx):\n    ctx.execute(['generator'])\n    {expression}\n");
        assert!(matches!(
            attempt(&source, &completed, &demand).result,
            Err(RepositoryRuleInvocationError::Evaluation(message)) if message.contains(expected)
        ));
    }
}

#[tokio::test]
async fn general_original_replays_nonzero_state_reads_template_delete_and_ordered_output() {
    let source = r#"
def implementation(ctx):
    if ctx.report_progress("preparing") != None: fail("progress result")
    print("before")
    root = ctx.path("")
    if str(root) != "/__slug_repositories__/ordinary": fail("reserved root")
    ctx.file(root.get_child("seed"), "seed", False)
    result = ctx.execute(["arbitrary", "literal", ctx.path("seed")], 600, {"EMPTY":"", "DROP":None}, False, "work")
    if type(result) != "exec_result" or result.return_code != 7 or result.stdout != "\xffout": fail("result")
    if ctx.report_progress("checking result") != None: fail("progress result")
    print("after")
    if not ctx.path("process").exists: fail("process write missing")
    if ctx.read(Label("@@repo//:process")) != "\xffvalue": fail("process read")
    ctx.template(Label("@@repo//:copy"),ctx.path("process"),{"value":"rendered"},False)
    if ctx.read("copy") != "\xffrendered": fail("template did not read current state")
    if not ctx.delete(ctx.path("seed")): fail("delete")
    if ctx.path("seed").exists: fail("deleted file remains")
    again = ctx.execute(["different",ctx.path("copy")])
    if again.return_code != 0: fail("second result")
    if ctx.report_progress() != None: fail("progress result")
"#;
    let (mut epoch, demand) = binding(7).await;
    let mut executes = 0;
    let complete = loop {
        let current = attempt(source, &epoch, &demand);
        match current.result {
            Ok(invocation) => break (invocation, current.general_events.unwrap()),
            Err(RepositoryRuleInvocationError::WorkspaceNeed(need)) => {
                let request = need.request();
                let mut rows = request.predecessor().entries().to_vec();
                let mut mode = request.predecessor().mode();
                let result = match request.operation() {
                    RepositoryWorkspaceOperation::File { path, body, mode }
                    | RepositoryWorkspaceOperation::Template {
                        path, body, mode, ..
                    } => {
                        rows.push(entry(
                            path,
                            *mode,
                            RepositoryWorkspaceNode::File(body.clone()),
                        ));
                        RepositoryWorkspaceResult::Unit
                    }
                    RepositoryWorkspaceOperation::Read(path) => {
                        let RepositoryWorkspaceNode::File(body) =
                            request.predecessor().entry(path).unwrap().node()
                        else {
                            panic!("file expected")
                        };
                        RepositoryWorkspaceResult::Read(body.clone())
                    }
                    RepositoryWorkspaceOperation::Exists(path) => {
                        RepositoryWorkspaceResult::Exists(
                            request.predecessor().entry(path).is_some(),
                        )
                    }
                    RepositoryWorkspaceOperation::Delete(path) => {
                        let before = rows.len();
                        rows.retain(|entry| entry.path() != path.as_str());
                        RepositoryWorkspaceResult::Delete(rows.len() != before)
                    }
                    RepositoryWorkspaceOperation::Execute(operation) => {
                        mode = RepositoryWorkspaceMode::Process;
                        if executes == 0 {
                            assert_eq!(operation.timeout_seconds(), 600);
                            assert_eq!(
                                operation.working_directory().path_str(),
                                "/__slug_repositories__/ordinary/work"
                            );
                            assert!(matches!(
                                operation.overrides().get("DROP"),
                                Some(slug_bzlmod_v2::RepositoryWorkspaceEnvironmentValue::Remove)
                            ));
                            rows.push(entry(
                                "process",
                                0o644,
                                RepositoryWorkspaceNode::File(
                                    Arc::<[u8]>::from(&b"\xffvalue"[..]).into(),
                                ),
                            ));
                            rows.push(entry("work", 0o755, RepositoryWorkspaceNode::Directory));
                        } else {
                            assert!(request.predecessor().entry("seed").is_none());
                            assert!(request.predecessor().entry("copy").is_some());
                        }
                        executes += 1;
                        RepositoryWorkspaceResult::Execute(
                            slug_bzlmod_v2::RepositoryExecuteResult::new(
                                if executes == 1 { 7 } else { 0 },
                                Arc::from(&b"\xffout"[..]),
                                Arc::from(&b"err"[..]),
                            ),
                        )
                    }
                    _ => panic!("unexpected operation"),
                };
                rows.sort_by(|a, b| a.path().cmp(b.path()));
                epoch = epoch
                    .complete(request.as_ref().clone(), result, mode, rows)
                    .unwrap();
            }
            Err(error) => panic!("unexpected original failure: {error:?}"),
        }
    };
    assert_eq!(executes, 2);
    let realized = complete.0.workspace_realization.unwrap();
    assert_eq!(realized.transcript().records().len(), 10);
    assert_eq!(complete.1.events().len(), 3);
    assert!(
        matches!(&complete.1.events()[0],slug_events_v2::EvaluationEvent::StarlarkPrint { text,.. } if text=="before")
    );
    assert!(
        matches!(&complete.1.events()[1],slug_events_v2::EvaluationEvent::RepositoryExecuteOutput { stdout,stderr,.. } if stdout.as_ref()==b"\xffout" && stderr.as_ref()==b"err")
    );
    assert!(
        matches!(&complete.1.events()[2],slug_events_v2::EvaluationEvent::StarlarkPrint { text,.. } if text=="after")
    );
    // Full replay never creates a new operation, and a branch cannot ignore a tail.
    assert!(attempt(source, &epoch, &demand).result.is_ok());
    assert!(matches!(
        attempt("def implementation(ctx):\n    pass\n", &epoch, &demand).result,
        Err(RepositoryRuleInvocationError::Workspace(
            slug_bzlmod_v2::RepositoryWorkspaceError::UnusedRecords
        ))
    ));
    let (fresh, fresh_demand) = binding(8).await;
    assert!(matches!(
        attempt(source, &fresh, &fresh_demand).result,
        Err(RepositoryRuleInvocationError::WorkspaceNeed(_))
    ));
}
#[tokio::test]
async fn general_execute_validates_argv_before_timeout_and_all_environment_keys_before_values() {
    let (epoch, demand) = binding(7).await;
    for (expression, expected) in [
        (
            "ctx.execute([False], True, {False:False})",
            RepositoryRuleInvocationError::ExecuteArgument,
        ),
        (
            "ctx.execute(['tool'], True, {False:False})",
            RepositoryRuleInvocationError::ExecuteOptions,
        ),
        (
            "ctx.execute(['tool'], 600, {'A':False, False:'x'})",
            RepositoryRuleInvocationError::ExecuteOptions,
        ),
    ] {
        let source = format!("def implementation(ctx):\n    {expression}\n");
        assert_eq!(
            attempt(&source, &epoch, &demand).result.err(),
            Some(expected)
        );
    }
    let revoked = RepositoryWorkspaceEpoch::revoked();
    assert!(matches!(
        workspace_input(&revoked, &demand),
        Err(RepositoryRuleInvocationError::Workspace(
            slug_bzlmod_v2::RepositoryWorkspaceError::Revoked
        ))
    ));
}

fn materialized_dependency(
    epoch: &RepositoryWorkspaceEpoch,
) -> (
    Arc<RepositoryWorkspaceReservation>,
    RepositoryMaterializationResultEpoch,
) {
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;
    use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
    let transcripts = epoch.transcripts().unwrap();
    let selected = transcripts[0].reservation();
    let source = Arc::new(
        RepositoryWorkspaceReservation::new(
            selected.workspace().clone(),
            selected.owner().clone(),
            slug_identity_v2::CanonicalRepoName::new("dep").unwrap(),
            1,
            selected.expected_repo_spec().clone(),
            NormalizedAbsolutePath::new("/__slug_repositories__/dependency").unwrap(),
            slug_workspace_v2::PathObservationInstanceId::new(8),
            selected.lease(),
            selected.limits(),
        )
        .unwrap(),
    );
    let transcript = RepositoryWorkspaceTranscript::new(source.clone(), 0o755).unwrap();
    let realization = transcript.realize(0).unwrap();
    let source_request = Arc::new(RepositoryMaterializationRequest {
        id: RepositoryMaterializationRequestId {
            workspace: selected.workspace().clone(),
            canonical_repo: source.repository().clone(),
        },
        repo_spec: source.expected_repo_spec().as_ref().clone(),
        kind: RepositoryMaterializationKind::GeneralWorkspace(realization.clone()),
    });
    let result =
        RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
            path_policy: slug_bzlmod_v2::RepositoryMaterializationPathPolicy::GenerationRoot,
            source_identity: realization.source_identity().clone(),
            generation_root: source.display_root().as_path().to_path_buf(),
            observation_instance: source.instance(),
        });
    let selected_epoch = RepositoryMaterializationResultEpoch::new(
        selected.workspace().clone(),
        [RepositoryMaterializationEpochEntry {
            request: source_request,
            result,
        }],
    )
    .unwrap();
    (source, selected_epoch)
}

#[tokio::test]
async fn general_prefix_declarations_ignore_later_prepared_paths_and_refuse_unbridged_sources() {
    let (epoch, demand) = binding(7).await;
    let (source, selected_epoch) = materialized_dependency(&epoch);
    let source_request = selected_epoch
        .entry_for_repository(source.repository())
        .unwrap()
        .request
        .clone();
    let label = CanonicalLabel::parse("@@dep//:data").unwrap();
    let paths = SmallMap::from_iter([(
        RepositoryLabelPathAddress::from_label(&label),
        HostRepositoryLabelPathValue::new(
            NormalizedAbsolutePath::new(source.display_root().as_path().join("data")).unwrap(),
            PathObservationNamespace::Materialization(source.instance()),
        )
        .unwrap(),
    )]);
    let original = "def implementation(ctx):\n    ctx.execute(['one'])\n    unused = ctx.path(Label('@@dep//:data'))\n    ctx.execute(['two'])\n";
    let first = attempt_selected(original, &epoch, &demand, &paths, selected_epoch.clone());
    let Err(RepositoryRuleInvocationError::WorkspaceNeed(first)) = first.result else {
        panic!("first execute needs observation")
    };
    let RepositoryWorkspaceOperation::Execute(command) = first.request().operation() else {
        panic!("execute")
    };
    assert!(command.read_views().views().is_empty());
    assert!(first.selected_entries().is_empty());
    let epoch = epoch
        .complete(
            first.request().as_ref().clone(),
            RepositoryWorkspaceResult::Execute(slug_bzlmod_v2::RepositoryExecuteResult::new(
                0,
                Arc::from([]),
                Arc::from([]),
            )),
            RepositoryWorkspaceMode::Process,
            first.request().predecessor().entries().to_vec(),
        )
        .unwrap();
    let second = attempt_selected(original, &epoch, &demand, &paths, selected_epoch);
    let Err(RepositoryRuleInvocationError::WorkspaceNeed(second)) = second.result else {
        panic!("later declaration needs second execute")
    };
    assert_eq!(second.request().index(), 1);
    let RepositoryWorkspaceOperation::Execute(command) = second.request().operation() else {
        panic!("execute")
    };
    assert_eq!(command.read_views().views().len(), 1);
    assert_eq!(second.selected_entries().len(), 1);
    assert_eq!(second.selected_entries()[0].request, source_request);
    let legacy = RepositoryMaterializationRequest {
        id: source_request.id.clone(),
        repo_spec: source_request.repo_spec.clone(),
        kind: RepositoryMaterializationKind::GeneratedFileEffects(
            GeneratedRepositoryFileEffectPlan::builder().finish(),
        ),
    };
    let legacy_epoch = RepositoryMaterializationResultEpoch::new(
        source.workspace().clone(),
        [RepositoryMaterializationEpochEntry {
            request: Arc::new(legacy),
            result: RepositoryMaterializationResult::Success(
                RepositoryMaterializationSuccess::Immutable {
                    path_policy:
                        slug_bzlmod_v2::RepositoryMaterializationPathPolicy::LegacyUnbounded,
                    source_identity: "legacy".into(),
                    generation_root: source.display_root().as_path().to_path_buf(),
                    observation_instance: source.instance(),
                },
            ),
        }],
    )
    .unwrap();
    assert!(matches!(
        attempt_selected(original, &epoch, &demand, &paths, legacy_epoch).result,
        Err(RepositoryRuleInvocationError::WorkspaceUnsupported)
    ));
}

#[tokio::test]
async fn general_terminal_label_paths_record_only_successful_external_resolutions() {
    let (epoch, demand) = binding(7).await;
    let (source, selected_epoch) = materialized_dependency(&epoch);
    let address =
        |label| RepositoryLabelPathAddress::from_label(&CanonicalLabel::parse(label).unwrap());
    let used = address("@@dep//:data");
    let unused = address("@@dep//:other");
    let instance = source.instance();
    let path = |leaf, instance| {
        HostRepositoryLabelPathValue::new(
            NormalizedAbsolutePath::new(source.display_root().as_path().join(leaf)).unwrap(),
            PathObservationNamespace::Materialization(instance),
        )
        .unwrap()
    };
    let mut paths = SmallMap::from_iter([
        (used.clone(), path("data", instance)),
        (unused.clone(), path("other", instance)),
    ]);
    let original = r#"
def implementation(ctx):
    ctx.file("out", "body", executable = False)
    own = str(ctx.path(Label("@@repo//:out")))
    first = str(ctx.path(Label("@@dep//:data")))
    second = str(ctx.path(Label("@@dep//:data")))
"#;
    let run = |epoch: &RepositoryWorkspaceEpoch, paths: &PreparedRepositoryLabelPaths| {
        attempt_selected(original, epoch, &demand, paths, selected_epoch.clone()).result
    };
    let Err(RepositoryRuleInvocationError::WorkspaceNeed(need)) = run(&epoch, &paths) else {
        panic!("File needs an accepted record before the external Label can resolve");
    };
    assert!(need.selected_entries().is_empty());
    let epoch = complete_file(&epoch, &need);

    let baseline = run(&epoch, &paths).unwrap();
    assert_eq!(baseline.consumed_inputs.label_paths.len(), 1);
    assert_eq!(
        baseline.consumed_inputs.label_paths.get(&used),
        paths.get(&used)
    );
    assert!(baseline.consumed_inputs.label_reads.is_empty());
    assert!(baseline.consumed_inputs.host_reads.is_empty());

    paths.insert(unused, path("other-replaced", instance));
    let unused_changed = run(&epoch, &paths).unwrap();
    assert_eq!(unused_changed.consumed_inputs, baseline.consumed_inputs);
    assert_eq!(
        unused_changed.workspace_realization,
        baseline.workspace_realization
    );

    paths.insert(used.clone(), path("data-replaced", instance));
    let used_changed = run(&epoch, &paths).unwrap();
    assert_eq!(used_changed.consumed_inputs.label_paths.len(), 1);
    assert_eq!(
        used_changed.consumed_inputs.label_paths.get(&used),
        paths.get(&used)
    );
    assert_ne!(
        used_changed.consumed_inputs.label_paths,
        baseline.consumed_inputs.label_paths
    );
    assert_eq!(
        used_changed.workspace_realization,
        baseline.workspace_realization
    );

    paths.insert(
        used.clone(),
        path(
            "data",
            slug_workspace_v2::PathObservationInstanceId::new(99),
        ),
    );
    assert!(matches!(
        run(&epoch, &paths),
        Err(RepositoryRuleInvocationError::WorkspaceReplay)
    ));
    paths.shift_remove(&used);
    assert!(
        matches!(run(&epoch, &paths), Err(RepositoryRuleInvocationError::LabelPathNeed(needed)) if needed == used)
    );
}

#[tokio::test]
async fn general_terminal_reads_distinguish_used_bytes_from_prepared_bytes() {
    let (epoch, demand) = binding(7).await;
    let (dependency, selected) = materialized_dependency(&epoch);
    let label = |raw| RepositoryLabelPathAddress::from_label(&CanonicalLabel::parse(raw).unwrap());
    let used_label = label("@@dep//:data");
    let unused_label = label("@@dep//:other");
    let used_host = NormalizedAbsolutePath::new("/outside/input").unwrap();
    let unused_host = NormalizedAbsolutePath::new("/outside/other").unwrap();
    let path = |name| {
        HostRepositoryLabelPathValue::new(
            NormalizedAbsolutePath::new(dependency.display_root().as_path().join(name)).unwrap(),
            PathObservationNamespace::Materialization(dependency.instance()),
        )
        .unwrap()
    };
    let paths = SmallMap::from_iter([
        (used_label.clone(), path("data")),
        (unused_label.clone(), path("other")),
    ]);
    let bytes = |value: &[u8]| Arc::<[u8]>::from(value);
    let mut sources = SmallMap::from_iter([
        (used_label.clone(), bytes(b"label")),
        (unused_label.clone(), bytes(b"unused")),
    ]);
    let mut host_reads = SmallMap::from_iter([
        (used_host.clone(), bytes(b"host")),
        (unused_host.clone(), bytes(b"unused")),
    ]);
    let original = r#"
def implementation(ctx):
    ctx.file("out", "same", executable = False)
    ctx.read(Label("@@dep//:data"))
    ctx.read("/outside/input")
"#;
    let run = |epoch: &RepositoryWorkspaceEpoch,
               sources: &PreparedRepositoryLabelSources,
               host_reads: &SmallMap<NormalizedAbsolutePath, Arc<[u8]>>| {
        let input = workspace_input(epoch, &demand)
            .unwrap()
            .with_workspace_bindings(SmallMap::from_iter([(
                dependency.repository().clone(),
                RepositoryWorkspaceSourceBinding::Materialized(
                    selected
                        .entry_for_repository(dependency.repository())
                        .unwrap()
                        .clone(),
                ),
            )]))
            .with_host_reads(host_reads.clone());
        invoke_with_prepared(original, input, &paths, sources).result
    };
    let Err(RepositoryRuleInvocationError::WorkspaceNeed(need)) =
        run(&epoch, &sources, &host_reads)
    else {
        panic!("File must be observed before terminal reads");
    };
    assert!(need.selected_entries().is_empty());
    let epoch = complete_file(&epoch, &need);
    let baseline = run(&epoch, &sources, &host_reads).unwrap();
    assert_eq!(baseline.consumed_inputs.label_paths.len(), 1);
    assert_eq!(
        baseline.consumed_inputs.label_paths.get(&used_label),
        paths.get(&used_label)
    );
    assert_eq!(
        baseline.consumed_inputs.label_reads,
        SmallMap::from_iter([(used_label.clone(), bytes(b"label"))])
    );
    assert_eq!(
        baseline.consumed_inputs.host_reads,
        SmallMap::from_iter([(used_host.clone(), bytes(b"host"))])
    );

    sources.insert(unused_label, bytes(b"different"));
    host_reads.insert(unused_host, bytes(b"different"));
    let unused_changed = run(&epoch, &sources, &host_reads).unwrap();
    assert_eq!(unused_changed.consumed_inputs, baseline.consumed_inputs);
    assert_eq!(
        unused_changed.workspace_realization,
        baseline.workspace_realization
    );

    sources.insert(used_label.clone(), bytes(b"LABEL"));
    host_reads.insert(used_host.clone(), bytes(b"HOST"));
    let used_changed = run(&epoch, &sources, &host_reads).unwrap();
    assert_eq!(
        used_changed.consumed_inputs.label_paths,
        baseline.consumed_inputs.label_paths
    );
    assert_eq!(
        used_changed.consumed_inputs.label_reads,
        SmallMap::from_iter([(used_label.clone(), bytes(b"LABEL"))])
    );
    assert_eq!(
        used_changed.consumed_inputs.host_reads,
        SmallMap::from_iter([(used_host.clone(), bytes(b"HOST"))])
    );
    assert_eq!(
        used_changed.workspace_realization,
        baseline.workspace_realization
    );

    host_reads.shift_remove(&used_host);
    assert!(
        matches!(run(&epoch, &sources, &host_reads), Err(RepositoryRuleInvocationError::HostReadNeed(needed)) if needed == used_host)
    );
    sources.shift_remove(&used_label);
    assert!(
        matches!(run(&epoch, &sources, &host_reads), Err(RepositoryRuleInvocationError::RepositorySourceNeed(needed)) if needed == used_label)
    );
}

#[tokio::test]
async fn general_replay_preserves_output_before_failure_and_never_host_opens_foreign_display() {
    let (epoch, demand) = binding(7).await;
    let original = "def implementation(ctx):\n    print('before')\n    ctx.execute(['arbitrary'],quiet=False)\n    fail('after-child')\n";
    let Err(RepositoryRuleInvocationError::WorkspaceNeed(need)) =
        attempt(original, &epoch, &demand).result
    else {
        panic!("new execute must suspend")
    };
    let epoch = epoch
        .complete(
            need.request().as_ref().clone(),
            RepositoryWorkspaceResult::Execute(slug_bzlmod_v2::RepositoryExecuteResult::new(
                0,
                Arc::from(&b"\xff"[..]),
                Arc::from(&b"\0err"[..]),
            )),
            RepositoryWorkspaceMode::Process,
            need.request().predecessor().entries().to_vec(),
        )
        .unwrap();
    let failure = attempt(original, &epoch, &demand);
    assert!(matches!(
        failure.result,
        Err(RepositoryRuleInvocationError::Evaluation(_))
    ));
    let events = failure.general_events.unwrap();
    assert_eq!(events.events().len(), 2);
    assert!(
        matches!(&events.events()[1],slug_events_v2::EvaluationEvent::RepositoryExecuteOutput { stdout,stderr,.. } if stdout.as_ref()==b"\xff" && stderr.as_ref()==b"\0err")
    );
    assert_eq!(
        events,
        attempt(original, &epoch, &demand).general_events.unwrap()
    );
    let (fresh, demand) = binding(8).await;
    let Err(RepositoryRuleInvocationError::WorkspaceNeed(next)) =
        attempt(original, &fresh, &demand).result
    else {
        panic!("fresh command must sample again")
    };
    let fresh_completed = fresh
        .complete(
            next.request().as_ref().clone(),
            RepositoryWorkspaceResult::Execute(slug_bzlmod_v2::RepositoryExecuteResult::new(
                0,
                Arc::from(&b"\xff"[..]),
                Arc::from(&b"\0err"[..]),
            )),
            RepositoryWorkspaceMode::Process,
            next.request().predecessor().entries().to_vec(),
        )
        .unwrap();
    let fresh_events = attempt(original, &fresh_completed, &demand)
        .general_events
        .unwrap();
    assert_ne!(events, fresh_events);
    assert_eq!(events.events()[0], fresh_events.events()[0]);
    for operation in [
        "ctx.path('/__slug_repositories__/foreign/data')",
        "ctx.read('/__slug_repositories__/foreign/data')",
    ] {
        let original = format!("def implementation(ctx):\n    {operation}\n");
        assert!(matches!(
            attempt(&original, &fresh, &demand).result,
            Err(RepositoryRuleInvocationError::WorkspaceUnsupported)
        ));
    }
}

#[tokio::test]
async fn general_own_labels_resolve_before_terminal_materialization_in_every_argv_position() {
    let (epoch, demand) = binding(7).await;
    let original = r#"
def implementation(ctx):
    own = Label("@@repo//pkg:data")
    if str(ctx.path(own)) != "/__slug_repositories__/ordinary/pkg/data": fail("own label root")
    ctx.file(own,"data",False)
    ctx.execute([own,ctx.path(own),"literal",own])
"#;
    let Err(RepositoryRuleInvocationError::WorkspaceNeed(first)) =
        attempt(original, &epoch, &demand).result
    else {
        panic!("own Label must produce File Need without source self-cycle")
    };
    let RepositoryWorkspaceOperation::File { path, body, mode } = first.request().operation()
    else {
        panic!("File")
    };
    assert_eq!(path, "pkg/data");
    let mut entries = first.request().predecessor().entries().to_vec();
    entries.push(entry("pkg", 0o755, RepositoryWorkspaceNode::Directory));
    entries.push(entry(
        path,
        *mode,
        RepositoryWorkspaceNode::File(body.clone()),
    ));
    let epoch = epoch
        .complete(
            first.request().as_ref().clone(),
            RepositoryWorkspaceResult::Unit,
            RepositoryWorkspaceMode::Archive,
            entries,
        )
        .unwrap();
    let Err(RepositoryRuleInvocationError::WorkspaceNeed(second)) =
        attempt(original, &epoch, &demand).result
    else {
        panic!("own argv Labels must not request own terminal source")
    };
    let RepositoryWorkspaceOperation::Execute(command) = second.request().operation() else {
        panic!("Execute")
    };
    assert!(
        matches!(&command.argv()[0],slug_bzlmod_v2::RepositoryWorkspaceArgument::Label {address,resolved} if address.repo()==first.request().reservation().repository() && resolved.path_str()=="/__slug_repositories__/ordinary/pkg/data")
    );
    assert!(matches!(
        &command.argv()[1],
        slug_bzlmod_v2::RepositoryWorkspaceArgument::Path(_)
    ));
    assert!(matches!(
        &command.argv()[3],
        slug_bzlmod_v2::RepositoryWorkspaceArgument::Label { .. }
    ));
    assert!(command.read_views().views().is_empty() && second.selected_entries().is_empty());
}

#[tokio::test]
async fn general_host_paths_observe_and_render_the_lexically_normalized_path() {
    let (epoch, demand) = binding(7).await;
    let source = r#"
def implementation(ctx):
    include = ctx.path("/usr/lib/gcc/version/../../../include/./c++")
    if str(include) != "/usr/include/c++":
        fail("expected a normalized host path")
    return ctx.repo_metadata(reproducible = include.exists)
"#;
    let expected = NormalizedAbsolutePath::new("/usr/include/c++").unwrap();
    assert!(matches!(
        attempt(source, &epoch, &demand).result,
        Err(RepositoryRuleInvocationError::HostPathNeed(path)) if path == expected
    ));
    let (_module, implementation) = implementation(source);
    let unused = NormalizedAbsolutePath::new("/usr/include/other").unwrap();
    let run = |exists, other| {
        let invocation = invoke_repository_rule_with_host_paths(
            implementation,
            &invocation_manifest(),
            &SmallMap::new(),
            &SmallMap::new(),
            &SmallMap::new(),
            &SmallMap::from_iter([(expected.clone(), exists), (unused.clone(), other)]),
            workspace_input(&epoch, &demand).unwrap(),
            RepositoryPlatform::new("linux", "x86_64"),
            RepositoryEnvironmentSnapshot::empty(),
            None,
        )
        .result
        .unwrap();
        assert_eq!(invocation.metadata.reproducible(), exists);
        invocation
    };
    let present = run(true, true);
    assert_eq!(
        present.consumed_inputs.host_paths,
        SmallMap::from_iter([(expected.clone(), true)])
    );
    assert_eq!(run(true, false).consumed_inputs, present.consumed_inputs);
    let absent = run(false, false);
    assert_eq!(
        absent.consumed_inputs.host_paths,
        SmallMap::from_iter([(expected, false)])
    );
    assert_eq!(absent.workspace_realization, present.workspace_realization);

    let write = "def implementation(ctx):\n    ctx.file('/usr/lib/../include/file', 'data')\n";
    assert!(matches!(
        attempt(write, &epoch, &demand).result,
        Err(RepositoryRuleInvocationError::WorkspaceUnsupported)
    ));
}

#[tokio::test]
async fn general_which_records_the_ordered_candidates_through_the_first_match() {
    use RepositoryWhichCandidate::Executable;
    use RepositoryWhichCandidate::Miss;
    let (epoch, demand) = binding(7).await;
    let (_module, implementation) =
        implementation("def implementation(ctx):\n    ctx.which('tool')\n");
    let manifest = invocation_manifest();
    let snapshot = RepositoryEnvironmentSnapshot::from_canonical(Arc::from([
        RepositoryEnvironmentEntry::new("PATH", "/first:/second:/third"),
    ]))
    .unwrap();
    let path = |value| NormalizedAbsolutePath::new(value).unwrap();
    let first = path("/first/tool");
    let second = path("/second/tool");
    let third = path("/third/tool");
    let run = |prepared: &PreparedRepositoryWhichCandidates| {
        invoke_repository_rule_with_host_paths(
            implementation,
            &manifest,
            &SmallMap::new(),
            &SmallMap::new(),
            prepared,
            &SmallMap::new(),
            workspace_input(&epoch, &demand).unwrap(),
            RepositoryPlatform::new("linux", "x86_64"),
            snapshot.clone(),
            None,
        )
        .result
    };
    let prefix = SmallMap::from_iter([(first.clone(), Miss), (second.clone(), Executable)]);
    let mut prepared = SmallMap::from_iter([
        (third.clone(), Miss),
        (second.clone(), Executable),
        (first.clone(), Miss),
    ]);
    let baseline = run(&prepared).unwrap();
    assert!(
        baseline
            .consumed_inputs
            .which_candidates
            .eq_ordered(&prefix)
    );
    assert_eq!(
        baseline.dynamic_environment(),
        &[CompactString::new("PATH")]
    );
    prepared.insert(third.clone(), Executable);
    assert_eq!(
        run(&prepared).unwrap().consumed_inputs,
        baseline.consumed_inputs
    );

    prepared.insert(first.clone(), Executable);
    let earlier = run(&prepared).unwrap();
    assert_eq!(
        earlier.consumed_inputs.which_candidates,
        SmallMap::from_iter([(first.clone(), Executable)])
    );
    assert_eq!(
        earlier.workspace_realization,
        baseline.workspace_realization
    );
    for (_, value) in prepared.iter_mut() {
        *value = Miss;
    }
    let exhausted = run(&prepared).unwrap();
    assert!(
        exhausted
            .consumed_inputs
            .which_candidates
            .eq_ordered(&SmallMap::from_iter([
                (first.clone(), Miss),
                (second.clone(), Miss),
                (third, Miss),
            ]))
    );
    assert_eq!(
        exhausted.workspace_realization,
        baseline.workspace_realization
    );
    prepared.insert(second, Executable);
    prepared.shift_remove(&first);
    assert!(
        matches!(run(&prepared), Err(RepositoryRuleInvocationError::WhichNeed(needed)) if needed == first)
    );
}

#[tokio::test]
async fn general_normalized_foreign_displays_refuse_before_host_lookup_or_need() {
    let (epoch, demand) = binding(7).await;
    for expression in [
        "ctx.path('/tmp/../__slug_repositories__/v1/foreign/file')",
        "ctx.read('/tmp/../__slug_repositories__/v1/foreign/file')",
    ] {
        let source = format!("def implementation(ctx):\n    {expression}\n");
        assert!(matches!(
            attempt(&source, &epoch, &demand).result,
            Err(RepositoryRuleInvocationError::WorkspaceUnsupported)
        ));
    }
    let source = "def implementation(ctx):\n    ctx.path('/tmp').get_child('..','__slug_repositories__','v1','foreign','file')\n";
    let (_module, implementation) = implementation(source);
    let input = workspace_input(&epoch, &demand).unwrap();
    let host = SmallMap::from_iter([(NormalizedAbsolutePath::new("/tmp").unwrap(), true)]);
    let child = invoke_repository_rule_with_host_paths(
        implementation,
        &invocation_manifest(),
        &SmallMap::new(),
        &SmallMap::new(),
        &SmallMap::new(),
        &host,
        input,
        RepositoryPlatform::new("linux", "x86_64"),
        RepositoryEnvironmentSnapshot::empty(),
        None,
    );
    assert!(matches!(
        child.result,
        Err(RepositoryRuleInvocationError::WorkspaceUnsupported)
    ));
    assert!(attempt("def implementation(ctx):\n    if ctx.path('/tmp/../__slug_repositories__/ordinary/file') != ctx.path('file'): fail('own normalized path')\n",&epoch,&demand).result.is_ok());
}

#[tokio::test]
async fn general_dirname_refuses_above_anchor_and_preserves_owned_parent() {
    let (epoch, demand) = binding(7).await;
    assert!(matches!(
        attempt(
            "def implementation(ctx):\n    ctx.path('.').dirname\n",
            &epoch,
            &demand
        )
        .result,
        Err(RepositoryRuleInvocationError::WorkspaceUnsupported)
    ));
    assert!(attempt("def implementation(ctx):\n    if ctx.path('child').dirname != ctx.path('.'): fail('owned dirname')\n",&epoch,&demand).result.is_ok());
}
