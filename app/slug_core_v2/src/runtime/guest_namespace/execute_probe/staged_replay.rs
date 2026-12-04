use super::*;

#[test]
#[ignore = "requires the installed native helper and host GNU as/ld"]
fn installed_selected_replay_survives_configured_writer_handoff() {
    use std::num::NonZeroUsize;

    use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;

    use crate::runtime::dice::tests::general_repository_archive_tests::write_archive;

    let inputs = tempfile::tempdir().unwrap();
    let asm = inputs.path().join("generator.S");
    let object = inputs.path().join("generator.o");
    let generator = inputs.path().join("generator");
    fs::write(
        &asm,
        ".text\n.global _start\n_start:\n mov 16(%rsp),%rax\n movzbl (%rax),%edi\n mov $60,%eax\n syscall\n",
    )
    .unwrap();
    for (program, output, input) in [
        ("/usr/bin/as", &object, &asm),
        ("/usr/bin/ld", &generator, &object),
    ] {
        assert!(
            Command::new(program)
                .arg("-o")
                .arg(output)
                .arg(input)
                .status()
                .unwrap()
                .success()
        );
    }
    let generator_sha = hex::encode(sha2::Sha256::digest(fs::read(&generator).unwrap()));
    let first = inputs.path().join("first.tar.xz");
    let second = inputs.path().join("second.tar.xz");
    let first_sha = write_archive(
        &first,
        &[
            ("BUILD.bazel", b"exports_files(['value', 'replay'])\n"),
            ("value", b"first"),
            (
                "inputs.bzl",
                b"deps = ['@proof//:replay', '@other//:value']\n",
            ),
        ],
    );
    let second_sha = write_archive(
        &second,
        &[
            ("BUILD.bazel", b"exports_files(['value'])\n"),
            ("value", b"second"),
        ],
    );
    let first = url::Url::from_file_path(first).unwrap();
    let second = url::Url::from_file_path(second).unwrap();
    let source = format!(
        r#"
def _proof(ctx):
    ctx.download_and_extract("{first}", sha256="{first_sha}", type="tar.xz")
    ctx.file("replay", ctx.attr.result)
def _other(ctx):
    ctx.download_and_extract("{second}", sha256="{second_sha}", type="tar.xz")
proof = repository_rule(implementation=_proof, attrs={{"result": attr.string()}})
other = repository_rule(implementation=_other)
def impl(ctx):
    tool = ctx.path("generator")
    ctx.download(url="https://selected-generator.invalid/generator", output=tool, sha256="{generator_sha}", executable=True)
    query = ctx.execute([tool, "Query"])
    generate = ctx.execute([tool, "Generate"])
    if query.return_code != 81 or generate.return_code != 71:
        fail("different process result")
    proof(name="proof", result=str(query.return_code) + ":" + str(generate.return_code))
    other(name="other")
ext = module_extension(implementation=impl)
"#
    );
    let mut fixture = Fixture::new(&source);
    let module = fixture.workspace.path().join("MODULE.bazel");
    let mut contents = fs::read_to_string(&module).unwrap();
    contents.push_str("use_repo(e, 'other')\n");
    fs::write(module, contents).unwrap();
    fs::write(
        fixture.workspace.path().join("BUILD.bazel"),
        "load('@proof//:inputs.bzl', 'deps')\nfilegroup(name='use', srcs=deps)\n",
    )
    .unwrap();
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(512 << 20, 512, 8 << 30).unwrap(),
    )
    .unwrap();
    fixture
        .runtime
        .enable_general_repository_workspaces_for_test(
            resources.clone(),
            RepositoryWorkspaceRetentionLimits::new(2, 16 << 20, 1 << 30).unwrap(),
        )
        .unwrap();
    fixture.runtime.enable_repository_writer_stages_for_test(
        NonZeroUsize::new(1).unwrap(),
        NonZeroUsize::new(2).unwrap(),
        SourceServiceLimits::default().into(),
        false,
    );
    let runtime = &fixture.runtime;
    let mut request = NativeDemandRequestInputBundle::normalized_initial();
    request.runtime_sources = Some(host_leaf_policy(runtime, &[], &[], &[]));
    request.guest_namespace = Some(guest(11));
    request.lockfile_mode = LockfileMode::Off;
    request.archive_distdirs = crate::runtime::ArchiveDistdirPolicy::from_request(
        fixture.workspace.path(),
        &[inputs.path().to_str().unwrap().to_owned()],
    )
    .unwrap();
    let guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command_with_inputs(request)
            .unwrap()
            .into_command(),
    );
    let source_scope = guard.command().command_scope.clone().unwrap();
    assert!(guard.command().owns_command_scope);
    assert!(!source_scope.limits().allow_network);
    let writer = guard.command().current_workspace_epoch().lease().unwrap();
    let command = RepositoryWorkspaceCommand::new(
        source_scope.workspace().dupe(),
        writer,
        RepositoryWorkspaceRetentionLimits::new(1, 1 << 20, 1 << 20).unwrap(),
        resources,
        source_scope.clone(),
        &|| true,
    )
    .unwrap();

    let mut active = WorkspaceRuntime::prepare_selected_extension_in_command(
        guard,
        proof_query(&fixture),
        key(&fixture),
    )
    .unwrap_or_else(|error| panic!("selected Query preparation: {error:#?}"));
    let mut query = active.execute_native_selected_view(None, true).unwrap();
    assert_eq!(query.result().return_code(), 81);
    let mut prior = command
        .authorize_selected_process_replay(&mut query, None, &runtime.scratch_resources, &|| true)
        .unwrap();
    let next = SelectedGuestNamespaceFactsKey::new(RuntimeSourceProfileKey::new(
        SelectedExtensionToolSourceRequestsKey::new(
            fixture.key.after_process().unwrap(),
            selected_tool_source::tests::key(&fixture).policy(),
        ),
    ));
    let mut active = active.prepare_next(next, &prior).unwrap();
    let mut generate = active
        .execute_native_selected_view(Some(&mut prior), false)
        .unwrap();
    assert_eq!(generate.result().return_code(), 71);
    let completed = command
        .authorize_selected_process_replay(
            &mut generate,
            Some(&prior),
            &runtime.scratch_resources,
            &|| true,
        )
        .unwrap();
    assert_eq!(completed.records().unwrap().completed(), 2);

    const LABEL: &str = "//:use";
    let host = runtime.process_host.default_configuration_inputs().unwrap();
    let root = CqueryCommandRoot {
        expression: QueryExpression::parse("deps(//:use)").unwrap(),
        workspace: source_scope.workspace().dupe(),
        base_configuration: ConfigurationKey::from_slug(
            SlugConfiguration::default_target(&host).unwrap(),
        ),
        configuration_overlay: CommandConfigurationOverlay::new(Arc::from([])),
        roots: Arc::from([CqueryRootTarget {
            requested: Arc::from(LABEL),
            canonical: CanonicalLabel::parse("@@//:use").unwrap(),
        }]),
        literal_roots: Arc::from([(Arc::from(LABEL), 0)]),
        include_implicit: false,
        include_tool: true,
    };
    let result = active
        .finish(root, &completed)
        .unwrap_or_else(|error| panic!("configured replay after selected Generate: {error:#?}"));
    assert!(
        runtime
            .native_demand_sessions
            .take_trace()
            .contains(&NativeDemandTestTrace::WorkspaceWriterStageAdvanced)
    );
    let labels = result
        .accepted
        .terminal_for_test()
        .as_ref()
        .as_ref()
        .unwrap()
        .starlark_label_stdout();
    assert!(labels.contains("@@//:use\n"), "{labels}");
    assert!(
        labels.contains("//:replay\n") && labels.contains("//:value\n"),
        "{labels}"
    );
    let native = runtime.native_demand_sessions.state.lock().unwrap();
    let mut roots = native
        .accepted
        .selected
        .repository_requests()
        .iter()
        .filter_map(|request| match &request.kind {
            RepositoryMaterializationKind::GeneralWorkspace(realization) => Some(realization),
            _ => None,
        });
    let first = roots
        .find(|root| root.final_state().entry("replay").is_some())
        .unwrap();
    assert_eq!(first.reservation().lease(), writer);
    let replay = first.final_state().entry("replay").unwrap();
    let slug_bzlmod_v2::RepositoryWorkspaceNode::File(body) = replay.node() else {
        panic!("missing generated replay bytes");
    };
    let mut bytes = [0; 5];
    assert!(body.copy_into(0, &mut bytes));
    assert_eq!(&bytes, b"81:71");
    let other = native
        .accepted
        .selected
        .repository_requests()
        .iter()
        .find_map(|request| {
            let RepositoryMaterializationKind::GeneralWorkspace(root) = &request.kind else {
                return None;
            };
            (root.reservation().lease() != writer).then_some(root)
        })
        .unwrap();
    assert!(other.final_state().entry("value").is_some());
    assert!(completed.records().is_err());
}
