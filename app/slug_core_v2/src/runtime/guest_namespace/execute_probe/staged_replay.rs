use std::num::NonZeroUsize;

use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;

use super::*;
use crate::runtime::dice::tests::general_repository_archive_tests::write_archive;

struct StagedInputs {
    directory: tempfile::TempDir,
    generator_sha: String,
    first: url::Url,
    first_sha: String,
    second: url::Url,
    second_sha: String,
}

fn staged_inputs() -> StagedInputs {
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
    StagedInputs {
        directory: inputs,
        generator_sha,
        first: url::Url::from_file_path(first).unwrap(),
        first_sha,
        second: url::Url::from_file_path(second).unwrap(),
        second_sha,
    }
}

#[test]
#[ignore = "requires the installed native helper and host GNU as/ld"]
fn installed_selected_replay_survives_configured_writer_handoff() {
    let inputs = staged_inputs();
    let StagedInputs {
        generator_sha,
        first,
        first_sha,
        second,
        second_sha,
        ..
    } = &inputs;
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
    let (fixture, request) = staged_fixture(
        &inputs,
        &source,
        "use_repo(e, 'other')\n",
        "load('@proof//:inputs.bzl', 'deps')\nfilegroup(name='use', srcs=deps)\n",
        2,
    );
    let runtime = &fixture.runtime;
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

    let mut active = WorkspaceRuntime::prepare_selected_extension_in_command(
        guard,
        proof_query(&fixture),
        key(&fixture),
    )
    .unwrap_or_else(|error| panic!("selected Query preparation: {error:#?}"));
    let mut query = active.execute_native_selected_view(None, true).unwrap();
    assert_eq!(query.result().return_code(), 81);
    let mut prior = active
        .authorize_selected_process_replay(&mut query, None)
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
    let completed = active
        .authorize_selected_process_replay(&mut generate, Some(&prior))
        .unwrap();
    assert_eq!(completed.records().unwrap().completed(), 2);

    let root = configured_deps_root(runtime, "//:use");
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

#[test]
#[ignore = "requires the installed native helper and host GNU as/ld"]
fn installed_ordinary_successor_rebinds_replay_after_writer_handoff() {
    use crate::runtime::dice::source_service::SourceServiceError;
    use crate::runtime::repository_physical_root::NativeResourceBank;
    use crate::runtime::repository_physical_root::ViewComparison;

    let inputs = staged_inputs();
    let StagedInputs {
        generator_sha,
        first,
        first_sha,
        second,
        second_sha,
        ..
    } = &inputs;
    let source = format!(
        r#"
def _archive(ctx):
    ctx.download_and_extract(ctx.attr.url, sha256=ctx.attr.sha, type='tar.xz')
archive = repository_rule(implementation=_archive, attrs={{'url': attr.string(), 'sha': attr.string()}})
def _first(ctx):
    archive(name='first_input', url='{first}', sha='{first_sha}')
def _second(ctx):
    archive(name='second_input', url='{second}', sha='{second_sha}')
first_ext = module_extension(implementation=_first)
second_ext = module_extension(implementation=_second)

def _proof(ctx):
    ctx.file('BUILD.bazel', "exports_files(['replay'])\n", executable=False)
    ctx.file('replay', ctx.attr.result, executable=False)
proof = repository_rule(implementation=_proof, attrs={{'result': attr.string()}})

def _paths(ctx):
    for mod in ctx.modules:
        for tag in mod.tags.inputs:
            first_path = ctx.path(tag.first)
            second_path = ctx.path(tag.second)
            return [first_path, second_path]
    fail('missing staged inputs')

def impl(ctx):
    tool = ctx.path('generator')
    ctx.download(url='https://selected-generator.invalid/generator', output=tool, sha256='{generator_sha}', executable=True)
    query = ctx.execute([tool, 'Query'])
    generate = ctx.execute([tool, 'Generate'] + _paths(ctx))
    if query.return_code != 81 or generate.return_code != 71:
        fail('different process result')
    proof(name='proof', result=str(query.return_code) + ':' + str(generate.return_code))

input_tag = tag_class(attrs={{'first': attr.label(mandatory=True), 'second': attr.label(mandatory=True)}})
ext = module_extension(implementation=impl, tag_classes={{'inputs': input_tag}})
"#
    );
    let (fixture, mut request) = staged_fixture(
        &inputs,
        &source,
        "a=use_extension('//:ext.bzl','first_ext')\nuse_repo(a, 'first_input')\n\
         b=use_extension('//:ext.bzl','second_ext')\nuse_repo(b, 'second_input')\n\
         e.inputs(first='@first_input//:value', second='@second_input//:value')\n",
        "filegroup(name='use', srcs=['@proof//:replay'])\n",
        3,
    );
    request.guest_namespace = Some(
        guest(11)
            .with_label_data(slug_bzlmod_v2::GuestLabelDataPolicy::IssuedFileLeaves {
                max_witnesses: 8,
            })
            .unwrap(),
    );
    let runtime = &fixture.runtime;
    let root = configured_deps_root(runtime, "//:use");
    let tool_policy = selected_tool_source::tests::key(&fixture).policy();
    let NativeCommandOutcome::Claimed(first) = runtime
        .drive_ordinary_extension_discovery(request, root.clone(), *fixture.key.policy())
        .unwrap()
    else {
        panic!("configured query must first claim Query");
    };
    assert!(first.predecessor().unwrap().is_none());
    let first_command = first.guard.command();
    let session = first_command.repository_session;
    let initial_writer = first_command.current_workspace_epoch().lease().unwrap();
    let initial_scope = first_command.extension_discovery_scope().unwrap().dupe();
    let decoder_bytes = 2 * slug_bzlmod_v2::RepositoryWorkspaceBody::decode_scratch_bytes();
    assert!(matches!(
        first_command.workspace_progress.as_ref().unwrap().replay_comparison_state(&initial_scope),
        Some((lease, "ready", bytes, _)) if lease == initial_writer && bytes == decoder_bytes
    ));
    let mut first = first.prepare(tool_policy).unwrap();
    let mut query = first.execute_native_selected_view(None, true).unwrap();
    assert_eq!(query.result().return_code(), 81);
    let captured = query.result().dupe();
    let prior = first
        .authorize_selected_process_replay(&mut query, None)
        .unwrap();
    drop(query);

    // The serial Label reads finalize the first Archive before demanding
    // the second reservation, which opens the next writer before Generate.
    let NativeCommandOutcome::Claimed(mut next) = first
        .resume_ordinary(root.clone(), &prior)
        .unwrap_or_else(|error| panic!("claim after writer handoff: {error}"))
    else {
        panic!("archived inputs must lead to a second Execute");
    };
    let next_command = next.guard.command();
    assert_eq!(next_command.repository_session, session);
    assert_ne!(
        next_command.current_workspace_epoch().lease(),
        Some(initial_writer)
    );
    let next_scope = next_command.extension_discovery_scope().unwrap().dupe();
    assert_eq!(next_scope.work_deadline(), initial_scope.work_deadline());
    assert_eq!(
        next_scope.cleanup_deadline(),
        initial_scope.cleanup_deadline()
    );
    assert!(initial_scope.check().is_err());
    assert!(prior.records().is_err());

    let bank = next_scope.command_resources().unwrap();
    assert!(Arc::ptr_eq(
        bank,
        initial_scope.command_resources().unwrap()
    ));
    let next_lease = next_command.current_workspace_epoch().lease().unwrap();
    let budget = bank.retained_descriptor_budget();
    let baseline = budget.used_bytes();
    let limit = budget.limit_bytes();
    let active = || runtime.repository_materializer.session_is_active(session);
    let progress = next
        .guard
        .command
        .as_mut()
        .unwrap()
        .workspace_progress
        .as_mut()
        .unwrap();
    assert_eq!(
        progress.replay_comparison_state(&next_scope),
        Some((next_lease, "parked", 0, baseline)),
    );
    assert!(matches!(
        progress.admit_replay_comparison_for_test(&next_scope, initial_writer, &active),
        Err(PhysicalRootError::Reservation)
    ));
    assert!(matches!(
        progress.admit_replay_comparison_for_test(&initial_scope, next_lease, &active),
        Err(PhysicalRootError::SourceService(
            SourceServiceError::ForeignScope
        ))
    ));

    // These tiny archived inputs do not create a reclaimable packed encoder.
    let inline = slug_bzlmod_v2::RepositoryWorkspaceBody::inline_comparison_scratch_bytes();
    let shortage = bank
        .reserve_optional(limit - baseline - inline + 1, 0, 0)
        .unwrap();
    let before = budget.used_bytes();
    assert!(matches!(
        progress.admit_replay_comparison_for_test(&next_scope, next_lease, &active),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes, used, requested, limit,
        }) if used + requested == limit + 1 && requested == inline as u64
    ));
    assert_eq!(budget.used_bytes(), before);
    drop(shortage);

    let exact = inline + ViewComparison::control_bytes();
    let held = bank
        .reserve_optional(limit - baseline - exact, 0, 0)
        .unwrap();
    assert_eq!(
        progress
            .admit_replay_comparison_for_test(&next_scope, next_lease, &active)
            .unwrap(),
        limit
    );
    assert_eq!(
        progress.replay_comparison_state(&next_scope),
        Some((next_lease, "parked", 0, limit - exact)),
    );
    drop(held);
    assert_eq!(budget.used_bytes(), baseline);
    assert!(
        runtime
            .native_demand_sessions
            .take_trace()
            .contains(&NativeDemandTestTrace::WorkspaceWriterStageAdvanced)
    );
    assert_eq!(next.observed.prefix().owner(), fixture.key.owner());
    assert_eq!(next.observed.prefix().process_index(), 1);
    let mut predecessor = next.predecessor().unwrap().unwrap();
    assert!(Arc::ptr_eq(predecessor.command_scope(), &next_scope));
    assert!(
        predecessor
            .records()
            .unwrap()
            .result()
            .same_instance(&captured)
    );

    let mut next = next.prepare(tool_policy).unwrap();
    let mut generate = next
        .execute_native_selected_view(Some(&mut predecessor), false)
        .unwrap();
    assert_eq!(generate.result().return_code(), 71);
    let completed = next
        .authorize_selected_process_replay(&mut generate, Some(&predecessor))
        .unwrap();
    assert_eq!(completed.records().unwrap().completed(), 2);
    let NativeCommandOutcome::Complete(result) = next.resume_ordinary(root, &completed).unwrap()
    else {
        panic!("Generate must complete the configured query");
    };
    let labels = result
        .accepted
        .terminal_for_test()
        .as_ref()
        .as_ref()
        .unwrap()
        .starlark_label_stdout();
    assert!(labels.contains("@@//:use\n") && labels.contains("//:replay\n"));
    let native = runtime.native_demand_sessions.state.lock().unwrap();
    let proof = native
        .accepted
        .selected
        .repository_requests()
        .iter()
        .find(|request| request.id.canonical_repo.as_str() == "+ext+proof")
        .unwrap();
    let RepositoryMaterializationKind::GeneralWorkspace(proof) = &proof.kind else {
        panic!("expected the original generated proof repository");
    };
    let replay = proof.final_state().entry("replay").unwrap();
    let slug_bzlmod_v2::RepositoryWorkspaceNode::File(body) = replay.node() else {
        panic!("missing generated replay bytes");
    };
    let mut bytes = [0; 5];
    assert!(body.copy_into(0, &mut bytes));
    assert_eq!(&bytes, b"81:71");
    assert!(next_scope.check().is_err());
    assert!(completed.records().is_err());
}

fn staged_fixture(
    inputs: &StagedInputs,
    source: &str,
    module_directives: &str,
    build: &str,
    publications: usize,
) -> (Fixture, NativeDemandRequestInputBundle) {
    let mut fixture = Fixture::new(source);
    let workspace = fixture.workspace.path();
    let module = workspace.join("MODULE.bazel");
    let mut contents = fs::read_to_string(&module).unwrap();
    contents.push_str(module_directives);
    fs::write(module, contents).unwrap();
    fs::write(workspace.join("BUILD.bazel"), build).unwrap();
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(512 << 20, 512, 8 << 30).unwrap(),
    )
    .unwrap();
    fixture
        .runtime
        .enable_general_repository_workspaces_for_test(
            resources,
            RepositoryWorkspaceRetentionLimits::new(2, 16 << 20, 1 << 30).unwrap(),
        )
        .unwrap();
    fixture.runtime.enable_repository_writer_stages_for_test(
        NonZeroUsize::new(1).unwrap(),
        NonZeroUsize::new(publications).unwrap(),
        SourceServiceLimits::default().into(),
        false,
    );
    let request = NativeDemandRequestInputBundle {
        runtime_sources: Some(host_leaf_policy(&fixture.runtime, &[], &[], &[])),
        guest_namespace: Some(guest(11)),
        lockfile_mode: LockfileMode::Off,
        archive_distdirs: crate::runtime::ArchiveDistdirPolicy::from_request(
            workspace,
            &[inputs.directory.path().to_str().unwrap().to_owned()],
        )
        .unwrap(),
        ..NativeDemandRequestInputBundle::normalized_initial()
    };
    (fixture, request)
}
