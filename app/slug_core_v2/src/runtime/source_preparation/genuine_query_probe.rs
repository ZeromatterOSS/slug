//! Supervised locked Query and Generate on the unchanged Slug crate-universe source.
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
    let mut runtime = WorkspaceRuntime::new(&workspace, ProcessHostOwner::native()).unwrap();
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
    let cache = std::env::var("SLUG_GENUINE_QUERY_CACHE").unwrap();
    request.archive_distdirs = crate::runtime::ArchiveDistdirPolicy::from_request_with_cache(
        &workspace, &distdirs, Some(&cache),
    ).unwrap();
    request.lockfile_mode = LockfileMode::Off;
    request.repository_environment = RepositoryEnvironmentSnapshot::from_canonical(Arc::from([
        RepositoryEnvironmentEntry::new("CC", "/usr/bin/gcc"),
        RepositoryEnvironmentEntry::new("GIT_CONFIG_GLOBAL", "/var/tmp/slug-pinned-git-source.pAdzv0/mirror.gitconfig"),
        RepositoryEnvironmentEntry::new("GIT_CONFIG_NOSYSTEM", "1"),
        RepositoryEnvironmentEntry::new(
            "HOME",
            crate::runtime::repository_process_wire::SELECTED_SCRATCH_ROOT,
        ),
        RepositoryEnvironmentEntry::new("PATH", "/usr/bin:/bin"),
    ]))
    .unwrap();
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
    if matches!(
        terminal,
        GenuineTerminal::SelfCquery { general: true } | GenuineTerminal::NativeToolViews
    ) {
        runtime
            .enable_general_repository_workspaces_for_test(
                resources.clone(),
                RepositoryWorkspaceRetentionLimits::new(128, 16 << 20, 1 << 30).unwrap(),
            )
            .unwrap();
    }
    use std::num::{NonZeroU64, NonZeroUsize};
    use source_service::SourceCounter::{DecodedBytes, SourceAttempts, WrittenBytes};
    let work = source_service::SourceWorkBudget::from(source_service::SourceServiceLimits::default())
        .with_limit(SourceAttempts, NonZeroU64::new(512).unwrap())
        .with_limit(DecodedBytes, NonZeroU64::new(6 << 30).unwrap())
        .with_limit(WrittenBytes, NonZeroU64::new(6 << 30).unwrap());
    runtime.enable_repository_writer_stages_for_test(
        NonZeroUsize::new(std::env::var("SLUG_COLD_STAGE_TARGET").unwrap().parse().unwrap()).unwrap(),
        NonZeroUsize::new(512).unwrap(),
        work,
    );
    let started = Instant::now();
    let phase_stamp = |name: &str| {
        let used = |who| {
            let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
            assert_eq!(unsafe { libc::getrusage(who, usage.as_mut_ptr()) }, 0);
            let usage = unsafe { usage.assume_init() };
            let to_us = |tv: libc::timeval| tv.tv_sec * 1_000_000 + tv.tv_usec;
            [to_us(usage.ru_utime), to_us(usage.ru_stime)]
        };
        eprintln!("PINNED_CLOCK {name} wall_us={} self_us={:?} reaped_children_us={:?}",
            started.elapsed().as_micros(), used(libc::RUSAGE_SELF), used(libc::RUSAGE_CHILDREN));
    };
    phase_stamp("begin");
    let mut guard = NativeDemandAbortGuard::new(
        runtime.begin_native_demand_command_with_inputs(request).unwrap().into_command(),
    );
    let scope = guard.command().command_scope.clone().unwrap();
    assert!(guard.command().owns_command_scope);
    phase_stamp("begin_command");
    if std::env::var_os("SLUG_PINNED_KOTLIN_FRONTIER").is_some() {
        #[derive(Clone)]
        struct Registration(slug_loading_v2::ModuleRegistrationExpansionObservationKey);
        #[async_trait]
        impl NativeCommandRoot for Registration {
            type Terminal = slug_loading_v2::ObservedModuleRegistrationExpansion;
            fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
                Some(terminal.observations())
            }
            fn allows_unavailable_terminal_roots(&self, terminal: &Self::Terminal) -> bool {
                terminal.result().labels_with_shared_error().is_err()
            }
            fn observed_selection_association(&self) -> ObservedSelectionAssociation {
                ObservedSelectionAssociation::SelectedDependencySuperset
            }
            fn allows_empty_terminal(&self) -> bool {
                true
            }
            async fn compute(
                &self,
                transaction: &mut dice::DiceTransaction,
            ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError> {
                use slug_bzlmod_v2::SourcePreparationOutcome;
                match transaction.compute(&self.0).await.expect("compute observed toolchains") {
                    SourcePreparationOutcome::Need(need) => Ok(SourcePreparationOutcome::Need(need)),
                    SourcePreparationOutcome::Complete(Ok(terminal)) => {
                        match terminal.result().labels_with_shared_error() {
                            Ok(labels) => eprintln!("PINNED_REGISTRATION_RESOLVED labels={}", labels.len()),
                            Err(error) => eprintln!("PINNED_REGISTRATION_REFUSED {error}"),
                        }
                        Ok(SourcePreparationOutcome::Complete(terminal))
                    }
                    SourcePreparationOutcome::Complete(Err(error)) => panic!("toolchain observed input failed: {error}"),
                }
            }
        }
        let root = Registration(slug_loading_v2::ModuleRegistrationExpansionObservationKey::toolchains(normalized));
        let NativeCommandOutcome::Complete(driven) = runtime
            .drive_guarded_command_attempts(root, guard, None, None, None)
            .expect("drive original toolchain registration expansion")
        else {
            panic!("unexpected selected process preparation");
        };
        let labels = driven.accepted.terminal_for_test().result().labels_with_shared_error()
            .expect("expand original toolchain registrations");
        println!("PINNED_REGISTRATION_FRONTIER labels={} elapsed_ms={}", labels.len(), started.elapsed().as_millis());
        assert!(!labels.is_empty());
        return;
    }
    let deadline = scope.work_deadline();
    let owner_key = SelectedPreparationOwnerKey::new(
        normalized.dupe(),
        &ApparentRepoName::new("slug_crates").unwrap(),
        runtime.image_resources.descriptor_budget(),
    )
    .unwrap();
    let owner = runtime.resolve_preparation_owner(&mut guard, &owner_key, 128, deadline, None)
        .expect("normal root route selects the pinned extension owner");
    assert_eq!(owner.requested().as_str(), "rules_rust++crate+slug_crates");
    phase_stamp("resolve_owner");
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
    let copy_work = crate::runtime::repository_root_io::read_work_for_test::begin();
    let mut active = WorkspaceRuntime::prepare_selected_extension_in_command(
        guard, query.clone(), key,
    ).expect("prepare the unchanged pinned extension's first process");
    phase_stamp("prepare_query");
    eprintln!("PINNED_COPY_SHA prepare_query {}", copy_work.image_copy_sha());
    drop(copy_work);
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
            .block_on(command.execute_selected_view(view.dupe(), None, true))
            .map_err(|error| format!("{error:?}"))
    }
    .expect("execute the prepared pinned extension's first process");
    phase_stamp("execute_query");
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
    let copy_work = crate::runtime::repository_root_io::read_work_for_test::begin();
    let mut active = active
        .prepare_next(next, &replay)
        .expect("prepare genuine Generate");
    phase_stamp("prepare_generate");
    eprintln!("PINNED_COPY_SHA prepare_generate {}", copy_work.image_copy_sha());
    drop(copy_work);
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
    phase_stamp("execute_generate");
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
        const LABEL: &str = "@@rules_rust++crate+slug_crates__sorted_vector_map-0.2.1//:sorted_vector_map";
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
                canonical: CanonicalLabel::parse(LABEL).unwrap(),
            }]),
            literal_roots: Arc::from([(Arc::from(LABEL), 0)]),
            include_implicit: true,
            include_tool: true,
        };
        let before_graph = super::graph_deadline_diagnostic::snapshot();
        let before_detail = super::graph_deadline_diagnostic::detail_snapshot();
        let before_root_checks = crate::runtime::repository_io::physical_observation_root_checks_for_diagnostic();
        let before_files = slug_loading_v2::repository_rule_context::replay_file_bodies_for_diagnostic();
        super::graph_deadline_diagnostic::enable_remaining_census();
        phase_stamp("begin_configured_query");
        #[cfg(feature = "native-probe-observer")]
        let _ = slug_analysis_v2::dice::take_declared_package_probe();
        let result = active.finish(root, &completed);
        phase_stamp("finish_configured_query");
        #[cfg(feature = "native-probe-observer")]
        eprintln!("PINNED_DECLARED_PACKAGE_CENSUS {:?}", slug_analysis_v2::dice::take_declared_package_probe());
        eprintln!("PINNED_SOURCE_PHASES {}", serde_json::json!({
            "labels": ["bootstrap", "population", "state", "finalize"],
            "columns": ["calls", "complete", "wall_ns"],
            "rows": crate::runtime::repository_physical_root::RepositoryWorkspaceCommand::source_phase_report(),
        }));
        eprintln!("PINNED_GRAPH_PATH_LEDGER {}", super::graph_path_diagnostic::report());
        eprintln!("PINNED_REMAINING_CENSUS {}", super::graph_deadline_diagnostic::remaining_census());
        let after_files = slug_loading_v2::repository_rule_context::replay_file_bodies_for_diagnostic();
        eprintln!("PINNED_FILE_BODY_REPLAY {}", serde_json::json!({
            "count": after_files[0] - before_files[0], "bytes": after_files[1] - before_files[1],
            "command_total_count": after_files[0], "command_total_bytes": after_files[1],
        }));
        let after_root_checks = crate::runtime::repository_io::physical_observation_root_checks_for_diagnostic();
        eprintln!("PINNED_OBSERVATION_ROOT_CHECKS [{},{}]", after_root_checks[0]-before_root_checks[0],
            after_root_checks[1]-before_root_checks[1]);
        eprintln!("PINNED_DEMAND_DETAIL {}", super::graph_deadline_diagnostic::detail_report(before_detail));
        let graph_rows = super::graph_deadline_diagnostic::snapshot();
        let graph_delta: [[u64; 2]; { super::graph_deadline_diagnostic::LABELS.len() + 1 }] = std::array::from_fn(|index| {
            std::array::from_fn(|column| graph_rows[index][column] - before_graph[index][column])
        });
        eprintln!("PINNED_GRAPH_CENSUS {}", serde_json::json!({
            "labels": super::graph_deadline_diagnostic::LABELS,
            "columns": ["count", "wall_ns"],
            "rows": graph_delta,
            "last_row": "aborted_or_internal_error",
        }));
        eprintln!("PINNED_TERMINAL_ONLY stage={} observer=off", runtime.native_demand_sessions.workspace_stage());
        eprintln!("PINNED_MIRROR_BANK {:?}", resources.snapshot());

        let accepted = result.expect("accept pinned Git crate through the original command");
        let output = accepted
            .accepted
            .terminal_for_test()
            .as_ref()
            .as_ref()
            .expect("analyze Slug using the published crate-universe repositories");
        assert_eq!(output.starlark_label_stdout(), format!("{LABEL}\n"));
        use slug_build_api_v2::{AnalysisValueKind, ProviderId, ProviderOccurrence};
        fn field<'a>(provider: &'a ProviderOccurrence, name: &str) -> AnalysisValueKind<'a> {
            provider.field(name).expect("pinned CrateInfo field").kind()
        }
        let mut configured = output.analyses();
        let node = configured.next().expect("the configured Git target");
        assert!(configured.next().is_none());
        let provider = ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "CrateInfo").unwrap();
        let info = node.providers().user(&provider).expect("Bazel reference CrateInfo");
        assert!(matches!(field(info, "owner"), AnalysisValueKind::Label(label) if label.to_string() == LABEL));
        for (name, expected) in [("name", "sorted_vector_map"), ("type", "rlib"), ("edition", "2024")] {
            assert!(matches!(field(info, name), AnalysisValueKind::String(value) if value == expected), "{name}");
        }
        let AnalysisValueKind::Artifact(root) = field(info, "root") else {
            panic!("pinned CrateInfo root artifact");
        };
        let AnalysisValueKind::Artifact(output_artifact) = field(info, "output") else {
            panic!("pinned CrateInfo output artifact");
        };
        assert!(root.short_path().ends_with("/src/lib.rs"));
        let AnalysisValueKind::Depset(deps) = field(info, "deps") else {
            panic!("pinned CrateInfo dependencies");
        };
        let mut owners = Vec::new();
        for item in deps.to_list() {
            let AnalysisValueKind::Provider(dep) = item.kind() else {
                panic!("pinned DepVariantInfo");
            };
            let AnalysisValueKind::Provider(dep_crate) = field(dep, "crate_info") else {
                assert!(matches!(field(dep, "crate_info"), AnalysisValueKind::None));
                continue;
            };
            let AnalysisValueKind::Label(owner) = field(dep_crate, "owner") else {
                panic!("pinned dependency CrateInfo owner");
            };
            owners.push(owner.to_string());
        }
        owners.sort_unstable();
        assert_eq!(owners, [
            "@@rules_rust++crate+slug_crates__itertools-0.15.0//:itertools",
            "@@rules_rust++crate+slug_crates__quickcheck-1.1.0//:quickcheck",
        ]);
        let AnalysisValueKind::Depset(data) = field(info, "data") else {
            panic!("pinned CrateInfo data");
        };
        assert!(data.to_list().is_empty());
        eprintln!("PINNED_CRATE_INFO {}", serde_json::json!({
            "name": "sorted_vector_map", "type": "rlib", "edition": "2024",
            "root": root.short_path(), "output": output_artifact.short_path(), "deps": owners,
        }));

        assert!(started.elapsed() < Duration::from_secs(27));
        println!(
            "PINNED_GIT_CQUERY elapsed_ms={}",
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
