//! Supervised locked Query and Generate on the unchanged Slug crate-universe source.
use std::num::NonZeroU64;
use std::num::NonZeroUsize;
use std::path::Path;
use std::time::Duration;
use std::time::Instant;

use slug_bzlmod_v2::GuestLabelDataPolicy;
use slug_bzlmod_v2::GuestNamespaceLimits;
use slug_bzlmod_v2::GuestNamespacePolicy;
use slug_bzlmod_v2::RepositoryEnvironmentEntry;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
use slug_bzlmod_v2::RuntimeSourceDeclarationPolicy;
use slug_bzlmod_v2::SelectedToolOperand;
use slug_bzlmod_v2::SelectedToolRole;
use slug_bzlmod_v2::SelectedToolSourcesPolicy;
use slug_loading_v2::RuntimeSourceProfileKey;
use slug_loading_v2::SelectedExtensionToolSourceRequestsKey;
use slug_loading_v2::SelectedGuestNamespaceFactsKey;
use slug_workspace_v2::ElfMetadataPolicy;

use super::*;
use crate::runtime::ProcessHostOwner;
use crate::runtime::dice::guest_namespace::tests::execute_probe;
use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
use crate::runtime::repository_physical_root::RepositoryRootResources;
use crate::runtime::repository_physical_root::RepositoryWorkspaceCommand;

struct StagedProbeReport<'a> {
    runtime: &'a WorkspaceRuntime,
    resources: Arc<RepositoryRootResources>,
}

impl Drop for StagedProbeReport<'_> {
    fn drop(&mut self) {
        let handoffs = self
            .runtime
            .native_demand_sessions
            .take_trace()
            .iter()
            .filter(|event| **event == NativeDemandTestTrace::WorkspaceWriterStageAdvanced)
            .count();
        let peak = self.resources.snapshot();
        println!(
            "PINNED_STAGES handoffs={handoffs} peak_retained_bytes={} peak_native_fds={} peak_backing_bytes={}",
            peak.peak_retained_bytes, peak.peak_native_fds, peak.peak_backing_bytes,
        );
    }
}

#[cfg(feature = "native-probe-observer")]
struct GenuineWorkspaceProfile(crate::runtime::probe_observer::ProbeGuard);

#[cfg(feature = "native-probe-observer")]
impl Drop for GenuineWorkspaceProfile {
    fn drop(&mut self) {
        let observer = self.0.observer();
        println!("PINNED_PHASE_PROFILE {}", observer.phase_profile());
        let mut progress = observer.workspace_progress_report();
        progress["root_frontiers"] = observer.root_frontier_report();
        progress["workspace_setup"] = observer.workspace_setup_report();
        progress["writer_wait"] = observer.writer_wait_report();
        if let Some(refusal) = observer.source_attempt_refusal() {
            progress["source_attempt_refusal"] = refusal.report();
        }
        println!("PINNED_WORKSPACE_PROFILE {progress}");
    }
}

#[test]
#[ignore = "requires the supervised checkout, pinned distdir and installed native helper"]
fn actual_slug_crates_executes_locked_query_and_generate() {
    execute_genuine_extension(GenuineTerminal::Capture);
}

#[test]
#[ignore = "requires the supervised checkout, pinned distdir and installed native helper"]
fn actual_slug_crates_publishes_locked_generate() {
    execute_genuine_extension(GenuineTerminal::HubQuery);
}

#[test]
#[ignore = "requires the supervised checkout, pinned distdir and installed native helper"]
fn actual_slug_cquery_consumes_crate_universe_replay() {
    execute_genuine_extension(GenuineTerminal::SelfCquery { general: false });
}

#[test]
#[ignore = "requires the supervised checkout, pinned distdir and installed native helper"]
fn actual_slug_cquery_consumes_crate_replay_with_general_runner() {
    execute_genuine_extension(GenuineTerminal::SelfCquery { general: true });
}

#[test]
#[ignore = "requires the supervised checkout, pinned distdir and installed native helper"]
fn actual_slug_selected_tool_views_renew_without_copying_the_tree() {
    execute_genuine_extension(GenuineTerminal::NativeToolViews);
}

enum GenuineTerminal {
    NativeToolViews,
    Capture,
    HubQuery,
    SelfCquery { general: bool },
}

fn execute_genuine_extension(terminal: GenuineTerminal) {
    let workspace = std::env::current_dir().unwrap();
    #[cfg(feature = "native-probe-observer")]
    let profile = std::env::var_os("SLUG_GENUINE_QUERY_WORKSPACE_PROFILE").map(|_| {
        GenuineWorkspaceProfile(
            crate::runtime::probe_observer::ProbeGuard::install_for_test().unwrap(),
        )
    });
    let mut runtime = WorkspaceRuntime::new(&workspace, ProcessHostOwner::native()).unwrap();
    #[cfg(feature = "native-probe-observer")]
    if let Some(profile) = &profile {
        runtime.attach_probe_observer(profile.0.observer());
    }
    let policy = execute_probe::cargo_policy(
        &runtime,
        true,
        &["libz.so.1"],
        &[Path::new("/etc/malloc.conf")],
    );
    let registry = std::env::var("SLUG_GENUINE_QUERY_REGISTRY").unwrap();
    let distdirs = std::env::var_os("SLUG_GENUINE_QUERY_DISTDIR").unwrap();
    let distdirs: Vec<_> = std::env::split_paths(&distdirs)
        .map(|path| path.into_os_string().into_string().unwrap())
        .collect();
    assert!(registry.starts_with("file://"));
    let normalized = runtime.repository_materializer.workspace().dupe();
    let mut request = NativeDemandRequestInputBundle::normalized_initial();
    request.registry_urls = RegistryUrls::from_request(&workspace, &[registry]).unwrap();
    let repository_cache = std::env::var("SLUG_GENUINE_QUERY_CACHE").ok();
    request.archive_distdirs = crate::runtime::ArchiveDistdirPolicy::from_request_with_cache(
        &workspace,
        &distdirs,
        repository_cache.as_deref(),
    )
    .unwrap();
    request.lockfile_mode = LockfileMode::Off;
    let mut repository_environment = vec![RepositoryEnvironmentEntry::new("CC", "/usr/bin/gcc")];
    if let Some(config) = std::env::var_os("SLUG_GENUINE_QUERY_GIT_CONFIG") {
        let config = config
            .into_string()
            .expect("Git configuration path must be UTF-8");
        let path = Path::new(&config);
        assert!(
            path.is_absolute() && path.is_file(),
            "select a prepared Git configuration file"
        );
        repository_environment.extend([
            RepositoryEnvironmentEntry::new("GIT_CONFIG_GLOBAL", config),
            RepositoryEnvironmentEntry::new("GIT_CONFIG_NOSYSTEM", "1"),
        ]);
    }
    repository_environment.extend([
        RepositoryEnvironmentEntry::new(
            "HOME",
            crate::runtime::repository_process_wire::SELECTED_SCRATCH_ROOT,
        ),
        RepositoryEnvironmentEntry::new("PATH", "/usr/bin:/bin"),
    ]);
    request.repository_environment =
        RepositoryEnvironmentSnapshot::from_canonical(repository_environment).unwrap();
    request.runtime_sources = Some(policy);
    request.guest_namespace = Some(
        GuestNamespacePolicy::new(
            1001,
            1002,
            1001,
            1002,
            9,
            7,
            8,
            0o755,
            GuestNamespaceLimits::default(),
        )
        .and_then(|policy| {
            policy.with_label_data(GuestLabelDataPolicy::IssuedFileLeaves { max_witnesses: 64 })
        })
        .unwrap(),
    );
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(512 << 20, 512, 8 << 30).unwrap(),
    )
    .unwrap();
    let writer_stage = std::env::var("SLUG_GENUINE_QUERY_STAGE_ROOTS")
        .ok()
        .map(|value| value.parse::<NonZeroUsize>().unwrap());
    let count_charges = std::env::var_os("SLUG_GENUINE_QUERY_SOURCE_CHARGE_CENSUS").is_some();
    assert!(
        writer_stage.is_none() || !count_charges,
        "the source-charge census requires the single-scope probe",
    );
    if matches!(
        terminal,
        GenuineTerminal::SelfCquery { general: true } | GenuineTerminal::NativeToolViews
    ) || writer_stage.is_some()
    {
        runtime
            .enable_general_repository_workspaces_for_test(
                resources.clone(),
                RepositoryWorkspaceRetentionLimits::new(128, 16 << 20, 1 << 30).unwrap(),
            )
            .unwrap();
    }
    if let Some(target) = writer_stage {
        use source_service::SourceCounter::{DecodedBytes, SourceAttempts, WrittenBytes};

        assert!(target.get() <= 128, "writer stage exceeds the root limit");
        // Qualification budgets for this request. The writer's stage limits
        // and original work/cleanup deadlines carry through every handoff.
        let limits = source_service::SourceServiceLimits::default();
        let work = source_service::SourceWorkBudget::from(limits)
            .with_limit(SourceAttempts, NonZeroU64::new(512).unwrap())
            .with_limit(DecodedBytes, NonZeroU64::new(6 << 30).unwrap())
            .with_limit(WrittenBytes, NonZeroU64::new(6 << 30).unwrap());
        runtime.enable_repository_writer_stages_for_test(
            target,
            NonZeroUsize::new(512).unwrap(),
            work,
            false,
        );
    }
    let _stage_report = writer_stage.map(|_| StagedProbeReport {
        runtime: &runtime,
        resources: resources.clone(),
    });
    let started = Instant::now();
    let (scope, mut guard, _source_charge_census) = if writer_stage.is_some() {
        let command = runtime
            .begin_native_demand_command_with_inputs(request.clone())
            .unwrap()
            .into_command();
        assert!(command.owns_command_scope);
        let scope = command.command_scope.clone().unwrap();
        (scope, NativeDemandAbortGuard::new(command), None)
    } else {
        let deadline = started + Duration::from_secs(27);
        let mut scope = source_service::SourceServiceScope::new_command(
            normalized.dupe(),
            deadline,
            deadline + Duration::from_secs(3),
            source_service::SourceServiceLimits {
                allow_network: false,
                ..source_service::SourceServiceLimits::default()
            },
            resources,
        )
        .unwrap();
        let census = count_charges
            .then(|| source_service::SourceServiceScope::source_charge_census_for_test(&mut scope));
        let command = runtime
            .begin_native_demand_command_with_scope(request.clone(), Some(&scope))
            .unwrap()
            .into_command();
        (scope, NativeDemandAbortGuard::new(command), census)
    };
    let deadline = scope.work_deadline();
    let owner_key = SelectedPreparationOwnerKey::new(
        normalized.dupe(),
        &ApparentRepoName::new("slug_crates").unwrap(),
        runtime.image_resources.descriptor_budget(),
    )
    .unwrap();
    let found = runtime.resolve_preparation_owner(&mut guard, &owner_key, 128, deadline, None);
    let owner = if writer_stage.is_some() {
        found
    } else {
        selected_tool_source::prepare::finalize(&runtime, &mut guard, found, deadline)
    }
    .expect("normal root route selects the pinned extension owner");
    assert_eq!(owner.requested().as_str(), "rules_rust++crate+slug_crates");
    println!("PINNED_QUERY owner=rules_rust++crate+slug_crates");
    let checkpoint = slug_loading_v2::HostSelectedExtensionScratchPrefixKey::new(
        normalized.dupe(),
        owner.owner().dupe(),
        SelectedScratchPolicy::plain(),
    );
    let next_checkpoint = checkpoint.after_process().unwrap();
    let query = RootQueryCommandObservationKey::new(
        normalized,
        "@slug_crates//:all",
        QueryOrder::Auto,
        QueryPolicy::default(),
        QueryOutputCompletion::Standard,
    )
    .unwrap();
    let key = SelectedGuestNamespaceFactsKey::new(RuntimeSourceProfileKey::new(
        SelectedExtensionToolSourceRequestsKey::new(
            checkpoint,
            genuine_root::inputs_tool_policy().unwrap(),
        ),
    ));
    let mut active = if writer_stage.is_some() {
        WorkspaceRuntime::prepare_selected_extension_in_command(guard, query.clone(), key)
    } else {
        runtime.prepare_selected_extension_first_active(request, query.clone(), key, &scope)
    }
    .expect("prepare the unchanged pinned extension's first process");
    if matches!(terminal, GenuineTerminal::NativeToolViews) {
        let facts = active.view().facts();
        let tools = facts.profile().tool_sources();
        let rustc = tools
            .sources()
            .find(|source| source.operand().role == SelectedToolRole::Rustc)
            .unwrap();
        let tool_path = rustc.selection().spelling().to_owned();
        let native_bytes = rustc.label_metadata().unwrap().image().total_file_bytes();
        let runtime_bytes: u64 = facts
            .nodes()
            .iter()
            .filter(|node| node.read_only())
            .filter_map(|node| {
                use slug_loading_v2::GuestNamespaceNodeKind;
                match node.kind() {
                    GuestNamespaceNodeKind::RegularFile(digest) => Some(digest.size_bytes()),
                    _ => None,
                }
            })
            .sum();
        let scratch_bytes: u64 = tools
            .prefix()
            .prefix()
            .seed_files()
            .map(|(_, body, _)| body.bytes().len() as u64)
            .sum();
        let expected = runtime_bytes.checked_sub(native_bytes).unwrap() + scratch_bytes;
        assert!(native_bytes > expected);
        // A second assembly has to obtain the renewed view from the same
        // original command. Only runtime leaves outside the tool tree may
        // debit WrittenBytes during either launch.
        for iteration in 1..=2 {
            let before = scope.snapshot().written_bytes;
            let attached = active
                .attach_native_tool_trees()
                .unwrap()
                .expect("frozen native tool view");
            let written = scope.snapshot().written_bytes - before;
            assert_eq!(written, expected);
            if iteration == 1 {
                assert_native_tool_broker(&attached, &tool_path);
            }
            println!("PINNED_NATIVE_TOOL_VIEW assembly={iteration} written_bytes={written}");
            drop(attached);
        }
        let before = scope.snapshot().written_bytes;
        let observation = active
            .execute_native_selected_view(None, true)
            .expect("execute the pinned Query with the retained tool view");
        assert_eq!(observation.result().return_code(), 0);
        assert!(
            observation.result().stdout().is_empty() && observation.result().stderr().is_empty()
        );
        let written = scope.snapshot().written_bytes - before;
        assert_eq!(written, expected);
        println!("PINNED_NATIVE_TOOL_VIEW query_written_bytes={written}");
        drop(observation);
        active.discard().unwrap();
        return;
    }
    let view = active.view().dupe();
    let facts = view.facts();
    let observed = facts.profile().tool_sources().prefix();
    let prefix = observed.prefix();
    let arguments = prefix.process().arguments();
    assert_eq!(prefix.process_index(), 0);
    assert!(genuine_root::query_shape(arguments.len(), |index| {
        let operand = &arguments[index];
        (genuine_root::operand_kind(operand), operand.spelling())
    }));
    let marker = observed
        .label_sources()
        .iter()
        .find(|witness| {
            witness
                .selection()
                .selected_file()
                .as_path()
                .file_name()
                .is_some_and(|name| name == "slug_rust_host_tools")
        })
        .expect("host-tools derivation retains its original Label");
    assert!(!marker.is_process_input());
    let data = facts.data_sources().expect("used Label data");
    assert!(
        data.requests()
            .requests()
            .all(|r| r.event_index() != marker.event_index())
    );
    for file in ["Cargo.Bazel.lock", "Cargo.toml", ".cargo/config.toml"] {
        assert!(
            data.requests()
                .requests()
                .any(|r| r.selection().selected_file().as_path() == workspace.join(file)),
            "missing issued input {file}",
        );
    }
    println!(
        "PINNED_QUERY checkpoint=locked-query argc={}",
        arguments.len()
    );
    scope.check().unwrap();
    assert!(matches!(
        runtime.begin_native_demand_command(),
        Err(NativeDemandSessionError::Busy)
    ));
    println!("PINNED_QUERY preparation=label-data-ready");
    println!(
        "PINNED_QUERY descriptor_peak={}",
        runtime
            .image_resources
            .descriptor_budget()
            .peak_reserved_bytes()
    );
    let command = RepositoryWorkspaceCommand::new(
        scope.workspace().dupe(),
        1,
        RepositoryWorkspaceRetentionLimits::new(1, 1 << 20, 1 << 20).unwrap(),
        scope.command_resources().unwrap().clone(),
        scope.clone(),
        &|| true,
    )
    .unwrap();
    let prepared_at = started.elapsed();
    let native = matches!(terminal, GenuineTerminal::SelfCquery { general: true });
    let writes_before_query = scope.snapshot().written_bytes;
    let mut observation = if native {
        active
            .execute_native_selected_view(None, true)
            .map_err(|error| format!("{error:?}"))
    } else {
        runtime
            .runtime
            .block_on(command.execute_selected_view(view, None, true))
            .map_err(|error| format!("{error:?}"))
    }
    .expect("execute the prepared pinned extension's first process");
    println!(
        "PINNED_QUERY writes={}",
        scope.snapshot().written_bytes - writes_before_query
    );
    let result = observation.result();
    assert_eq!(
        result.return_code(),
        0,
        "{}",
        String::from_utf8_lossy(result.stderr())
    );
    assert!(result.stdout().is_empty());
    assert!(result.stderr().is_empty());
    let mut replay = command
        .authorize_selected_process_replay(
            &mut observation,
            None,
            &runtime.scratch_resources,
            &|| true,
        )
        .unwrap();
    assert_eq!(replay.records().unwrap().completed(), 1);
    println!("PINNED_QUERY execute=locked-query-ok");
    println!(
        "PINNED_QUERY original_clock_ms={} prepared_at_ms={}",
        started.elapsed().as_millis(),
        prepared_at.as_millis(),
    );
    let tools = SelectedToolSourcesPolicy::new(
        &[
            SelectedToolOperand {
                role: SelectedToolRole::Generator,
                argument_index: 0,
            },
            SelectedToolOperand {
                role: SelectedToolRole::Cargo,
                argument_index: 21,
            },
            SelectedToolOperand {
                role: SelectedToolRole::Rustc,
                argument_index: 23,
            },
        ],
        ElfMetadataPolicy::default(),
    )
    .unwrap();
    let next = SelectedGuestNamespaceFactsKey::new(RuntimeSourceProfileKey::new(
        SelectedExtensionToolSourceRequestsKey::new(next_checkpoint, tools),
    ));
    let first_body = active
        .view()
        .sources()
        .tools()
        .captured_images()
        .into_iter()
        .flatten()
        .next()
        .expect("first certified tool image")
        .test_path()
        .to_owned();
    let mut active = active
        .prepare_next(next, &replay)
        .expect("prepare genuine Generate");
    let second_body = active
        .view()
        .sources()
        .tools()
        .captured_images()
        .into_iter()
        .flatten()
        .next()
        .expect("Generate certified tool image");
    assert_eq!(second_body.test_path(), first_body);
    drop(second_body);
    let generate_view = active.view().dupe();
    let prefix = generate_view
        .facts()
        .profile()
        .tool_sources()
        .prefix()
        .prefix();
    assert_eq!(prefix.process_index(), 1);
    assert_eq!(prefix.predecessor(), Some(observation.result()));
    let argv = prefix.process().arguments();
    assert_eq!(argv.len(), 24);
    assert_eq!(argv[1].spelling(), "generate");
    assert_eq!(argv[8].spelling(), "--repository-dir");
    assert_eq!(argv[20].spelling(), "--cargo");
    assert_eq!(argv[22].spelling(), "--rustc");
    let output_dir = argv[9].scratch_path().unwrap().relative().to_owned();
    println!("PINNED_GENERATE ready_ms={}", started.elapsed().as_millis());

    let writes_before_generate = scope.snapshot().written_bytes;
    let mut generated = if native {
        active
            .execute_native_selected_view(Some(&mut replay), false)
            .map_err(|error| format!("{error:?}"))
    } else {
        runtime
            .runtime
            .block_on(command.execute_selected_view(generate_view.dupe(), Some(&mut replay), false))
            .map_err(|error| format!("{error:?}"))
    }
    .expect("execute genuine Generate");
    let generate_writes = scope.snapshot().written_bytes - writes_before_generate;
    println!("PINNED_GENERATE writes={generate_writes}");
    let output = generated.result().dupe();
    assert_eq!(
        output.return_code(),
        0,
        "{}",
        String::from_utf8_lossy(output.stderr())
    );
    assert!(output.stdout().is_empty());
    assert!(output.stderr().is_empty());
    let body = |relative: &str| {
        output
            .entry(relative)
            .and_then(|entry| entry.blob())
            .unwrap_or_else(|| panic!("missing generated file {relative}"))
            .bytes()
    };
    let mut hub_files = ["BUILD.bazel", "alias_rules.bzl", "crates.bzl", "defs.bzl"]
        .map(String::from)
        .to_vec();
    for (flag, pos) in [
        ("--paths-to-track", 12),
        ("--warnings-output-path", 14),
        ("--hub-packages-output-path", 16),
    ] {
        assert_eq!(argv[pos].spelling(), flag);
        let relative = argv[pos + 1].scratch_path().unwrap().relative();
        let values: Vec<String> =
            serde_json::from_slice(body(relative)).expect("generated metadata");
        if flag == "--hub-packages-output-path" {
            assert!(!values.is_empty());
            hub_files.extend(
                values
                    .into_iter()
                    .map(|package| format!("{package}/BUILD.bazel")),
            );
        }
    }
    let captured_hub_file = |file: &str| body(&format!("{output_dir}/slug_crates/{file}"));
    for file in &hub_files {
        assert!(!captured_hub_file(file).is_empty());
    }
    let entries = output.entries().len();
    let completed = command
        .authorize_selected_process_replay(
            &mut generated,
            Some(&replay),
            &runtime.scratch_resources,
            &|| true,
        )
        .expect("authorize the captured Generate result");
    assert_eq!(completed.records().unwrap().completed(), 2);
    assert!(started.elapsed() < Duration::from_secs(27));
    println!(
        "PINNED_GENERATE exit=0 entries={} elapsed_ms={}",
        entries,
        started.elapsed().as_millis()
    );
    if matches!(terminal, GenuineTerminal::SelfCquery { .. }) {
        const LABEL: &str = "//app/slug_cli_v2:slug";
        let host = runtime.process_host.default_configuration_inputs().unwrap();
        let root = CqueryCommandRoot {
            expression: QueryExpression::parse(LABEL).unwrap(),
            workspace: scope.workspace().dupe(),
            base_configuration: ConfigurationKey::from_slug(
                SlugConfiguration::default_target(&host).unwrap(),
            ),
            configuration_overlay: CommandConfigurationOverlay::from(vec![
                slug_configuration_v2::CommandConfigurationOccurrence::starlark(
                    "@rules_rust//rust/toolchain/channel",
                    Some("nightly"),
                    false,
                ),
            ]),
            roots: Arc::from([CqueryRootTarget {
                requested: Arc::from(LABEL),
                canonical: CanonicalLabel::parse(&format!("@@{LABEL}")).unwrap(),
            }]),
            literal_roots: Arc::from([(Arc::from(LABEL), 0)]),
            include_implicit: true,
            include_tool: true,
        };
        let accepted = active
            .finish(root, &completed)
            .expect("accept configured self-query through the original command");
        let output = accepted
            .accepted
            .terminal_for_test()
            .as_ref()
            .as_ref()
            .expect("analyze Slug using the published crate-universe repositories");
        assert_eq!(output.starlark_label_stdout(), format!("@@{LABEL}\n"));
        assert!(started.elapsed() < Duration::from_secs(27));
        println!(
            "PINNED_SELF_CQUERY elapsed_ms={}",
            started.elapsed().as_millis()
        );
        return;
    }
    if matches!(terminal, GenuineTerminal::HubQuery) {
        let published = active
            .finish(query, &completed)
            .expect("accept terminal replay through the original command");
        let query_result = published
            .accepted
            .terminal_for_test()
            .result()
            .as_ref()
            .as_ref()
            .expect("load the published aliases through the normal query");
        assert!(!query_result.labels.is_empty());
        assert!(
            query_result
                .labels
                .iter()
                .all(|label| label.starts_with("@slug_crates//:"))
        );
        let hub = runtime
            .native_demand_sessions
            .state
            .lock()
            .unwrap()
            .accepted
            .repository_results
            .borrowed_entries(scope.workspace(), 128)
            .unwrap()
            .find_map(|entry| {
                if &entry.request.id.canonical_repo != owner.requested() {
                    return None;
                }
                match (&entry.request.kind, &entry.result) {
                    (
                        slug_bzlmod_v2::RepositoryMaterializationKind::GeneratedFileEffects(_),
                        slug_bzlmod_v2::RepositoryMaterializationResult::Success(
                            slug_bzlmod_v2::RepositoryMaterializationSuccess::Immutable {
                                generation_root,
                                ..
                            },
                        ),
                    ) => Some(generation_root.clone()),
                    _ => None,
                }
            })
            .expect("the accepted snapshot owns the immutable generated hub");
        for file in &hub_files {
            assert_eq!(
                std::fs::read(hub.join(file)).unwrap(),
                captured_hub_file(file)
            );
        }
        println!(
            "PINNED_PUBLICATION hub_files={} query_labels={} elapsed_ms={}",
            hub_files.len(),
            query_result.labels.len(),
            started.elapsed().as_millis()
        );
        assert!(started.elapsed() < Duration::from_secs(27));
        return;
    }
    active.discard().unwrap();
    let preflight = runtime.begin_native_demand_command().unwrap();
    assert!(preflight.path_observations().observations().is_empty());
    NativeDemandAbortGuard::new(preflight.into_command())
        .discard()
        .unwrap();
}

fn assert_native_tool_broker(
    attached: &crate::runtime::repository_physical_root::SelectedWorkspace,
    tool: &str,
) {
    use std::ffi::CString;
    use std::io::Read as _;
    use std::os::fd::AsFd as _;

    use crate::runtime::repository_physical_root::OpenError;
    use crate::runtime::repository_physical_root::OpenResult;
    let (parent, name) = tool.rsplit_once('/').unwrap();
    let query = |path: &str| attached.open_runtime_read(&CString::new(path).unwrap(), &|| true);
    let read = |path: &str| {
        let OpenResult::File(file) = query(path).unwrap() else {
            panic!("expected native executable");
        };
        let mut elf = [0; 4];
        std::fs::File::from(file.as_fd().try_clone_to_owned().unwrap())
            .read_exact(&mut elf)
            .unwrap();
        assert_eq!(elf, *b"\x7fELF");
    };
    read(tool);
    read(&format!("{parent}/./{name}"));
    assert!(matches!(
        query(&format!("{parent}/.slug-proof-absent/child")).unwrap(),
        OpenResult::Error(OpenError::NoEntry)
    ));
    assert!(matches!(
        query(&format!("{tool}/child")).unwrap(),
        OpenResult::Error(OpenError::NotDirectory)
    ));
    assert!(
        query(&format!(
            "{}/..{tool}",
            crate::runtime::repository_process_wire::SELECTED_SCRATCH_ROOT
        ))
        .is_err()
    );
}
