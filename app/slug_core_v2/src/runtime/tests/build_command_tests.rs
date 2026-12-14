use super::*;

#[path = "../source_staging/test_workspace.rs"]
mod external_source_fixture;

#[cfg(target_os = "linux")]
#[test]
fn aquery_verified_archive_resource_witness_changes_only_action_fields() {
    use base64::Engine;
    use sha2::Digest;
    use slug_analysis_v2::ConfiguredAttributeDependency;
    use slug_analysis_v2::ConfiguredEdgeKind;
    use slug_analysis_v2::ConfiguredNodeKind;
    use slug_build_api_v2::AnalysisValueKind;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::RetainedArgCall;
    use slug_build_api_v2::RetainedArgsInputs;
    use slug_build_api_v2::RetainedCommandLineSegment;
    use slug_build_api_v2::RetainedVectorSource;
    use slug_build_api_v2::published_value::FunctionOwnerDomain;
    use slug_build_api_v2::published_value::FunctionSymbolName;
    use slug_build_api_v2::published_value::PublishedNode;
    use slug_bzlmod_v2::RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive;
    use slug_bzlmod_v2::RepositoryMaterializationResult;
    use slug_bzlmod_v2::RepositoryMaterializationSuccess;
    use slug_configuration_v2::CommandConfigurationOccurrence;
    use slug_configuration_v2::NativeCommandOption;
    use slug_query_v2::AqueryScope;

    use crate::runtime::aquery_receipt::declarations;
    use crate::runtime::aquery_text::render_aquery_text_with_fields;

    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    external_source_fixture::write(root);
    let module = root.join("MODULE.bazel");
    fs::write(
        &module,
        fs::read_to_string(&module).unwrap()
            + "bazel_dep(name='resource_probe', version='1.0.0')\n",
    )
    .unwrap();
    let registry = root.join("registry");
    let selected = registry.join("modules/resource_probe/1.0.0");
    fs::create_dir_all(&selected).unwrap();
    fs::write(registry.join("bazel_registry.json"), "{}").unwrap();
    fs::write(
        selected.join("MODULE.bazel"),
        "module(name='resource_probe', version='1.0.0')",
    )
    .unwrap();
    let registry_urls = [url::Url::from_file_path(&registry).unwrap().to_string()];
    let archive = root.join("resource.tar.gz");
    let archive_url = url::Url::from_file_path(&archive).unwrap();
    // The observed multi-root command authenticates repository observations
    // alongside root sources. The singleton package wildcard is path-only.
    let targets = ["//:one", "//:input"].map(|label| TargetPattern::parse(label).unwrap());
    let repository = slug_identity_v2::CanonicalRepoName::new("resource_probe+").unwrap();

    let stage = external_source_fixture::DEFS
        .replace(
            "    args.add('parameter')",
            concat!(
                "    def mapper(value):\n",
                "        return value\n",
                "    args.add_all(['archive_mapper_literal'], map_each=mapper, allow_closure=True)"
            ),
        )
        .replace(
            "'input': attr.label",
            concat!(
                "'unused': attr.string(), ",
                "'source_model': attr.label(mandatory = True, providers = [OriginInfo]), ",
                "'input': attr.label",
            ),
        )
        .replace(
            "arguments = [args]",
            "arguments = [args], resource_set = resources",
        );
    // Both declarations share the same implementation and callable source.
    // The late-bound label delivers an ordinary configured Rule Target.
    let (_, stage_declaration) = stage.split_once("\nstage = rule").unwrap();
    let late_stage = stage_declaration.replacen(
        "attrs = {",
        "attrs = {'_libc_top': attr.label(default = configuration_field(fragment = 'cpp', name = 'libc_top')), ",
        1,
    );
    let write_archive = |cpu: u8| {
        let callback = format!(
            "def resources(os, count):\n    return {{'cpu': {cpu}, 'memory': 8}}\n\n",
        ) + concat!(
            "OriginInfo = provider(fields = ['items'])\n",
            "def _origin(ctx):\n    return [OriginInfo(items = [ctx.attr.value, True])]\n",
            "origin = rule(implementation = _origin, attrs = {'value': attr.string()}, provides = [OriginInfo])\n\n",
        ) + &stage
            + "\nlate_stage = rule"
            + &late_stage;
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(encoder);
        for (path, bytes) in [
            ("pkg/BUILD.bazel", b"".as_slice()),
            ("pkg/callback.bzl", callback.as_bytes()),
        ] {
            let mut header = tar::Header::new_ustar();
            header.set_mode(0o644);
            header.set_size(bytes.len() as u64);
            tar.append_data(&mut header, path, bytes).unwrap();
        }
        let bytes = tar.into_inner().unwrap().finish().unwrap();
        let integrity = format!(
            "sha256-{}",
            base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(&bytes))
        );
        fs::write(&archive, bytes).unwrap();
        fs::write(
            selected.join("source.json"),
            serde_json::json!({
                "url": archive_url.as_str(),
                "strip_prefix": "pkg",
                "integrity": integrity,
            })
            .to_string(),
        )
        .unwrap();
    };

    #[derive(Debug, PartialEq, Eq)]
    struct Evidence {
        stdout: String,
        configurations: String,
        declarations: String,
        action_fields: String,
        authored_args: String,
    }
    // None selects the original declaration. Some selects the sibling with
    // a late-bound row and indicates whether the configuration supplies its Target.
    let capture = |unused: &str, payload: &str, late: Option<bool>| {
        fs::write(
            root.join("BUILD.bazel"),
            format!(
                concat!(
                    "load('@resource_probe//:callback.bzl', 'origin', 'stage', 'late_stage')\n",
                    "platform(name='platform')\n",
                    "exports_files(['tool','input'])\n",
                    "filegroup(name='everything', srcs=[':input'])\n",
                    "origin(name='model', value='{}')\n",
                    "{}(name='one', input='input', tool='tool', source_model=':model', unused='{}')\n"
                ),
                payload,
                if late.is_some() { "late_stage" } else { "stage" },
                unused
            ),
        )
        .unwrap();

        // A fresh ordinary driver realizes the authenticated archive. No
        // materialization row, source observation, or callable is injected.
        let runtime = test_runtime(root).unwrap();
        let configuration = if late == Some(true) {
            vec![CommandConfigurationOccurrence::native(
                NativeCommandOption::GrteTop,
                Some("//:everything"),
                false,
            )]
            .into()
        } else {
            Default::default()
        };
        let accepted = runtime
            .build_command_with_bzlmod_inputs(
                &targets,
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Off,
                &registry_urls,
                configuration,
            )
            .unwrap();
        let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
        let subject = evaluation
            .analyses()
            .find(|node| node.key().label().target().as_str() == "one")
            .expect("selected rule");
        let mut late_edges = subject.edges().iter().filter(|edge| {
            matches!(edge.kind(), ConfiguredEdgeKind::Attribute { attribute, .. }
                if attribute.as_str() == "_libc_top")
        });
        if late == Some(true) {
            let edge = late_edges.next().expect("selected late-bound edge");
            assert!(matches!(
                edge.kind(),
                ConfiguredEdgeKind::Attribute {
                    index: 0,
                    hidden: false,
                    dependency: ConfiguredAttributeDependency::Target,
                    ..
                }
            ));
            assert_eq!(edge.target().label().to_string(), "@@//:everything");
            let libc = evaluation
                .analyses()
                .find(|node| node.key() == edge.target())
                .expect("selected configured libc target");
            assert_eq!(libc.kind(), &ConfiguredNodeKind::Rule);
            assert!(libc.configured_target_key().is_some());
            assert_eq!(libc.providers().len(), 3);
            assert!(
                libc.providers()
                    .contains(&slug_build_api_v2::ProviderIdentity::builtin(
                        "InstrumentedFilesInfo"
                    ),)
            );
            let default = libc.providers().default_info().unwrap();
            assert_eq!(
                default.file_artifacts(),
                [slug_build_api_v2::AnalysisArtifact::Source(
                    CanonicalLabel::parse("@@//:input").unwrap()
                )],
            );
            assert!(libc.providers().output_group_info().is_some());
        }
        assert!(late_edges.next().is_none());
        let snapshot = accepted_native_snapshot(&runtime);
        let selected = snapshot
            .repository_results
            .entry_for_repository(&repository)
            .unwrap();
        assert!(matches!(
            selected.result,
            RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
                path_policy: VerifiedSelectedRegistryArchive,
                ..
            })
        ));
        let origin_id = ProviderId::new("@@resource_probe+//:callback.bzl", "OriginInfo").unwrap();
        let mut models = evaluation.analyses().filter_map(|node| {
            let providers = node.providers();
            providers.user(&origin_id).map(|model| (providers, model))
        });
        let (providers, model) = models.next().expect("ordinary configured OriginInfo");
        assert!(models.next().is_none());
        assert!(providers.default_info().unwrap().files().is_empty());
        assert!(
            providers
                .output_group_info()
                .unwrap()
                .groups()
                .get("_hidden_top_level_INTERNAL_")
                .unwrap()
                .is_empty()
        );
        assert!(model.original_origin().unwrap().original_slot().is_some());
        let AnalysisValueKind::List([text, flag]) = model.field("items").unwrap().kind() else {
            panic!("expected sealed source model operands");
        };
        assert!(matches!(text.kind(), AnalysisValueKind::String(value) if value == payload));
        assert!(matches!(flag.kind(), AnalysisValueKind::Boolean(true)));

        let mut actions = evaluation.analyses().flat_map(|node| node.actions());
        let action = actions.next().unwrap();
        assert!(actions.next().is_none());
        let spawn = action.spawn_spec().unwrap();
        let callback = spawn.resource_set().unwrap().published_callable();
        assert!(callback.original_slot().is_some());
        let PublishedNode::Function(function) = callback.node() else {
            panic!("expected the actual frozen resource callback");
        };
        assert_eq!(
            function.code.source.data().root.source.archive_coordinate(),
            Some((&repository, Path::new("callback.bzl"))),
        );

        let mut args = spawn
            .command_line()
            .segments()
            .iter()
            .filter_map(|segment| match segment {
                RetainedCommandLineSegment::ArgsSnapshot(args) => Some(args),
                RetainedCommandLineSegment::LiteralRun(_) => None,
            });
        let [RetainedArgCall::AddAll(vector)] = args.next().unwrap().recipe().calls() else {
            panic!("expected one authored AddAll call");
        };
        assert!(args.next().is_none());
        let RetainedVectorSource::Mapped {
            inputs: RetainedArgsInputs::Sequence(inputs),
            mapper,
            ..
        } = vector.source()
        else {
            panic!("expected a retained mapped sequence");
        };
        let [input] = inputs.as_ref() else {
            panic!("expected one authored mapper operand");
        };
        assert!(matches!(
            input.kind(),
            AnalysisValueKind::String("archive_mapper_literal")
        ));
        let callback = mapper.published_callable();
        assert!(callback.original_slot().is_some());
        let PublishedNode::Function(function) = callback.node() else {
            panic!("expected the actual frozen Args callback");
        };
        assert_eq!(
            function.code.source.data().root.source.archive_coordinate(),
            Some((&repository, Path::new("callback.bzl"))),
        );
        let symbol = function.symbol.clone();
        assert_eq!(symbol.owner().domain(), FunctionOwnerDomain::ConfiguredRule);
        assert!(matches!(symbol.name(), FunctionSymbolName::Local(_)));

        let receipt = declarations(evaluation).unwrap();
        let mut fields = receipt.action_fields();
        let output = render_aquery_text_with_fields(
            evaluation,
            AqueryScope::Deps,
            Default::default(),
            &slug_build_api_v2::NoopArgsDirectoryContext,
            None,
            Some(&mut fields),
        )
        .unwrap();
        assert!(output.contains("archive_mapper_literal"));
        let terminal = receipt.terminal_json(fields, evaluation).unwrap();
        let rows = terminal
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        let coverage = rows
            .iter()
            .find_map(|row| row.get("slug_graph_coverage"))
            .unwrap();
        assert_eq!(coverage["spawn_resources_unprojected"].as_u64(), Some(0));
        assert_eq!(
            coverage["spawn_recipe_details_unprojected"].as_u64(),
            Some(0),
            "{terminal}"
        );
        let section = |name| {
            rows.iter()
                .filter_map(|row| row.get("slug_graph_receipt"))
                .find(|row| row["section"].as_str() == Some(name))
                .and_then(|row| row["sha256"].as_str())
                .unwrap_or_else(|| panic!("missing {name}"))
                .to_owned()
        };
        (
            Evidence {
                stdout: output,
                configurations: section("configurations"),
                declarations: section("aquery_declarations"),
                action_fields: section("aquery_action_fields"),
                authored_args: section("aquery_authored_args"),
            },
            symbol,
            (function.code.source.clone(), function.code.definition),
        )
    };

    write_archive(2);
    let (resource, _, _) = capture("first", "source A", None);
    write_archive(1);
    let (a, first, _) = capture("first", "source A", None);
    let attribute = capture("other", "source A", None);
    let provider = capture("first", "source B", None);
    let (restored, repeated, _) = capture("first", "source A", None);
    for (changed_action, changed, _) in [attribute, provider] {
        assert_eq!(a.stdout, changed_action.stdout);
        assert_eq!(a.configurations, changed_action.configurations);
        assert_eq!(a.declarations, changed_action.declarations);
        assert_eq!(a.action_fields, changed_action.action_fields);
        assert_ne!(a.authored_args, changed_action.authored_args);
        assert_eq!(first.name(), changed.name());
        assert!(
            first
                .owner()
                .stable_key()
                .eq_part(changed.owner().stable_key())
        );
        assert!(
            !first
                .owner()
                .input_validity()
                .eq_part(changed.owner().input_validity())
        );
        assert_ne!(first.owner(), changed.owner());
    }
    assert_eq!(a, restored);
    assert_eq!(first, repeated);

    assert_eq!(a.stdout, resource.stdout);
    assert_eq!(a.configurations, resource.configurations);
    assert_eq!(a.declarations, resource.declarations);
    assert_ne!(a.authored_args, resource.authored_args);
    assert_ne!(a.action_fields, resource.action_fields);

    let (absent, first, source) = capture("first", "source A", Some(false));
    let (selected, foreign, foreign_source) = capture("first", "source A", Some(true));
    let (restored, repeated, restored_source) = capture("first", "source A", Some(false));
    assert_eq!(source, foreign_source);
    assert_eq!(source, restored_source);
    assert_eq!(first.name(), foreign.name());
    assert!(
        !first
            .owner()
            .stable_key()
            .eq_part(foreign.owner().stable_key())
    );
    assert!(
        !first
            .owner()
            .input_validity()
            .eq_part(foreign.owner().input_validity())
    );
    assert_ne!(absent.authored_args, selected.authored_args);
    assert_eq!(absent, restored);
    assert_eq!(first, repeated);
}

fn finalize_epoch_for_test(
    runtime: &WorkspaceRuntime,
    token: crate::runtime::repository_io::RepositorySessionToken,
    certificate: &SourceCertificate,
    epoch: &PathObservationEpoch,
) -> NativeFinalization {
    runtime.runtime.block_on(async {
        let terminal = runtime.dice.updater().existing_state().await;
        let mut selected = runtime.dice.updater();
        selected
            .changed_to(vec![(PathObservationEpochKey, epoch.clone())])
            .unwrap();
        runtime
            .request_revision
            .finalize_native(&terminal, certificate, selected, epoch, |certificate| {
                runtime
                    .repository_materializer
                    .observe_native(token, certificate.observations().keys().cloned())
                    .map_err(|error| RequestRevisionError::Observation(format!("{error:?}")))
            })
            .await
            .unwrap()
    })
}

#[test]
fn multi_target_exported_sources_publish_one_shared_revision_certificate() {
    let workspace = tempfile::tempdir().unwrap();
    let registry = external_source_fixture::write_local_module(
        workspace.path(),
        "module(name = 'multi_source_revision')\n",
    );
    fs::write(
        workspace.path().join("BUILD.bazel"),
        "exports_files([\"one.txt\", \"two.txt\"])\n",
    )
    .unwrap();
    fs::write(workspace.path().join("one.txt"), b"one").unwrap();
    fs::write(workspace.path().join("two.txt"), b"two").unwrap();

    let runtime = test_runtime(workspace.path()).unwrap();
    let workspace_path = NormalizedAbsolutePath::new(workspace.path().to_path_buf()).unwrap();
    let host = runtime.process_host.default_configuration_inputs().unwrap();
    let root = BuildCommandRootKey::new(
        workspace_path.clone(),
        &[
            TargetPattern::parse("//:one.txt").unwrap(),
            TargetPattern::parse("//:two.txt").unwrap(),
        ],
        ConfigurationKey::from_slug(SlugConfiguration::default_target(&host).unwrap()),
    )
    .unwrap();
    assert!(!root.initializes_request_revision());
    let observed = BuildCommandRootObservationKey::new(root).unwrap();
    assert!(observed.initializes_request_revision());
    let inputs = NativeDemandRequestInputBundle {
        registry_urls: RegistryUrls::from_request(workspace.path(), &[registry]).unwrap(),
        ..NativeDemandRequestInputBundle::normalized_initial()
    };
    let driven = runtime.drive_command(inputs, observed).unwrap();
    let terminal = driven.accepted.terminal_for_test();
    let evaluation = terminal.result().as_ref().as_ref().unwrap();
    let aggregate = terminal.source_certificate().unwrap();
    let accepted = accepted_native_snapshot(&runtime);
    assert_eq!(evaluation.targets.len(), 2);
    for (target, (file, expected)) in evaluation
        .targets
        .iter()
        .zip([("one.txt", b"one"), ("two.txt", b"two")])
    {
        assert_eq!(
            target.completion,
            BuildTargetCompletion::ObservedExportedSource
        );
        let demand = PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(workspace_path.as_path().join(file)).unwrap(),
            PathObservationOperation::FileBytes,
        );
        assert!(target.source_certificate.is_none());
        let observation = aggregate.observations().get(&demand).unwrap();
        assert!(matches!(
            observation.as_ref(),
            PathObservationResult::FileBytes(PathOperationResult::Present(bytes))
                if bytes.as_ref() == expected
        ));
        assert!(Arc::ptr_eq(
            observation,
            terminal.observations().get(&demand).unwrap()
        ));
        assert!(Arc::ptr_eq(
            observation,
            accepted.path_observations.get(&demand).unwrap()
        ));
    }
}

#[test]
fn root_exported_source_revision_bridge_retries_changed_terminal_and_preserves_epoch() {
    let workspace = tempfile::tempdir().unwrap();
    let registry = external_source_fixture::write_local_module(
        workspace.path(),
        "module(name = 'source_revision')\n",
    );
    fs::write(
        workspace.path().join("BUILD.bazel"),
        "print(\"BUILD_EVENT\")\nexports_files([\"source.txt\"])\n",
    )
    .unwrap();
    let source = workspace.path().join("source.txt");
    fs::write(&source, b"V1").unwrap();

    let runtime = Arc::new(test_runtime(workspace.path()).unwrap());
    let workspace_path = NormalizedAbsolutePath::new(workspace.path().to_path_buf()).unwrap();
    let host = runtime.process_host.default_configuration_inputs().unwrap();
    let root = BuildCommandRootKey::new(
        workspace_path,
        &[TargetPattern::parse("//:source.txt").unwrap()],
        ConfigurationKey::from_slug(SlugConfiguration::default_target(&host).unwrap()),
    )
    .unwrap();
    let root = SingletonRootSingleBuildCommandKey::new(root).unwrap();
    assert!(root.initializes_request_revision());
    let inputs = NativeDemandRequestInputBundle {
        registry_urls: RegistryUrls::from_request(workspace.path(), &[registry]).unwrap(),
        ..NativeDemandRequestInputBundle::normalized_initial()
    };

    let drive = || runtime.drive_command(inputs.clone(), root.clone()).unwrap();
    let drive_after_gate = |mutate: &dyn Fn()| {
        runtime.request_revision.arm_native_finalize_gate();
        let thread_runtime = runtime.clone();
        let thread_root = root.clone();
        let thread_inputs = inputs.clone();
        let handle = std::thread::spawn(move || {
            thread_runtime.drive_command(thread_inputs, thread_root).unwrap()
        });
        runtime.request_revision.wait_native_finalize_gate();
        mutate();
        runtime.request_revision.release_native_finalize_gate();
        handle.join().unwrap()
    };
    let accepted_epoch = || {
        runtime
            .native_demand_sessions
            .state
            .lock()
            .unwrap()
            .accepted
            .path_observations
            .clone()
    };
    let source_demand = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(source.clone()).unwrap(),
        PathObservationOperation::FileBytes,
    );
    let assert_source = |epoch: &PathObservationEpoch, expected: Option<&[u8]>| {
        let observation = epoch.get(&source_demand).expect("source stays selected");
        match (observation.as_ref(), expected) {
            (
                PathObservationResult::FileBytes(PathOperationResult::Present(actual)),
                Some(expected),
            ) => assert_eq!(actual.as_ref(), expected),
            (PathObservationResult::FileBytes(PathOperationResult::Missing), None) => {}
            (actual, expected) => {
                panic!("unexpected source observation {actual:?} for {expected:?}")
            }
        }
    };

    let v1 = drive();
    assert!(
        v1.accepted
            .terminal_for_test()
            .result
            .as_ref()
            .as_ref()
            .unwrap()
            .is_observed_exported_source()
    );
    assert_eq!(accepted_output_text(&v1.accepted), ["BUILD_EVENT"]);
    let v1_epoch = accepted_epoch();
    assert_source(&v1_epoch, Some(b"V1"));
    assert!(v1_epoch.observations().len() > 1);

    let v2 = drive_after_gate(&|| fs::write(&source, b"V2").unwrap());
    assert_eq!(v2.attempts, 2);
    assert!(v2.accepted.terminal_for_test().result.is_ok());
    assert!(accepted_output_text(&v2.accepted).is_empty());
    let v2_epoch = accepted_epoch();
    assert_source(&v2_epoch, Some(b"V2"));
    assert_eq!(v2_epoch.observations().len(), v1_epoch.observations().len());

    let warm = drive();
    assert_eq!(warm.attempts, 1);
    assert!(warm.accepted.terminal_for_test().result.is_ok());

    let missing = drive_after_gate(&|| fs::remove_file(&source).unwrap());
    assert_eq!(missing.attempts, 2);
    let missing_error = missing
        .accepted
        .terminal_for_test()
        .result
        .as_ref()
        .as_ref()
        .unwrap_err();
    assert!(missing_error.source_certificate().is_some());
    assert_source(&accepted_epoch(), None);

    let restored = drive_after_gate(&|| fs::write(&source, b"V1").unwrap());
    assert!((2..=3).contains(&restored.attempts));
    assert!(restored.accepted.terminal_for_test().result.is_ok());
    let restored_epoch = accepted_epoch();
    assert_source(&restored_epoch, Some(b"V1"));
    let certificate = restored
        .accepted
        .terminal_for_test()
        .source_certificate()
        .unwrap();
    assert_eq!(certificate.demand(), &source_demand);
    assert!(Arc::ptr_eq(
        certificate.observation(),
        restored_epoch.get(&source_demand).unwrap(),
    ));
    let warm = drive();
    assert_eq!(warm.attempts, 1);
    assert!(warm.accepted.terminal_for_test().result.is_ok());
}

#[cfg(unix)]
#[test]
fn epoch_certificate_reobserves_retained_materialization_and_symlink_lifecycle() {
    use compact_str::CompactString;
    use sha2::Digest;
    use slug_bzlmod_v2::OverrideAttributeValue;
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::RepositoryMaterializationKind;
    use slug_bzlmod_v2::RepositoryMaterializationResult;
    use slug_bzlmod_v2::RepositoryMaterializationSuccess;

    let stable_parent = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/debug/incremental/slug-epoch-source-certificate");
    fs::create_dir_all(&stable_parent).unwrap();
    let workspace = tempfile::tempdir_in(stable_parent).unwrap();
    let archive = workspace.path().join("source.tar");
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_ustar();
    let contents = b"same";
    header.set_mode(0o644);
    header.set_size(contents.len() as u64);
    tar.append_data(&mut header, "a", contents.as_slice())
        .unwrap();
    let bytes = tar.into_inner().unwrap();
    let digest = hex::encode(sha2::Sha256::digest(&bytes));
    fs::write(&archive, bytes).unwrap();
    let attributes = [
        (
            CompactString::new("urls"),
            OverrideAttributeValue::Iterable(Arc::new([OverrideAttributeValue::String(
                url::Url::from_file_path(&archive)
                    .unwrap()
                    .to_string()
                    .into(),
            )])),
        ),
        (
            CompactString::new("sha256"),
            OverrideAttributeValue::String(digest.into()),
        ),
        (
            CompactString::new("type"),
            OverrideAttributeValue::String("tar".into()),
        ),
    ];
    let workspace_path = NormalizedAbsolutePath::new(workspace.path().to_path_buf()).unwrap();
    let request = Arc::new(RepositoryMaterializationRequest {
        id: RepositoryMaterializationRequestId {
            workspace: workspace_path.clone(),
            canonical_repo: slug_identity_v2::CanonicalRepoName::new("cert").unwrap(),
        },
        repo_spec: RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/build_defs/repo:http.bzl")
                    .unwrap(),
                rule_name: "http_archive".into(),
            },
            attributes: Arc::new(SmallMap::from_iter(attributes)),
        },
        kind: RepositoryMaterializationKind::Immutable,
    });
    let runtime = test_runtime(workspace.path()).unwrap();
    let token = runtime.repository_materializer.begin().unwrap();
    runtime
        .repository_materializer
        .preflight_native(token, std::iter::empty())
        .unwrap();
    let repositories = runtime
        .repository_materializer
        .materialize_native(token, request, RepositoryMaterializationGeneration(1))
        .unwrap();
    let repository = repositories
        .borrowed_entries(&workspace_path, 1)
        .unwrap()
        .next()
        .unwrap();
    let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
        generation_root,
        observation_instance,
        ..
    }) = &repository.result
    else {
        panic!(
            "expected the source archive's materialization: {:?}",
            repository.result
        );
    };

    let target_a = generation_root.join("a");
    let target_b = workspace.path().join("b");
    let logical = workspace.path().join("logical");
    let unrelated = workspace.path().join("unrelated");
    fs::write(&target_b, b"same").unwrap();
    fs::write(&unrelated, b"unrelated").unwrap();
    std::os::unix::fs::symlink(&target_a, &logical).unwrap();
    let readlink = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(logical.clone()).unwrap(),
        PathObservationOperation::ReadLink,
    );
    let materialized = PathObservationDemand::new(
        PathObservationNamespace::Materialization(*observation_instance),
        NormalizedAbsolutePath::new(target_a.clone()).unwrap(),
        PathObservationOperation::FileBytes,
    );
    let unrelated = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(unrelated).unwrap(),
        PathObservationOperation::FileBytes,
    );
    let initial = runtime
        .repository_materializer
        .observe_native(
            token,
            [readlink.dupe(), materialized.dupe(), unrelated.dupe()],
        )
        .unwrap();
    let certificate = SourceCertificate::from_epoch(
        PathObservationEpoch::from_shared(
            [readlink.dupe(), materialized.dupe()]
                .into_iter()
                .map(|demand| (demand.dupe(), initial.get(&demand).unwrap().dupe())),
        )
        .unwrap(),
    )
    .unwrap();
    runtime.runtime.block_on(async {
        let mut updater = runtime.dice.updater();
        updater
            .changed_to(vec![(PathObservationEpochKey, initial.clone())])
            .unwrap();
        drop(
            runtime
                .request_revision
                .commit_native_attempt(updater)
                .await
                .unwrap(),
        );
    });
    let accepted_before_failure = accepted_native_snapshot(&runtime);
    runtime.runtime.block_on(async {
        let terminal = runtime.dice.updater().existing_state().await;
        let mut selected = runtime.dice.updater();
        selected
            .changed_to(vec![(PathObservationEpochKey, initial.clone())])
            .unwrap();
        assert!(matches!(
            runtime
                .request_revision
                .finalize_native(&terminal, &certificate, selected, &initial, |_| Err(
                    RequestRevisionError::Observation("forced".to_owned())
                ),)
                .await,
            Err(RequestRevisionError::Observation(_))
        ));
        let mut current = runtime.dice.updater().existing_state().await;
        let retained = current.compute(&PathObservationEpochKey).await.unwrap();
        assert!(
            initial
                .observations()
                .iter()
                .all(|(demand, result)| Arc::ptr_eq(result, retained.get(demand).unwrap()))
        );
    });
    let accepted_after_failure = accepted_native_snapshot(&runtime);
    assert_eq!(
        accepted_after_failure.path_observations,
        accepted_before_failure.path_observations
    );
    assert_eq!(
        accepted_after_failure.repository_results,
        accepted_before_failure.repository_results
    );
    assert_eq!(
        accepted_after_failure.events,
        accepted_before_failure.events
    );

    fs::remove_file(&logical).unwrap();
    std::os::unix::fs::symlink(&target_b, &logical).unwrap();
    let NativeFinalization::RetrySourceChanged {
        merged_epoch: changed,
    } = finalize_epoch_for_test(&runtime, token, &certificate, &initial)
    else {
        panic!("symlink retarget did not advance the certificate epoch");
    };
    assert!(!Arc::ptr_eq(
        initial.get(&readlink).unwrap(),
        changed.get(&readlink).unwrap()
    ));
    assert!(Arc::ptr_eq(
        initial.get(&materialized).unwrap(),
        changed.get(&materialized).unwrap()
    ));
    assert!(Arc::ptr_eq(
        initial.get(&unrelated).unwrap(),
        changed.get(&unrelated).unwrap()
    ));

    let changed_certificate = SourceCertificate::from_epoch(
        PathObservationEpoch::from_shared(
            [readlink.dupe(), materialized.dupe()]
                .into_iter()
                .map(|demand| (demand.dupe(), changed.get(&demand).unwrap().dupe())),
        )
        .unwrap(),
    )
    .unwrap();
    fs::write(&target_a, b"changed").unwrap();
    fs::remove_file(&logical).unwrap();
    let NativeFinalization::RetrySourceChanged {
        merged_epoch: missing,
    } = finalize_epoch_for_test(&runtime, token, &changed_certificate, &changed)
    else {
        panic!("missing symlink did not advance the certificate epoch");
    };
    assert!(matches!(
        missing.get(&readlink).unwrap().as_ref(),
        PathObservationResult::ReadLink(PathOperationResult::Missing)
    ));
    assert!(!Arc::ptr_eq(
        changed.get(&materialized).unwrap(),
        missing.get(&materialized).unwrap()
    ));

    fs::create_dir(&logical).unwrap();
    let missing_certificate = SourceCertificate::from_epoch(
        PathObservationEpoch::from_shared(
            [readlink.dupe(), materialized.dupe()]
                .into_iter()
                .map(|demand| (demand.dupe(), missing.get(&demand).unwrap().dupe())),
        )
        .unwrap(),
    )
    .unwrap();
    let NativeFinalization::RetrySourceChanged {
        merged_epoch: directory,
    } = finalize_epoch_for_test(&runtime, token, &missing_certificate, &missing)
    else {
        panic!("directory replacement did not advance the certificate epoch");
    };
    assert!(matches!(
        directory.get(&readlink).unwrap().as_ref(),
        PathObservationResult::ReadLink(PathOperationResult::Error(_))
    ));

    fs::remove_dir(&logical).unwrap();
    fs::write(&target_a, b"same").unwrap();
    std::os::unix::fs::symlink(&target_a, &logical).unwrap();
    let directory_certificate = SourceCertificate::from_epoch(
        PathObservationEpoch::from_shared(
            [readlink.dupe(), materialized.dupe()]
                .into_iter()
                .map(|demand| (demand.dupe(), directory.get(&demand).unwrap().dupe())),
        )
        .unwrap(),
    )
    .unwrap();
    let NativeFinalization::RetrySourceChanged {
        merged_epoch: restored,
    } = finalize_epoch_for_test(&runtime, token, &directory_certificate, &directory)
    else {
        panic!("restored symlink did not advance the certificate epoch");
    };
    assert_eq!(restored.get(&readlink), initial.get(&readlink));
    assert_eq!(
        restored.get(&materialized).unwrap(),
        initial.get(&materialized).unwrap()
    );
    assert!(!Arc::ptr_eq(
        restored.get(&materialized).unwrap(),
        initial.get(&materialized).unwrap()
    ));
    runtime.repository_materializer.discard(token).unwrap();
}

#[test]
fn build_command_root_identity_is_canonical_ordered_and_preflighted() {
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let configuration = build_test_configuration("target");
    let shorthand = BuildCommandRootKey::new(
        workspace.clone(),
        &[TargetPattern::parse("//pkg").unwrap()],
        configuration.clone(),
    )
    .unwrap();
    let explicit = BuildCommandRootKey::new(
        workspace.clone(),
        &[TargetPattern::parse("//pkg:pkg").unwrap()],
        configuration.clone(),
    )
    .unwrap();
    assert_eq!(shorthand, explicit);
    assert_eq!(shorthand.targets.as_ref(), [Arc::<str>::from("//pkg:pkg")]);

    let duplicate = BuildCommandRootKey::new(
        workspace.clone(),
        &[
            TargetPattern::parse("//pkg:pkg").unwrap(),
            TargetPattern::parse("//pkg:pkg").unwrap(),
        ],
        configuration.clone(),
    )
    .unwrap();
    let reversed = BuildCommandRootKey::new(
        workspace.clone(),
        &[
            TargetPattern::parse("//other:t").unwrap(),
            TargetPattern::parse("//pkg:pkg").unwrap(),
        ],
        configuration.clone(),
    )
    .unwrap();
    assert_ne!(duplicate, explicit);
    assert_ne!(reversed, explicit);
    assert_ne!(
        explicit,
        BuildCommandRootKey::new(
            workspace.clone(),
            &[TargetPattern::parse("//pkg:pkg").unwrap()],
            build_test_configuration_with_root_setting("other"),
        )
        .unwrap()
    );
    assert_ne!(
        explicit,
        BuildCommandRootKey::new(
            NormalizedAbsolutePath::new("/other").unwrap(),
            &[TargetPattern::parse("//pkg:pkg").unwrap()],
            configuration.clone(),
        )
        .unwrap()
    );
    assert!(
        BuildCommandRootKey::new(
            workspace.clone(),
            &[TargetPattern::parse("@repo//pkg:t").unwrap()],
            configuration.clone(),
        )
        .is_ok()
    );
    for targets in [
        vec![TargetPattern::parse("@repo//pkg:all").unwrap()],
        vec![TargetPattern::parse("@repo//pkg/...").unwrap()],
        vec![
            TargetPattern::parse("//pkg:t").unwrap(),
            TargetPattern::parse("@repo//pkg:t").unwrap(),
        ],
        vec![
            TargetPattern::parse("@repo//pkg:one").unwrap(),
            TargetPattern::parse("@repo//pkg:two").unwrap(),
        ],
    ] {
        assert!(matches!(
            BuildCommandRootKey::new(workspace.clone(), &targets, configuration.clone()),
            Err(BuildCommandRequestError::ExternalRepository { .. })
        ));
    }
    assert!(matches!(
        BuildCommandRootKey::new(
            workspace,
            &[TargetPattern::parse("//pkg/...").unwrap()],
            configuration,
        ),
        Err(BuildCommandRequestError::RecursivePattern { pattern })
            if pattern.as_ref() == "//pkg/..."
    ));
}

#[tokio::test]
async fn build_command_root_anchors_empty_and_preserves_ordered_package_results() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(LegacyBuildTracker::default());
    let user_data = UserComputationData {
        activation_tracker: Some(tracker.clone() as Arc<dyn ActivationTracker>),
        ..Default::default()
    };
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let configuration = build_test_configuration("target");
    let empty_key =
        BuildCommandRootKey::new(workspace.clone(), &[], configuration.clone()).unwrap();
    let mut empty =
        build_root_transaction_with_data(&dice, BuildRootEpoch::base(1).build(), user_data).await;
    let empty_outcome = compute_build_root(&mut empty, &empty_key, &tracker).await;
    let slug_bzlmod_v2::SourcePreparationOutcome::Complete(empty_value) = &empty_outcome else {
        panic!("complete root anchor returned Need");
    };
    assert!(empty_value.as_ref().as_ref().unwrap().targets.is_empty());
    assert!(BuildCommandRootKey::validity(&empty_outcome));
    assert!(BuildCommandRootKey::equality(
        &empty_outcome,
        &empty_outcome
    ));

    let targets = [
        TargetPattern::parse("//second:all").unwrap(),
        TargetPattern::parse("//first:t").unwrap(),
        TargetPattern::parse("//first:t").unwrap(),
    ];
    let key = BuildCommandRootKey::new(workspace, &targets, configuration).unwrap();
    let mut epoch = BuildRootEpoch::base(2);
    epoch.package("first", "filegroup(name = \"t\")\n", 2);
    epoch.package("second", "filegroup(name = \"other\")\n", 2);
    let user_data = UserComputationData {
        activation_tracker: Some(tracker.clone() as Arc<dyn ActivationTracker>),
        ..Default::default()
    };
    let mut transaction = build_root_transaction_with_data(&dice, epoch.build(), user_data).await;
    let value = compute_build_root(&mut transaction, &key, &tracker).await;
    let slug_bzlmod_v2::SourcePreparationOutcome::Complete(value) = value else {
        panic!("complete package bundle returned Need");
    };
    let targets = &value.as_ref().as_ref().unwrap().targets;
    assert_eq!(
        targets
            .iter()
            .map(|target| target.pattern.as_ref())
            .collect::<Vec<_>>(),
        ["//second:all", "//first:t", "//first:t"]
    );
    assert!(targets.iter().all(|target| target.analysis.is_none()));
}

#[tokio::test]
async fn build_action_closure_traverses_alias_and_generated_nodes_but_excludes_null_nodes() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        &[TargetPattern::parse("//:root").unwrap()],
        build_test_configuration("target"),
    )
    .unwrap();
    let mut transaction = build_root_transaction(&dice, delegating_action_closure_epoch(1)).await;
    let outcome = transaction.compute(&key).await.unwrap();
    let evaluation = complete_build_evaluation(&outcome);

    assert_eq!(evaluation.analyzed_target_count(), 1);
    assert_eq!(evaluation.declared_action_count(), 1);
    assert_eq!(
        evaluation
            .analyses()
            .map(|analysis| analysis.key().label().to_string())
            .collect::<Vec<_>>(),
        [
            "@@//:root",
            "@@//:alias_outer",
            "@@//:producer.out",
            "@@//.slug_test_host:host",
            "@@//:alias_inner",
            "@@//:producer",
        ]
    );
    assert!(
        evaluation
            .analyses()
            .all(|analysis| analysis.configured_target_key().is_some())
    );
    let root = evaluation.analyses().next().unwrap();
    assert_eq!(root.edges().len(), 5);
    assert_eq!(
        root.edges()
            .iter()
            .filter(|edge| edge.target().configured_target().is_none())
            .count(),
        2,
        "source and declaring-visibility null nodes stay outside the build action closure"
    );
    let producer = evaluation.analyses().last().unwrap();
    assert_eq!(producer.actions().len(), 1);
    assert_eq!(
        producer.actions()[0].outputs()[0].root_relative_path(),
        "producer.out"
    );
}

#[tokio::test]
async fn top_level_native_label_flag_enters_configured_analysis() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        &[TargetPattern::parse("//:flag").unwrap()],
        build_test_configuration("target"),
    )
    .unwrap();
    let mut epoch = BuildRootEpoch::base(1);
    epoch.package("", "filegroup(name = \"actual\")\nlabel_flag(name = \"flag\", build_setting_default = \":actual\")\n", 1);
    let mut transaction = build_root_transaction(&dice, epoch.build()).await;
    let outcome = transaction.compute(&key).await.unwrap();
    let evaluation = complete_build_evaluation(&outcome);
    assert_eq!(evaluation.analyzed_target_count(), 1);
    assert_eq!(evaluation.declared_action_count(), 0);
    assert!(evaluation.targets[0].analysis.is_some());
    assert!(
        evaluation
            .analyses()
            .any(|result| result.key().label().to_string() == "@@//:actual")
    );
}

#[tokio::test]
async fn build_action_closure_is_roots_first_breadth_first_and_deduplicates_diamonds() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        &[
            TargetPattern::parse("//top:top").unwrap(),
            TargetPattern::parse("//left:left").unwrap(),
            TargetPattern::parse("//top:top").unwrap(),
        ],
        build_test_configuration("target"),
    )
    .unwrap();
    let tracker = Arc::new(ActionClosureTracker::default());
    let mut user_data = UserComputationData {
        activation_tracker: Some(tracker.dupe()),
        ..Default::default()
    };
    user_data.data.set(CaptureEvaluationEvents);
    let mut transaction = build_root_transaction_with_data(
        &dice,
        action_closure_epoch(1, "shared-a", true, true),
        user_data,
    )
    .await;
    let outcome = transaction.compute(&key).await.unwrap();
    let evaluation = complete_build_evaluation(&outcome);
    assert_eq!(evaluation.analyzed_target_count(), 3);
    assert_eq!(evaluation.declared_action_count(), 4);
    assert_eq!(
        evaluation
            .analyses()
            .map(|analysis| analysis.key().label().to_string())
            .collect::<Vec<_>>(),
        [
            "@@//top:top",
            "@@//left:left",
            "@@//right:right",
            "@@//.slug_test_host:host",
            "@@//shared:shared",
        ]
    );
    assert_eq!(
        evaluation
            .analyses()
            .filter_map(|analysis| analysis.actions().first())
            .map(|action| action.outputs()[0].root_relative_path())
            .collect::<Vec<_>>(),
        [
            "top/top.txt",
            "left/left.txt",
            "right/right.txt",
            "shared/shared.txt",
        ]
    );
    assert!(Arc::ptr_eq(
        evaluation.targets[0].analysis.as_ref().unwrap(),
        &evaluation.action_closure[0],
    ));
    assert!(Arc::ptr_eq(
        evaluation.targets[1].analysis.as_ref().unwrap(),
        &evaluation.action_closure[1],
    ));
    assert!(Arc::ptr_eq(
        evaluation.targets[0].analysis.as_ref().unwrap(),
        evaluation.targets[2].analysis.as_ref().unwrap(),
    ));
    let activations = tracker.take();
    let mut evaluated = activations
        .iter()
        .filter(|(_, kind, _)| *kind == dice::ActivationKind::Evaluated)
        .filter_map(|(label, _, batch)| {
            if !label.starts_with("@@") {
                return None;
            }
            assert_eq!(
                batch.as_ref().map(|batch| batch.events().len()),
                Some(usize::from(label != "@@//.slug_test_host:host")),
                "target-local event batch for {label}"
            );
            Some(label.as_str())
        })
        .collect::<Vec<_>>();
    evaluated.sort();
    assert_eq!(
        evaluated,
        [
            "@@//.slug_test_host:host",
            "@@//.slug_test_host:host",
            "@@//.slug_test_host:host",
            "@@//left:left",
            "@@//right:right",
            "@@//shared:shared",
            "@@//top:top",
        ]
    );

    let mut warm_data = UserComputationData {
        activation_tracker: Some(tracker.dupe()),
        ..Default::default()
    };
    warm_data.data.set(CaptureEvaluationEvents);
    let mut warm_transaction = build_root_transaction_with_data(
        &dice,
        action_closure_epoch(1, "shared-a", true, true),
        warm_data,
    )
    .await;
    let warm = warm_transaction.compute(&key).await.unwrap();
    assert!(BuildCommandRootKey::equality(&outcome, &warm));
    assert!(tracker.take().is_empty());
}

#[tokio::test]
async fn resolved_run_view_reuses_exact_executable_filewrite_relation() {
    let fixture = RegisteredBuildFixture::new(Dice::builder().build(DetectCycles::Enabled));
    let key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        &[TargetPattern::parse("//:write").unwrap()],
        build_test_configuration("target"),
    )
    .unwrap();
    let mut rejected_tx = fixture
        .transaction(resolved_write_epoch(40, "setting_a", &[]))
        .await;
    let rejected = rejected_tx.compute(&key).await.unwrap();
    assert_eq!(
        complete_build_evaluation(&rejected)
            .resolved_run_semantic_view()
            .unwrap_err(),
        "run requires an executable non-test rule"
    );

    let replacements = [
        (
            "ctx.actions.write(out, \"content\\n\")",
            "ctx.actions.write(out, \"content\\n\", is_executable = True)",
        ),
        (
            "return [DefaultInfo(files = depset([out]))]",
            "return [DefaultInfo(executable = out)]",
        ),
        (
            "write = rule(implementation = _write, toolchains",
            "write = rule(implementation = _write, executable = True, toolchains",
        ),
    ];
    let mut executable_tx = fixture
        .transaction(resolved_write_epoch(41, "setting_a", &replacements))
        .await;
    let executable = executable_tx.compute(&key).await.unwrap();
    let analyzed = complete_build_evaluation(&executable);
    let actual_owner = analyzed.sole_requested_analysis().unwrap();
    let actual_default = actual_owner.providers().default_info().unwrap();
    assert!(actual_owner.providers().output_group_info().is_some());
    assert_eq!(actual_owner.providers().len(), 2);
    assert!(actual_default.files_to_run().support.is_some());
    assert!(actual_default.files_to_run().runfiles_manifest().is_some());
    assert!(actual_owner.actions().len() > 1);
    assert_eq!(
        analyzed.resolved_run_semantic_view().unwrap_err(),
        "run target requires only built-in DefaultInfo"
    );

    // Explicit low-level legacy-view fixture, NOT an admitted analyzed rule.
    // Real analysis above remains unchanged and rejected. Reuse only its loaded
    // package/anchor and resolved action-owner context; construct new providers,
    // action and result instead of stripping completed analysis metadata.
    use slug_build_api_v2::ActionKind;
    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::ActionOutputKind;
    use slug_build_api_v2::ActionSpec;
    use slug_build_api_v2::AnalysisArtifact;
    use slug_build_api_v2::DefaultInfo;
    use slug_build_api_v2::DerivedArtifactRoot;
    use slug_build_api_v2::ProviderCollection;
    use slug_build_api_v2::ProviderValue;
    use slug_build_api_v2::RetainedRunfiles;
    use slug_build_api_v2::RunfilesPackageDepset;
    let owner_key = actual_owner.configured_target_key().unwrap().clone();
    let root = DerivedArtifactRoot::bin(
        owner_key
            .configuration()
            .slug_configuration()
            .unwrap()
            .clone(),
    )
    .unwrap();
    let output = ActionOutput::new(root.clone(), "legacy-write.txt", ActionOutputKind::File);
    let AnalysisArtifact::Derived { owner, .. } = actual_default.executable().unwrap() else {
        panic!("the scaffold executable must be derived")
    };
    let artifact = AnalysisArtifact::Derived {
        owner: owner.clone(),
        output: output.clone(),
    };
    let files = DefaultInfo::from_file_target(artifact.clone())
        .files()
        .clone();
    let runfiles = RetainedRunfiles {
        files: files.clone(),
        ..RetainedRunfiles::empty()
    };
    let make_default = |files, default_runfiles, data_runfiles| {
        DefaultInfo::from_effective(
            files,
            default_runfiles,
            data_runfiles,
            Some(artifact.clone()),
        )
        .unwrap()
    };
    let info = make_default(files.clone(), runfiles.clone(), runfiles.clone());
    let action = |output, executable| {
        ActionSpec::new(
            ActionKind::Write {
                content: "legacy\n".to_owned(),
                is_executable: executable,
            },
            "FileWrite",
            vec![output],
        )
    };
    let write = action(output.clone(), true);
    let context = actual_owner
        .actions()
        .iter()
        .find(|action| matches!(action.kind(), ActionKind::Write { .. }))
        .unwrap()
        .context()
        .clone();
    let providers = |info| ProviderCollection::new(vec![ProviderValue::DefaultInfo(info)]).unwrap();
    let node = |providers, specs| {
        Arc::new(
            ConfiguredNodeResult::new_rule(
                owner_key.clone(),
                providers,
                Some(slug_loading_v2::RuleCapability {
                    rule_class: "legacy_view_fixture".into(),
                    executable: true,
                    test_kind: None,
                }),
                RunfilesPackageDepset::empty(),
            )
            .with_action_specs(specs, vec![context.clone()])
            .unwrap(),
        )
    };
    let evaluation = |requested, closure: Vec<Arc<ConfiguredNodeResult>>| {
        let mut target = analyzed.targets[0].clone();
        target.analysis = Some(requested);
        BuildCommandEvaluation {
            workspace: analyzed.workspace.dupe(),
            anchor: analyzed.anchor.clone(),
            targets: vec![target].into(),
            action_closure: super::ValidatedActionClosure::new(closure.into()).unwrap(),
        }
    };
    let owner = node(providers(info.clone()), vec![write.clone()]);
    let minimal = evaluation(owner.clone(), vec![owner.clone()]);
    let view = minimal.resolved_run_semantic_view().unwrap();
    assert_eq!(
        view.executable(),
        format!("{}/legacy-write.txt", root.path())
    );
    assert_eq!(view.file_write().action().output(), &output);
    assert!(std::ptr::eq(view.owner(), owner.as_ref()));
    assert!(std::ptr::eq(
        view.default_info(),
        owner.providers().default_info().unwrap()
    ));

    let empty_files = make_default(
        DefaultInfo::empty().files().clone(),
        runfiles.clone(),
        runfiles.clone(),
    );
    let empty_default_runfiles =
        make_default(files.clone(), RetainedRunfiles::empty(), runfiles.clone());
    let empty_data_runfiles = make_default(files, runfiles, RetainedRunfiles::empty());
    for invalid in [empty_files, empty_default_runfiles, empty_data_runfiles] {
        let invalid_owner = node(providers(invalid), vec![write.clone()]);
        assert_eq!(
            evaluation(invalid_owner.clone(), vec![invalid_owner])
                .resolved_run_semantic_view()
                .unwrap_err(),
            "run files and runfiles must contain only the executable"
        );
    }
    for invalid_write in [
        action(output.clone(), false),
        action(
            ActionOutput::new(root.clone(), "different.txt", ActionOutputKind::File),
            true,
        ),
    ] {
        let invalid_owner = node(providers(info.clone()), vec![invalid_write]);
        assert_eq!(
            evaluation(invalid_owner.clone(), vec![invalid_owner])
                .resolved_run_semantic_view()
                .unwrap_err(),
            "run executable is not the sole executable FileWrite output"
        );
    }
    let extra = action(
        ActionOutput::new(root, "extra.txt", ActionOutputKind::File),
        true,
    );
    let extra_owner = node(providers(info.clone()), vec![write, extra]);
    for closure in [vec![], vec![extra_owner]] {
        assert_eq!(
            evaluation(owner.clone(), closure)
                .resolved_run_semantic_view()
                .unwrap_err(),
            "run requires exactly one action in the configured closure"
        );
    }
    let other = Arc::new(ConfiguredNodeResult::new_rule(
        slug_analysis_v2::ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:other").unwrap(),
            owner_key.configuration().clone(),
        ),
        providers(info),
        owner.rule_capability().cloned(),
        RunfilesPackageDepset::empty(),
    ));
    assert_eq!(
        evaluation(other, vec![owner])
            .resolved_run_semantic_view()
            .unwrap_err(),
        "run executable is not the sole executable FileWrite output"
    );
}

#[tokio::test]
async fn resolved_file_write_view_borrows_immutable_owner_context_without_closure_lookup() {
    let fixture = RegisteredBuildFixture::new(Dice::builder().build(DetectCycles::Enabled));
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let targets = [TargetPattern::parse("//:write").unwrap()];
    let key =
        BuildCommandRootKey::new(workspace, &targets, build_test_configuration("target")).unwrap();
    let mut transaction = fixture
        .transaction(resolved_write_epoch(3, "setting_a", &[]))
        .await;
    let outcome = transaction.compute(&key).await.unwrap();
    let base = complete_build_evaluation(&outcome);
    let views = base.resolved_file_write_semantic_views().unwrap();
    let baseline_projection = resolved_setting_label(base);
    assert_eq!(baseline_projection, "@@//:setting_a");
    assert_eq!(
        views[0].action().execution_platform().label().to_string(),
        "@@//:platform"
    );
    let toolchain_row = &views[0].action().toolchain().unwrap().rows()[0];
    assert_eq!(toolchain_row.requested().label().to_string(), "@@//:type");
    assert_eq!(
        toolchain_row
            .selected()
            .unwrap()
            .implementation()
            .label()
            .to_string(),
        "@@//:implementation"
    );
    assert_eq!(
        toolchain_row
            .selected()
            .unwrap()
            .info()
            .field("marker")
            .unwrap()
            .as_str(),
        Some("toolchain")
    );
    let without_platform = BuildCommandEvaluation {
        workspace: base.workspace.dupe(),
        anchor: base.anchor.clone(),
        targets: base.targets.clone(),
        action_closure: super::ValidatedActionClosure::new(
            base.action_closure
                .iter()
                .filter(|node| node.kind() != &ConfiguredNodeKind::Platform)
                .cloned()
                .collect(),
        )
        .unwrap(),
    };
    let retained = without_platform
        .resolved_file_write_semantic_views()
        .unwrap();
    assert_eq!(
        resolved_setting_label(&without_platform),
        baseline_projection
    );
    assert!(Arc::ptr_eq(
        views[0].action().context(),
        retained[0].action().context(),
    ));
    let mut edited_tx = fixture
        .transaction(resolved_write_epoch(4, "setting_b", &[]))
        .await;
    let edited = edited_tx.compute(&key).await.unwrap();
    let edited_projection = resolved_setting_label(complete_build_evaluation(&edited));
    assert_eq!(edited_projection, "@@//:setting_b");
    assert_ne!(edited_projection, baseline_projection);
    let mut restored_tx = fixture
        .transaction(resolved_write_epoch(5, "setting_a", &[]))
        .await;
    let restored = restored_tx.compute(&key).await.unwrap();
    let restored_projection = resolved_setting_label(complete_build_evaluation(&restored));
    assert_eq!(restored_projection, "@@//:setting_a");
    assert_eq!(restored_projection, baseline_projection);
}

#[tokio::test]
async fn cpp_owner_receipt_proves_published_selected_toolchain_payload() {
    use crate::runtime::aquery_receipt::owner_contexts_for_test;

    let fixture = RegisteredBuildFixture::new(Dice::builder().build(DetectCycles::Enabled));
    let key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        &[TargetPattern::parse("//:write").unwrap(), TargetPattern::parse("//:other").unwrap()],
        build_test_configuration("target"),
    ).unwrap();
    let original = "    return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]";
    let shared = "    common = depset([ctx.attr.marker])
    return [platform_common.ToolchainInfo(first = common, second = common)]";
    let split = "    common = depset([ctx.attr.marker])
    return [platform_common.ToolchainInfo(first = common, second = depset([ctx.attr.marker]))]";
    let changed = "    common = depset([ctx.attr.marker + 'edit'])
    return [platform_common.ToolchainInfo(first = common, second = common)]";
    let unsupported = "    common = depset([ctx.attr.marker])
    return [platform_common.ToolchainInfo(first = common, second = common, deferred = lambda: 'opaque')]";
    let mut digests = Vec::new();
    for (index, contents) in [shared, split, changed, shared, unsupported].into_iter().enumerate() {
        let mut tx = fixture.transaction(resolved_write_epoch(
            100 + index as i64, "setting_a", &[(original, contents)],
        )).await;
        let outcome = tx.compute(&key).await.unwrap();
        let evaluation = complete_build_evaluation(&outcome);
        let views = evaluation.resolved_file_write_semantic_views_in_closure().unwrap();
        let [first, second] = views.as_slice() else { panic!("expected two selected actions"); };
        let contexts = [first.action().context().as_ref(), second.action().context().as_ref()];
        for context in contexts {
            let [row] = context.toolchain().unwrap().rows() else { panic!("expected one selected toolchain"); };
            assert!(row.selected().unwrap().info().original_origin().is_some());
        }
        let (digest, omissions) = owner_contexts_for_test(&contexts);
        if index == 4 {
            assert_eq!(omissions[0], Some("cpp_compile_retained_recipe"));
            assert!(omissions[1].is_some());
        } else {
            assert_eq!(omissions, [None, None]);
        }
        digests.push(digest);
    }
    assert_ne!(digests[0], digests[1], "equal independent depsets change alias topology");
    assert_ne!(digests[0], digests[2], "changed toolchain data changes the proof");
    assert_eq!(digests[0], digests[3]);
}

#[test]
fn filewrite_aquery_text_matches_frozen_baseline() {
    let (workspace, _archives) = rust_toolchain_callback_tests::assemble_callback_base_workspace();
    let root = workspace.path();
    let module_path = root.join("MODULE.bazel");
    let (module, defs, build) =
        resolved_write_sources(&fs::read_to_string(&module_path).unwrap(), "setting_a", &[]);
    fs::write(module_path, module).unwrap();
    fs::write(root.join("defs.bzl"), defs).unwrap();
    fs::write(root.join("BUILD.bazel"), build).unwrap();
    let host_package = root.join(".slug_test_host");
    fs::create_dir(&host_package).unwrap();
    fs::write(host_package.join("BUILD.bazel"), FIXTURE_HOST_BUILD).unwrap();

    let runtime = test_runtime(root).unwrap();
    rust_toolchain_callback_tests::refresh_callback_sources(&runtime);
    let key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new(root).unwrap(),
        &[TargetPattern::parse("//:write").unwrap()],
        build_test_configuration("target"),
    )
    .unwrap();
    let mut inputs = NativeDemandRequestInputBundle::normalized_initial();
    inputs.registry_urls = RegistryUrls::new([format!("file://{}/registry", root.display())]);
    let driven = runtime.drive_command(inputs, key).unwrap();
    let evaluation = driven
        .accepted
        .terminal_for_test()
        .as_ref()
        .as_ref()
        .unwrap();
    let views = evaluation.resolved_file_write_semantic_views().unwrap();
    let [view] = views.as_slice() else {
        panic!("expected one resolved FileWrite action")
    };
    let [toolchain] = view.action().toolchain().unwrap().rows() else {
        panic!("expected one resolved toolchain")
    };
    let selected = toolchain.selected().unwrap();
    assert_eq!(
        selected.implementation().label().to_string(),
        "@@//:implementation"
    );
    assert_eq!(
        selected.info().field("marker").unwrap().as_str(),
        Some("toolchain")
    );

    let text = crate::runtime::format_file_write_aquery_text_output(evaluation).unwrap();
    assert_eq!(
        text,
        concat!(
            "action 'Writing file write.txt'\n",
            "  Mnemonic: FileWrite\n",
            "  Target: //:write\n",
            "  Configuration: slugcfg-v2:d207d0a23a88560854476d34d8fef18d11d94904baa2b0aef3a91fa08c6faa88\n",
            "  Execution platform: //:platform\n",
            "  SlugActionToken: slugact-display-v1:7e8274de9c2b4d7554a28fb7a61b3af4f2e777f5251055dcf7899e7a650e82f7\n",
            "  Inputs: []\n",
            "  Outputs: [bazel-out/slugcfg-v2-d207d0a23a88560854476d34d8fef18d11d94904baa2b0aef3a91fa08c6faa88/bin/write.txt]\n",
            "  IsExecutable: false\n\n",
        )
    );

    let missing = BuildCommandEvaluation {
        workspace: evaluation.workspace.dupe(),
        anchor: evaluation.anchor.clone(),
        targets: Vec::new().into(),
        action_closure: evaluation.action_closure.clone(),
    };
    assert_eq!(
        crate::runtime::format_file_write_aquery_text_output(&missing),
        Err("FileWrite aquery requires exactly one requested analysis")
    );
    let duplicated = BuildCommandEvaluation {
        workspace: evaluation.workspace.dupe(),
        anchor: evaluation.anchor.clone(),
        targets: vec![evaluation.targets[0].clone(), evaluation.targets[0].clone()].into(),
        action_closure: evaluation.action_closure.clone(),
    };
    assert_eq!(
        crate::runtime::format_file_write_aquery_text_output(&duplicated),
        Err("FileWrite aquery requires exactly one requested analysis")
    );
}

#[tokio::test]
async fn filewrite_aquery_text_keeps_root_order_and_excludes_dependency_actions() {
    let fixture = RegisteredBuildFixture::new(Dice::builder().build(DetectCycles::Enabled));
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let key = |target| {
        BuildCommandRootKey::new(
            workspace.clone(),
            &[TargetPattern::parse(target).unwrap()],
            build_test_configuration("target"),
        )
        .unwrap()
    };
    let mut transaction = fixture
        .transaction(resolved_write_epoch(20, "setting_a", &[]))
        .await;
    let outcome = transaction.compute(&key("//:ordered")).await.unwrap();
    let evaluation = complete_build_evaluation(&outcome);
    assert_eq!(evaluation.declared_action_count(), 3);
    let text = crate::runtime::format_file_write_aquery_text_output(evaluation).unwrap();
    assert_eq!(text.matches("action '").count(), 2);
    assert!(text.find("z-root.txt").unwrap() < text.find("a-root.txt").unwrap());
    assert!(!text.contains("write.txt"));
    assert_eq!(text.matches("\n\n").count(), 2);
    assert!(text.ends_with("  IsExecutable: false\n\n"));

    let deps_text = crate::runtime::format_file_write_aquery_text_output_for_scope(
        evaluation,
        slug_query_v2::AqueryScope::Deps,
    )
    .unwrap();
    assert_eq!(deps_text.matches("action '").count(), 3);
    assert!(deps_text.contains("write.txt"));
    assert_eq!(deps_text.matches("\n\n").count(), 3);

    let mut empty_transaction = fixture
        .transaction(resolved_write_epoch(21, "setting_a", &[]))
        .await;
    let empty = empty_transaction.compute(&key("//:empty")).await.unwrap();
    assert_eq!(
        crate::runtime::format_file_write_aquery_text_output(complete_build_evaluation(&empty)),
        Err("FileWrite aquery text requires at least one resolved action")
    );
}

#[tokio::test]
async fn filewrite_semantic_identity_discriminates_admitted_structure_and_restores() {
    let fixture = RegisteredBuildFixture::new(Dice::builder().build(DetectCycles::Enabled));
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let configuration = build_test_configuration("target");
    let key = |target: &str, configuration: ConfigurationKey| {
        BuildCommandRootKey::new(
            workspace.clone(),
            &[TargetPattern::parse(target).unwrap()],
            configuration,
        )
        .unwrap()
    };
    let baseline_key = key("//:write", configuration.clone());
    let baseline = resolved_identity(
        &fixture,
        &baseline_key,
        resolved_write_epoch(20, "setting_a", &[]),
    )
    .await;
    assert!(baseline.as_bytes().starts_with(b"slugact\0\0\x01"));
    let baseline_token = baseline.aquery_display_token();
    assert!(baseline_token.starts_with("slugact-display-v1:"));
    assert_eq!(baseline_token.len(), 83);
    let owner = resolved_identity(
        &fixture,
        &key("//:other", configuration.clone()),
        resolved_write_epoch(21, "setting_a", &[]),
    )
    .await;
    let configured = resolved_identity(
        &fixture,
        &key(
            "//:write",
            build_test_configuration_with_root_setting("changed"),
        ),
        resolved_write_epoch(22, "setting_a", &[]),
    )
    .await;
    let output = resolved_identity(
        &fixture,
        &baseline_key,
        resolved_write_epoch(23, "setting_a", &[("write.txt", "changed.txt")]),
    )
    .await;
    let content = resolved_identity(
        &fixture,
        &baseline_key,
        resolved_write_epoch(24, "setting_a", &[(r#""content\n""#, r#""changed\n""#)]),
    )
    .await;
    let property = resolved_identity(
        &fixture,
        &baseline_key,
        resolved_write_epoch(
            25,
            "setting_a",
            &[(
                r#"{"z": "last", "a": "first"}"#,
                r#"{"z": "changed", "a": "first"}"#,
            )],
        ),
    )
    .await;
    for changed in [owner, configured, output, content, property] {
        assert_ne!(changed.aquery_display_token(), baseline_token);
        assert_ne!(changed, baseline);
    }
    let reordered = resolved_identity(
        &fixture,
        &baseline_key,
        resolved_write_epoch(
            26,
            "setting_a",
            &[(
                r#"{"z": "last", "a": "first"}"#,
                r#"{"a": "first", "z": "last"}"#,
            )],
        ),
    )
    .await;
    assert_eq!(reordered, baseline);
    assert_eq!(reordered.aquery_display_token(), baseline_token);
    let platform = resolved_identity(
        &fixture,
        &baseline_key,
        resolved_write_epoch(27, "setting_a", &[("//:platform", "//:platform_alt")]),
    )
    .await;
    assert_ne!(platform, baseline);
    assert_ne!(platform.aquery_display_token(), baseline_token);
    let platform_restored = resolved_identity(
        &fixture,
        &baseline_key,
        resolved_write_epoch(28, "setting_a", &[]),
    )
    .await;
    assert_eq!(platform_restored, baseline);
    assert_eq!(platform_restored.aquery_display_token(), baseline_token);
    let constraint = resolved_identity(
        &fixture,
        &baseline_key,
        resolved_write_epoch(29, "setting_b", &[]),
    )
    .await;
    assert_ne!(constraint, baseline);
    assert_ne!(constraint.aquery_display_token(), baseline_token);
    let restored = resolved_identity(
        &fixture,
        &baseline_key,
        resolved_write_epoch(30, "setting_a", &[]),
    )
    .await;
    assert_eq!(restored, baseline);
    assert_eq!(restored.aquery_display_token(), baseline_token);
}

#[tokio::test]
async fn build_action_closure_retains_accepted_parent_second_first_actions() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let mut epoch = BuildRootEpoch::base(5);
    epoch.package("rules", "", 5);
    epoch.file("/workspace/rules/defs.bzl", ACTION_CLOSURE_DEFS, 5);
    epoch.package(
            "leaf",
            "load(\"//rules:defs.bzl\", \"node\")\nnode(name = \"first\", marker = \"first\")\nnode(name = \"second\", marker = \"second\")\n",
            5,
        );
    epoch.package(
            "parent",
            "load(\"//rules:defs.bzl\", \"node\")\nnode(name = \"parent\", deps = [\"//leaf:second\", \"//leaf:first\"], marker = \"parent\")\n",
            5,
        );
    let key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        &[TargetPattern::parse("//parent:parent").unwrap()],
        build_test_configuration("target"),
    )
    .unwrap();
    let mut transaction = build_root_transaction(&dice, epoch.build()).await;
    let outcome = transaction.compute(&key).await.unwrap();
    let evaluation = complete_build_evaluation(&outcome);
    assert_eq!(evaluation.analyzed_target_count(), 1);
    assert_eq!(evaluation.declared_action_count(), 3);
    assert_eq!(
        evaluation
            .analyses()
            .map(|analysis| analysis.key().label().to_string())
            .collect::<Vec<_>>(),
        [
            "@@//parent:parent",
            "@@//leaf:second",
            "@@//leaf:first",
            "@@//.slug_test_host:host",
        ]
    );
}

#[tokio::test]
async fn build_action_frontier_need_precedes_an_earlier_sibling_analysis_error() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let configuration = build_test_configuration("target");
    let error_target = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//error:missing").unwrap(),
        configuration.clone(),
    );
    let mut epoch = BuildRootEpoch::base(6);
    epoch.package("error", "", 6);
    let mut transaction = build_root_transaction(&dice, epoch.build()).await;
    let error = transaction
        .compute(
            &ConfiguredNodeAnalysisKey::new(
                NormalizedAbsolutePath::new("/workspace").unwrap(),
                error_target.clone(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        error,
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref value)
            if value.as_ref().is_err()
    ));

    let need_target = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//need:child").unwrap(),
        configuration,
    );
    let reduced = collect_build_action_frontier(vec![
        (error_target, error),
        (
            need_target,
            slug_bzlmod_v2::SourcePreparationOutcome::Need(build_test_need("/workspace/need")),
        ),
    ])
    .unwrap();
    let slug_bzlmod_v2::SourcePreparationOutcome::Need(needs) = reduced else {
        panic!("same-frontier analysis error won over sibling Need")
    };
    assert_eq!(
        needs.path_observations().unwrap().demands()[0]
            .path()
            .as_path(),
        Path::new("/workspace/need")
    );
}

#[tokio::test]
async fn build_action_closure_tracks_child_actions_prunes_orphans_and_restores_equality() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        &[TargetPattern::parse("//top:top").unwrap()],
        build_test_configuration("target"),
    )
    .unwrap();
    let mut first_transaction =
        build_root_transaction(&dice, action_closure_epoch(10, "shared-a", true, true)).await;
    let first = first_transaction.compute(&key).await.unwrap();
    let first_evaluation = complete_build_evaluation(&first);
    let first_parent = first_evaluation.action_closure[0].dupe();
    let first_shared = first_evaluation.action_closure[4].dupe();

    let mut warm_transaction =
        build_root_transaction(&dice, action_closure_epoch(10, "shared-a", true, true)).await;
    let warm = warm_transaction.compute(&key).await.unwrap();
    assert!(BuildCommandRootKey::equality(&first, &warm));

    let mut edited_transaction =
        build_root_transaction(&dice, action_closure_epoch(11, "shared-b", true, true)).await;
    let edited = edited_transaction.compute(&key).await.unwrap();
    let edited_evaluation = complete_build_evaluation(&edited);
    assert!(!BuildCommandRootKey::equality(&first, &edited));
    assert_eq!(
        first_parent.as_ref(),
        edited_evaluation.action_closure[0].as_ref()
    );
    assert_ne!(
        first_shared.as_ref(),
        edited_evaluation.action_closure[4].as_ref()
    );

    let mut orphaned_transaction =
        build_root_transaction(&dice, action_closure_epoch(12, "shared-b", false, true)).await;
    let orphaned = orphaned_transaction.compute(&key).await.unwrap();
    assert_eq!(
        complete_build_evaluation(&orphaned).declared_action_count(),
        3
    );
    let mut pruned_transaction =
        build_root_transaction(&dice, action_closure_epoch(12, "shared-c", false, true)).await;
    let pruned = pruned_transaction.compute(&key).await.unwrap();
    assert!(BuildCommandRootKey::equality(&orphaned, &pruned));

    let mut deleted_transaction =
        build_root_transaction(&dice, action_closure_epoch(13, "shared-b", true, false)).await;
    let deleted = deleted_transaction.compute(&key).await.unwrap();
    assert!(matches!(
        deleted,
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref value)
            if value.as_ref().is_err()
    ));

    let mut restored_transaction =
        build_root_transaction(&dice, action_closure_epoch(14, "shared-a", true, true)).await;
    let restored = restored_transaction.compute(&key).await.unwrap();
    assert!(BuildCommandRootKey::equality(&first, &restored));
}

#[tokio::test]
async fn build_command_root_selects_each_terminal_producer_once_for_duplicate_targets() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let effects = CommandEffectOwner::new();
    let attempt = effects.begin_attempt().unwrap();
    let demands = WorkspaceDemandOwner::new(&dice, workspace.clone());
    let mut user_data = UserComputationData::default();
    demands
        .install(&dice, &mut user_data, Some(attempt.clone()))
        .unwrap();

    let definitions = r#"
print("BZL")
def _impl(ctx):
    print("ANALYSIS")
    return [DefaultInfo(files = depset([]))]
probe = rule(implementation = _impl)
"#;
    let mut epoch = BuildRootEpoch::base(3);
    epoch.file("/workspace/MODULE.bazel", "print(\"MODULE\")\n", 3);
    epoch.package("rules", "", 3);
    epoch.file("/workspace/rules/defs.bzl", definitions, 3);
    epoch.package(
        "app",
        "print(\"BUILD\")\nload(\"//rules:defs.bzl\", \"probe\")\nprobe(name = \"t\")\n",
        3,
    );
    let targets = [
        TargetPattern::parse("//app:t").unwrap(),
        TargetPattern::parse("//app:t").unwrap(),
    ];
    let key =
        BuildCommandRootKey::new(workspace, &targets, build_test_configuration("target")).unwrap();
    let mut transaction = build_root_transaction_with_data(&dice, epoch.build(), user_data).await;
    let value = transaction.compute(&key).await.unwrap();
    assert!(matches!(
        value,
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref value)
            if value.as_ref().as_ref().unwrap().targets.len() == 2
    ));
    let sealed = attempt.seal_terminal().unwrap();
    assert_eq!(sealed.root_count(), 1);
    let sidecars = sealed.select(&transaction).await.unwrap();
    assert_terminal_fixture_prints(sidecars, BUILD_FIXTURE_PRINTS);
}

const BUILD_FIXTURE_PRINTS: &[&str] = &["MODULE", "MODULE", "BZL", "BUILD", "MODULE", "ANALYSIS"];

fn assert_terminal_fixture_prints(sidecars: SelectedCommandSidecars, expected: &[&str]) {
    let (events, _, _terminal) = sidecars.into_parts();
    if expected.is_empty() {
        assert!(
            events.batches().is_empty(),
            "empty terminal producers retained event batches"
        );
    }
    let (published, accepted) = events.reconcile(&AcceptedEventEpoch::empty());
    let mut producers = SmallSet::new();
    for (node, batch) in accepted.entries.iter() {
        if !batch.events().is_empty() {
            assert!(producers.insert(*node), "duplicate print producer {node:?}");
        }
    }
    assert_eq!(producers.len(), expected.len());
    let texts = published
        .batches()
        .iter()
        .map(|batch| {
            let [EvaluationEvent::StarlarkPrint { text, .. }] = batch.events() else {
                panic!("expected one print per fixture producer: {batch:?}");
            };
            text.as_str()
        })
        .collect::<Vec<_>>();
    assert_eq!(texts, expected);
}

#[tokio::test]
async fn build_command_root_terminal_closure_retains_reused_and_clears_retry_only_batches() {
    for (retain_prints, expected) in [(true, BUILD_FIXTURE_PRINTS), (false, &[][..])] {
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let effects = CommandEffectOwner::new();
        let demands = WorkspaceDemandOwner::new(&dice, workspace.clone());
        let key = BuildCommandRootKey::new(
            workspace,
            &[
                TargetPattern::parse("//app:t").unwrap(),
                TargetPattern::parse("//later:all").unwrap(),
            ],
            build_test_configuration("target"),
        )
        .unwrap();
        let epoch = |variant: i64, prints: bool, later: bool| {
            let mut epoch = BuildRootEpoch::base(variant);
            epoch.file(
                "/workspace/MODULE.bazel",
                if prints { "print(\"MODULE\")\n" } else { "" },
                variant,
            );
            epoch.package("rules", "", variant);
            let definition_name = if prints { "old.bzl" } else { "new.bzl" };
            epoch.file(
                    &format!("/workspace/rules/{definition_name}"),
                    if prints {
                        "print(\"BZL\")\ndef _impl(ctx):\n    print(\"ANALYSIS\")\n    return [DefaultInfo(files = depset([]))]\nprobe = rule(implementation = _impl)\n"
                    } else {
                        "def _impl(ctx):\n    return [DefaultInfo(files = depset([]))]\nprobe = rule(implementation = _impl)\n"
                    },
                    variant,
                );
            epoch.package(
                "app",
                if prints {
                    "print(\"BUILD\")\nload(\"//rules:old.bzl\", \"probe\")\nprobe(name = \"t\")\n"
                } else {
                    "load(\"//rules:new.bzl\", \"probe\")\nprobe(name = \"t\")\n"
                },
                variant,
            );
            if later {
                epoch.package("later", "filegroup(name = \"t\")\n", variant);
            }
            epoch.build()
        };

        let retry = effects.begin_attempt().unwrap();
        let mut retry_data = UserComputationData::default();
        demands
            .install(&dice, &mut retry_data, Some(retry.clone()))
            .unwrap();
        let mut retry_transaction =
            build_root_transaction_with_data(&dice, epoch(60, true, false), retry_data).await;
        assert!(matches!(
            retry_transaction.compute(&key).await.unwrap(),
            slug_bzlmod_v2::SourcePreparationOutcome::Need(_)
        ));
        retry.seal_retry().unwrap();

        let terminal = effects.begin_attempt().unwrap();
        let mut terminal_data = UserComputationData::default();
        demands
            .install(&dice, &mut terminal_data, Some(terminal.clone()))
            .unwrap();
        let terminal_variant = if retain_prints { 60 } else { 61 };
        let mut terminal_transaction = build_root_transaction_with_data(
            &dice,
            epoch(terminal_variant, retain_prints, true),
            terminal_data,
        )
        .await;
        assert!(matches!(
            terminal_transaction.compute(&key).await.unwrap(),
            slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref value)
                if value.as_ref().is_ok()
        ));
        let selected = terminal
            .seal_terminal()
            .unwrap()
            .select(&terminal_transaction)
            .await
            .unwrap();
        assert_terminal_fixture_prints(selected, expected);
    }
}

#[tokio::test]
async fn build_command_root_unions_target_needs_and_replays_typed_analysis_lifecycle() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let union_key = BuildCommandRootKey::new(
        workspace.clone(),
        &[
            TargetPattern::parse("//left:t").unwrap(),
            TargetPattern::parse("//right:t").unwrap(),
        ],
        build_test_configuration("target"),
    )
    .unwrap();
    let mut need_transaction =
        build_root_transaction(&dice, BuildRootEpoch::base(10).build()).await;
    let need = need_transaction.compute(&union_key).await.unwrap();
    let slug_bzlmod_v2::SourcePreparationOutcome::Need(needs) = &need else {
        panic!("independent missing packages did not return Need");
    };
    let paths = needs
        .path_observations()
        .unwrap()
        .demands()
        .iter()
        .map(|demand| demand.path().as_path())
        .collect::<Vec<_>>();
    assert!(paths.contains(&Path::new("/workspace/left")), "{paths:?}");
    assert!(paths.contains(&Path::new("/workspace/right")), "{paths:?}");
    assert!(!BuildCommandRootKey::validity(&need));
    assert!(!BuildCommandRootKey::equality(&need, &need));

    let key = BuildCommandRootKey::new(
        workspace,
        &[TargetPattern::parse("//app:t").unwrap()],
        build_test_configuration("target"),
    )
    .unwrap();
    let epoch = |variant: i64, marker: &str, deleted: bool| {
        let mut epoch = BuildRootEpoch::base(variant);
        epoch.package("rules", "", variant);
        epoch.file(
                "/workspace/rules/defs.bzl",
                &format!(
                    "def _impl(ctx):\n    print(\"{marker}\")\n    return [DefaultInfo(files = depset([]))]\nprobe = rule(implementation = _impl)\n"
                ),
                variant,
            );
        if deleted {
            epoch.deleted_package("app", variant);
        } else {
            epoch.package(
                "app",
                "load(\"//rules:defs.bzl\", \"probe\")\nprobe(name = \"t\")\n",
                variant,
            );
        }
        epoch.build()
    };
    let mut first_transaction = build_root_transaction(&dice, epoch(11, "V1", false)).await;
    let first = first_transaction.compute(&key).await.unwrap();
    let slug_bzlmod_v2::SourcePreparationOutcome::Complete(first_value) = &first else {
        panic!("first typed analysis returned Need");
    };
    assert!(
        first_value.as_ref().as_ref().unwrap().targets[0]
            .analysis
            .is_some()
    );

    let mut edited_transaction = build_root_transaction(&dice, epoch(12, "V2", false)).await;
    let edited = edited_transaction.compute(&key).await.unwrap();
    assert!(!BuildCommandRootKey::equality(&first, &edited));

    let mut deleted_transaction = build_root_transaction(&dice, epoch(13, "V2", true)).await;
    let deleted = deleted_transaction.compute(&key).await.unwrap();
    assert!(matches!(
        deleted,
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref value)
            if matches!(
                value.as_ref(),
                Err(BuildCommandError {
                    kind: BuildCommandErrorKind::Package(_),
                })
            )
    ));

    let mut restored_transaction = build_root_transaction(&dice, epoch(14, "V1", false)).await;
    let restored = restored_transaction.compute(&key).await.unwrap();
    assert!(BuildCommandRootKey::equality(&first, &restored));
}

#[tokio::test]
async fn build_command_root_anchor_need_and_error_suppress_target_branches() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        &[TargetPattern::parse("//app:t").unwrap()],
        build_test_configuration("target"),
    )
    .unwrap();
    let mut missing_epoch = BuildRootEpoch::default();
    missing_epoch.node("/", PathNodeKind::Directory, 19);
    missing_epoch.node("/workspace", PathNodeKind::Directory, 19);
    let mut missing_anchor = build_root_transaction(&dice, missing_epoch.build()).await;
    let missing = missing_anchor.compute(&key).await.unwrap();
    let slug_bzlmod_v2::SourcePreparationOutcome::Need(needs) = missing else {
        panic!("missing anchor did not return Need");
    };
    let paths = needs
        .path_observations()
        .unwrap()
        .demands()
        .iter()
        .map(|demand| demand.path().as_path())
        .collect::<Vec<_>>();
    assert!(
        paths.contains(&Path::new("/workspace/MODULE.bazel")),
        "{paths:?}"
    );
    assert!(!paths.contains(&Path::new("/workspace/app")), "{paths:?}");

    let mut invalid_epoch = BuildRootEpoch::base(20);
    invalid_epoch.file("/workspace/MODULE.bazel", "this is invalid (", 20);
    let mut invalid_anchor =
        build_root_transaction(&dice, invalid_epoch.build_from_authored_module_inputs()).await;
    let invalid = invalid_anchor.compute(&key).await.unwrap();
    assert!(matches!(
        invalid,
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref value)
            if matches!(
                value.as_ref(),
                Err(BuildCommandError {
                    kind: BuildCommandErrorKind::RootAnchor(_),
                })
            )
    ));
}

#[tokio::test]
async fn build_command_root_real_branches_use_no_legacy_keys_and_structure_missing_target() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(LegacyBuildTracker::default());
    let user_data = UserComputationData {
        activation_tracker: Some(tracker.clone() as Arc<dyn ActivationTracker>),
        ..Default::default()
    };
    let mut epoch = BuildRootEpoch::base(30);
    epoch.package("native", "filegroup(name = \"t\")\n", 30);
    epoch.package("rules", "", 30);
    epoch.file(
            "/workspace/rules/defs.bzl",
            "def _impl(ctx):\n    return [DefaultInfo(files = depset([]))]\nprobe = rule(implementation = _impl)\n",
            30,
        );
    epoch.package(
        "custom",
        "load(\"//rules:defs.bzl\", \"probe\")\nprobe(name = \"t\")\n",
        30,
    );
    let mut transaction = build_root_transaction_with_data(&dice, epoch.build(), user_data).await;
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let configuration = build_test_configuration("target");
    for pattern in ["//native:all", "//native:t", "//custom:t"] {
        let key = BuildCommandRootKey::new(
            workspace.clone(),
            &[TargetPattern::parse(pattern).unwrap()],
            configuration.clone(),
        )
        .unwrap();
        let value = compute_build_root(&mut transaction, &key, &tracker).await;
        assert!(matches!(
            value,
            slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref value)
                if value.as_ref().is_ok()
        ));
    }
    let missing_key = BuildCommandRootKey::new(
        workspace,
        &[TargetPattern::parse("//native:missing").unwrap()],
        configuration,
    )
    .unwrap();
    let missing = compute_build_root(&mut transaction, &missing_key, &tracker).await;
    assert!(matches!(
        missing,
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref value)
            if matches!(
                value.as_ref(),
                Err(BuildCommandError {
                    kind: BuildCommandErrorKind::TargetNotFound {
                        pattern,
                        package,
                        target,
                        build_file,
                    },
                }) if pattern.as_ref() == "//native:missing"
                    && package.as_str() == "native"
                    && target.as_str() == "missing"
                    && build_file == Path::new("/workspace/native/BUILD.bazel")
            )
    ));
    assert_eq!(tracker.forbidden.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn java_plugins_flag_alias_direct_build_fails_configured_analysis() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(LegacyBuildTracker::default());
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let source = "java_plugins_flag_alias(name = 'plugins')\n";
    for (variant, contents, configuration) in [
        (41, source, build_test_configuration("target")),
        (
            42,
            "# A changed BUILD still declares the same native rule\njava_plugins_flag_alias(name = 'plugins')\n",
            build_test_configuration_with_root_setting("changed"),
        ),
        (41, source, build_test_configuration("target")),
    ] {
        let key = BuildCommandRootKey::new(
            workspace.clone(),
            &[TargetPattern::parse("//native:plugins").unwrap()],
            configuration,
        )
        .unwrap();
        let mut epoch = BuildRootEpoch::base(variant);
        epoch.package("native", contents, variant);
        let user_data = UserComputationData {
            activation_tracker: Some(tracker.clone() as Arc<dyn ActivationTracker>),
            ..Default::default()
        };
        let mut transaction =
            build_root_transaction_with_data(&dice, epoch.build(), user_data).await;
        let value = compute_build_root(&mut transaction, &key, &tracker).await;
        assert!(
            matches!(
                value,
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref result)
                    if matches!(
                        result.as_ref(),
                        Err(BuildCommandError {
                            kind: BuildCommandErrorKind::Analysis(error),
                        }) if error.to_string().contains("is not a Starlark rule")
                    )
            ),
            "native Java plugins flag alias must not complete as LoadedOnly: {value:?}"
        );
    }
    assert_eq!(tracker.forbidden.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn feature_flag_provider_advertisement_without_instance_does_not_complete_direct_build() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(LegacyBuildTracker::default());
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let mut epoch = BuildRootEpoch::base(43);
    epoch.package("rules", "", 43);
    epoch.file(
        "/workspace/rules/defs.bzl",
        r#"FeatureFlagInfo = config_common.FeatureFlagInfo
def _dep(ctx): return [DefaultInfo()]
def _consumer(ctx): return [DefaultInfo()]
dep_rule = rule(implementation = _dep, provides = [FeatureFlagInfo])
consumer_rule = rule(
    implementation = _consumer,
    attrs = {"dep": attr.label(providers = [FeatureFlagInfo])},
)
"#,
        43,
    );
    epoch.package(
        "app",
        "load('//rules:defs.bzl', 'consumer_rule', 'dep_rule')\n\
         dep_rule(name = 'advertised')\n\
         consumer_rule(name = 'consumer', dep = ':advertised')\n",
        43,
    );
    let key = BuildCommandRootKey::new(
        workspace,
        &[TargetPattern::parse("//app:consumer").unwrap()],
        build_test_configuration("target"),
    )
    .unwrap();
    let user_data = UserComputationData {
        activation_tracker: Some(tracker.clone() as Arc<dyn ActivationTracker>),
        ..Default::default()
    };
    let mut transaction = build_root_transaction_with_data(&dice, epoch.build(), user_data).await;
    let value = compute_build_root(&mut transaction, &key, &tracker).await;
    assert!(
        matches!(
            value,
            slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref result)
                if matches!(
                    result.as_ref(),
                    Err(BuildCommandError {
                        kind: BuildCommandErrorKind::Analysis(error),
                    }) if error.to_string().contains("does not provide any admitted provider alternative")
                        && error.to_string().contains("FeatureFlagInfo")
                )
        ),
        "advertising a key without returning its instance must not publish a configured build: {value:?}"
    );
    assert_eq!(tracker.forbidden.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn feature_flag_provider_instance_completes_direct_build() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(LegacyBuildTracker::default());
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let mut epoch = BuildRootEpoch::base(44);
    epoch.package("rules", "", 44);
    epoch.file(
        "/workspace/rules/defs.bzl",
        r#"FeatureFlagInfo = config_common.FeatureFlagInfo
def _dep(ctx):
    return [FeatureFlagInfo(value = "ready")]
def _consumer(ctx):
    if FeatureFlagInfo not in ctx.attr.dep:
        fail("configured feature flag provider is missing")
    if ctx.attr.dep[FeatureFlagInfo].value != "ready":
        fail("configured feature flag value is wrong")
    return [DefaultInfo()]
dep_rule = rule(implementation = _dep, provides = [FeatureFlagInfo])
consumer_rule = rule(
    implementation = _consumer,
    attrs = {"dep": attr.label(providers = [FeatureFlagInfo])},
)
"#,
        44,
    );
    epoch.package(
        "app",
        "load('//rules:defs.bzl', 'consumer_rule', 'dep_rule')\n\
         dep_rule(name = 'actual')\n\
         consumer_rule(name = 'consumer', dep = ':actual')\n",
        44,
    );
    let key = BuildCommandRootKey::new(
        workspace,
        &[TargetPattern::parse("//app:consumer").unwrap()],
        build_test_configuration("target"),
    )
    .unwrap();
    let user_data = UserComputationData {
        activation_tracker: Some(tracker.clone() as Arc<dyn ActivationTracker>),
        ..Default::default()
    };
    let mut transaction = build_root_transaction_with_data(&dice, epoch.build(), user_data).await;
    let value = compute_build_root(&mut transaction, &key, &tracker).await;
    assert!(
        matches!(
            value,
            slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref result)
                if result.as_ref().as_ref().is_ok_and(|result| {
                    result.targets.len() == 1 && result.targets[0].analysis.is_some()
                })
        ),
        "an actual configured feature flag provider must complete direct Build: {value:?}"
    );
    assert_eq!(tracker.forbidden.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn build_command_root_replays_root_module_and_build_create_edit_delete_restore() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let configuration = build_test_configuration("target");
    let empty = BuildCommandRootKey::new(workspace.clone(), &[], configuration.clone()).unwrap();
    let module_epoch = |variant: i64, source: Option<&str>| {
        let mut epoch = BuildRootEpoch::base(variant);
        match source {
            Some(source) => epoch.file("/workspace/MODULE.bazel", source, variant),
            None => epoch.missing("/workspace/MODULE.bazel"),
        }
        epoch.build()
    };
    let mut missing_module = build_root_transaction(&dice, module_epoch(40, None)).await;
    let module_missing = missing_module.compute(&empty).await.unwrap();
    assert!(matches!(
        module_missing,
        slug_bzlmod_v2::SourcePreparationOutcome::Need(_)
    ));
    assert!(!BuildCommandRootKey::validity(&module_missing));
    let mut created_module =
        build_root_transaction(&dice, module_epoch(41, Some("module(name = \"one\")\n"))).await;
    let module_v1 = created_module.compute(&empty).await.unwrap();
    let mut edited_module =
        build_root_transaction(&dice, module_epoch(42, Some("module(name = \"two\")\n"))).await;
    let module_v2 = edited_module.compute(&empty).await.unwrap();
    assert!(!BuildCommandRootKey::equality(&module_v1, &module_v2));
    let mut deleted_module = build_root_transaction(&dice, module_epoch(43, None)).await;
    let module_deleted = deleted_module.compute(&empty).await.unwrap();
    assert!(matches!(
        module_deleted,
        slug_bzlmod_v2::SourcePreparationOutcome::Need(_)
    ));
    let mut restored_module =
        build_root_transaction(&dice, module_epoch(44, Some("module(name = \"one\")\n"))).await;
    let module_restored = restored_module.compute(&empty).await.unwrap();
    assert!(BuildCommandRootKey::equality(&module_v1, &module_restored));

    let package = BuildCommandRootKey::new(
        workspace,
        &[TargetPattern::parse("//app:all").unwrap()],
        configuration,
    )
    .unwrap();
    let build_epoch = |variant: i64, source: Option<&str>| {
        let mut epoch = BuildRootEpoch::base(variant);
        match source {
            Some(source) => epoch.package("app", source, variant),
            None => epoch.deleted_package("app", variant),
        }
        epoch.build()
    };
    let mut missing_build = build_root_transaction(&dice, build_epoch(45, None)).await;
    assert!(matches!(
        missing_build.compute(&package).await.unwrap(),
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref value)
            if matches!(
                value.as_ref(),
                Err(BuildCommandError {
                    kind: BuildCommandErrorKind::Package(_),
                })
            )
    ));
    let mut created_build =
        build_root_transaction(&dice, build_epoch(46, Some("filegroup(name = \"v1\")\n"))).await;
    let build_v1 = created_build.compute(&package).await.unwrap();
    let mut edited_build =
        build_root_transaction(&dice, build_epoch(47, Some("filegroup(name = \"v2\")\n"))).await;
    let build_v2 = edited_build.compute(&package).await.unwrap();
    assert!(!BuildCommandRootKey::equality(&build_v1, &build_v2));
    let mut deleted_build = build_root_transaction(&dice, build_epoch(48, None)).await;
    assert!(matches!(
        deleted_build.compute(&package).await.unwrap(),
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref value)
            if matches!(
                value.as_ref(),
                Err(BuildCommandError {
                    kind: BuildCommandErrorKind::Package(_),
                })
            )
    ));
    let mut restored_build =
        build_root_transaction(&dice, build_epoch(49, Some("filegroup(name = \"v1\")\n"))).await;
    let build_restored = restored_build.compute(&package).await.unwrap();
    assert!(BuildCommandRootKey::equality(&build_v1, &build_restored));
}

type ObservedBuildOutcome = slug_bzlmod_v2::SourcePreparationOutcome<
    Result<ObservedBuildCommandRoot, ObservedPathFrontierError>,
>;

fn singleton_package_all_key(pattern: &str) -> BuildCommandRootKey {
    BuildCommandRootKey::new(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        &[TargetPattern::parse(pattern).unwrap()],
        build_test_configuration("target"),
    )
    .unwrap()
}

fn complete_observed_build(outcome: &ObservedBuildOutcome) -> &ObservedBuildCommandRoot {
    let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(observed)) = outcome else {
        panic!("observed build did not complete successfully: {outcome:?}");
    };
    observed
}

#[derive(Debug, Clone)]
struct ObservedBuildActivation {
    key: String,
    kind: dice::ActivationKind,
    batch: Option<EventBatch>,
}

#[derive(Default)]
struct ObservedBuildTracker(Mutex<Vec<ObservedBuildActivation>>, Mutex<Vec<Vec<String>>>);

impl ObservedBuildTracker {
    fn take(&self) -> Vec<ObservedBuildActivation> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }

    fn take_root_dependencies(&self) -> Vec<Vec<String>> {
        std::mem::take(&mut *self.1.lock().unwrap())
    }
}

impl ActivationTracker for ObservedBuildTracker {
    fn key_activated(
        &self,
        key: &DynKey,
        deps: &mut dyn Iterator<Item = &DynKey>,
        _activation: ActivationData,
    ) {
        if key
            .downcast_ref::<BuildCommandRootObservationKey>()
            .is_some()
        {
            self.1
                .lock()
                .unwrap()
                .push(deps.map(ToString::to_string).collect());
        }
    }

    fn tracks_rich_activations(&self) -> bool {
        true
    }

    fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
        if key.downcast_ref::<BuildCommandRootKey>().is_none()
            && key
                .downcast_ref::<BuildCommandRootObservationKey>()
                .is_none()
            && key.downcast_ref::<RootModuleLoadingAnchorKey>().is_none()
            && key
                .downcast_ref::<RootModuleLoadingAnchorObservationKey>()
                .is_none()
            && key.downcast_ref::<RootPackageLoadKey>().is_none()
            && key
                .downcast_ref::<RootPackageLoadObservationKey>()
                .is_none()
            && key.downcast_ref::<RootRepositoryRouteKey>().is_none()
            && key
                .downcast_ref::<RootRepositoryRouteObservationKey>()
                .is_none()
            && key
                .downcast_ref::<HostRootRepositoryLoadRouteKey>()
                .is_none()
            && key
                .downcast_ref::<HostRootRepositoryLoadRouteObservationKey>()
                .is_none()
            && key.downcast_ref::<RepositoryPackageLoadKey>().is_none()
            && key
                .downcast_ref::<RepositoryPackageLoadObservationKey>()
                .is_none()
            && key.downcast_ref::<HostRepositorySourceFileKey>().is_none()
            && key
                .downcast_ref::<HostRepositorySourceFileObservationKey>()
                .is_none()
            && key.downcast_ref::<RequestRevisionKey>().is_none()
        {
            return;
        }
        self.0.lock().unwrap().push(ObservedBuildActivation {
            key: key.to_string(),
            kind: activation.kind(),
            batch: activation
                .evaluation_data()
                .and_then(slug_loading_v2::bzl_module::LoadingEventBatch::batch_from_evaluation_data)
                .map(Dupe::dupe),
        });
    }
}

async fn compute_observed_build_with_epoch(
    runtime: &WorkspaceRuntime,
    key: &BuildCommandRootObservationKey,
    epoch: PathObservationEpoch,
    tracker: Arc<ObservedBuildTracker>,
) -> ObservedBuildOutcome {
    let data = UserComputationData {
        activation_tracker: Some(tracker),
        cycle_detector: Some(bzl_load_cycle_detector()),
        ..Default::default()
    };
    let mut updater = runtime.dice.updater_with_data(data);
    updater
        .changed_to(vec![(PathObservationEpochKey, epoch)])
        .unwrap();
    let mut transaction = updater.commit().await;
    transaction.compute(key).await.unwrap()
}

fn assert_observed_epoch_uses_input_arcs(
    observed: &PathObservationEpoch,
    input: &PathObservationEpoch,
) {
    assert!(!observed.observations().is_empty());
    for (demand, result) in observed.observations() {
        assert!(
            Arc::ptr_eq(result, input.get(demand).unwrap()),
            "observation did not retain the injected Arc for {demand:?}"
        );
    }
}

#[derive(Clone)]
struct PointerDistinctObservedBuildRoot {
    root: BuildCommandRootObservationKey,
    conflicting_bytes: Option<PathObservationDemand>,
}

impl PointerDistinctObservedBuildRoot {
    fn exact(root: BuildCommandRootObservationKey) -> Self {
        Self {
            root,
            conflicting_bytes: None,
        }
    }

    fn conflicting(root: BuildCommandRootObservationKey, build_file: &Path) -> Self {
        Self {
            root,
            conflicting_bytes: Some(PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(build_file).unwrap(),
                PathObservationOperation::FileBytes,
            )),
        }
    }
}

#[async_trait]
impl NativeCommandRoot for PointerDistinctObservedBuildRoot {
    type Terminal = ObservedBuildCommandRoot;

    fn initializes_request_revision(&self) -> bool {
        self.root.initializes_request_revision()
    }

    fn source_certificate<'a>(
        &self,
        terminal: &'a Self::Terminal,
    ) -> Option<&'a SourceCertificate> {
        terminal.source_certificate()
    }

    fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        Some(terminal.observations())
    }

    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        self.root.observed_selection_association()
    }

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>
    {
        let outcome = NativeCommandRoot::compute(&self.root, transaction).await?;
        Ok(match outcome {
            slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
                slug_bzlmod_v2::SourcePreparationOutcome::Need(need)
            }
            slug_bzlmod_v2::SourcePreparationOutcome::Complete(mut terminal) => {
                if let Some(demand) = &self.conflicting_bytes {
                    assert!(matches!(
                        terminal.observations.get(demand).map(Arc::as_ref),
                        Some(PathObservationResult::FileBytes(PathOperationResult::Present(_)))
                    ));
                }
                terminal.observations = PathObservationEpoch::from_shared(
                    terminal.observations.observations().iter().map(|(demand, result)| {
                        let result = if self.conflicting_bytes.as_ref() == Some(demand) {
                            PathObservationResult::FileBytes(PathOperationResult::Missing)
                        } else {
                            result.as_ref().clone()
                        };
                        (demand.dupe(), Arc::new(result))
                    }),
                )
                .unwrap();
                rebind_build_result_certificate(&mut terminal.result, &terminal.observations);
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(terminal)
            }
        })
    }
}

fn rebind_build_result_certificate(
    result: &mut Arc<Result<BuildCommandEvaluation, BuildCommandError>>,
    observations: &PathObservationEpoch,
) {
    let Ok(evaluation) = result.as_ref() else {
        return;
    };
    let mut evaluation = evaluation.clone();
    let mut targets = evaluation.targets.iter().cloned().collect::<Vec<_>>();
    for target in &mut targets {
        if let Some(certificate) = &mut target.source_certificate {
            *certificate = SourceCertificate::from_epoch(
                PathObservationEpoch::from_shared(
                    certificate
                        .observations()
                        .observations()
                        .keys()
                        .map(|demand| (demand.dupe(), observations.get(demand).unwrap().dupe())),
                )
                .unwrap(),
            )
            .unwrap();
        }
    }
    evaluation.targets = targets.into();
    *result = Arc::new(Ok(evaluation));
}

#[test]
fn observed_terminal_validation_requires_complete_values_and_exact_arcs() {
    let workspace = tempfile::tempdir().unwrap();
    let runtime = test_runtime(workspace.path()).unwrap();
    let mut snapshot = accepted_native_snapshot(&runtime);
    let first = BuildRootEpoch::demand("/first", PathObservationOperation::Lstat);
    let second = BuildRootEpoch::demand("/second", PathObservationOperation::Lstat);
    let missing = PathObservationResult::Lstat(PathOperationResult::Missing);
    let observed = PathObservationEpoch::new([(first.dupe(), missing.clone())]).unwrap();
    snapshot.path_observations =
        PathObservationEpoch::from_shared([(first.dupe(), observed.get(&first).unwrap().dupe())])
            .unwrap();
    snapshot.selected = SelectedWorkspaceDemands::for_test([], [first.dupe()]);
    validate_observed_terminal(&observed, &snapshot).unwrap();
    let assert_mismatch = |observed: &PathObservationEpoch,
                           snapshot: &AcceptedNativeDemandSnapshot,
                           expected: ObservedTerminalMismatch| {
        let Err(NativeDemandSessionError::ObservedTerminal(actual)) =
            validate_observed_terminal(observed, snapshot)
        else {
            panic!("observed validation did not return a typed mismatch");
        };
        assert_eq!(actual, expected);
    };

    snapshot.path_observations =
        PathObservationEpoch::new([(first.dupe(), missing.clone())]).unwrap();
    assert_mismatch(&observed, &snapshot, ObservedTerminalMismatch::ResultArc);
    snapshot.path_observations = PathObservationEpoch::new([(
        first.dupe(),
        PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
            PathNodeKind::RegularFile,
            1,
            1,
            1,
            1,
            0o644,
        ))),
    )])
    .unwrap();
    let fresh_changed = snapshot.path_observations.dupe();
    assert_mismatch(&observed, &snapshot, ObservedTerminalMismatch::Value);
    snapshot.path_observations = PathObservationEpoch::new([(second.dupe(), missing)]).unwrap();
    snapshot.selected = SelectedWorkspaceDemands::for_test([], [second]);
    assert_mismatch(&observed, &snapshot, ObservedTerminalMismatch::Demand);
    snapshot.path_observations = PathObservationEpoch::empty();
    snapshot.selected = SelectedWorkspaceDemands::empty();
    assert_mismatch(&observed, &snapshot, ObservedTerminalMismatch::Length);

    let normalized = NormalizedAbsolutePath::new(workspace.path().canonicalize().unwrap()).unwrap();
    let request = local_native_request(&normalized, "dep+", ".");
    snapshot.selected = SelectedWorkspaceDemands::for_test([request.dupe()], []);
    assert_mismatch(
        &PathObservationEpoch::empty(),
        &snapshot,
        ObservedTerminalMismatch::RepositoryRequests,
    );
    snapshot.selected =
        SelectedWorkspaceDemands::for_test_with_validation([], request, first.dupe());
    assert_mismatch(
        &PathObservationEpoch::empty(),
        &snapshot,
        ObservedTerminalMismatch::RepositoryValidations,
    );
    let fresh_equal =
        PathObservationEpoch::new([(first.dupe(), observed.get(&first).unwrap().as_ref().clone())])
            .unwrap();
    let reconciled = preserve_equal_observation_arcs(&observed, &fresh_equal);
    assert!(Arc::ptr_eq(
        reconciled.get(&first).unwrap(),
        observed.get(&first).unwrap()
    ));
    let reconciled = preserve_equal_observation_arcs(&observed, &fresh_changed);
    assert!(Arc::ptr_eq(
        reconciled.get(&first).unwrap(),
        fresh_changed.get(&first).unwrap()
    ));
    let absent = preserve_equal_observation_arcs(&PathObservationEpoch::empty(), &fresh_changed);
    assert!(Arc::ptr_eq(
        absent.get(&first).unwrap(),
        fresh_changed.get(&first).unwrap()
    ));
}

#[test]
fn terminal_epoch_association_installs_terminal_arcs_and_preserves_unrelated_arcs() {
    let first = BuildRootEpoch::demand("/first", PathObservationOperation::Lstat);
    let second = BuildRootEpoch::demand("/second", PathObservationOperation::Lstat);
    let third = BuildRootEpoch::demand("/third", PathObservationOperation::Lstat);
    let missing = PathObservationResult::Lstat(PathOperationResult::Missing);
    let terminal = PathObservationEpoch::new([
        (first.dupe(), missing.clone()),
        (second.dupe(), missing.clone()),
    ])
    .unwrap();
    let command = PathObservationEpoch::new([
        (first.dupe(), missing.clone()),
        (third.dupe(), missing.clone()),
    ])
    .unwrap();
    let associated = associate_terminal_observation_epoch(&terminal, &command).unwrap();
    assert!(Arc::ptr_eq(
        associated.get(&first).unwrap(),
        terminal.get(&first).unwrap()
    ));
    assert!(Arc::ptr_eq(
        associated.get(&second).unwrap(),
        terminal.get(&second).unwrap()
    ));
    assert!(Arc::ptr_eq(
        associated.get(&third).unwrap(),
        command.get(&third).unwrap()
    ));
}

struct PublicSingletonFixture {
    _workspace: tempfile::TempDir,
    build_file: PathBuf,
    audit: Arc<ExternalQueryActivationAudit>,
    runtime: WorkspaceRuntime,
}

impl PublicSingletonFixture {
    fn new() -> Self {
        let workspace = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        fs::write(
            workspace.path().join("MODULE.bazel"),
            "print('MODULE_EVENT')\nmodule(name = 'publication')\n",
        )
        .unwrap();
        fs::create_dir(workspace.path().join("pkg")).unwrap();
        let build_file = workspace.path().join("pkg/BUILD.bazel");
        let audit = Arc::new(ExternalQueryActivationAudit::default());
        let runtime = test_runtime(workspace.path())
            .unwrap()
            .with_activation_audit(audit.dupe());
        let fixture = Self {
            _workspace: workspace,
            build_file,
            audit,
            runtime,
        };
        fixture.write_build("a");
        fixture
    }

    fn write_build(&self, name: &str) {
        fs::write(
            &self.build_file,
            format!("print('PACKAGE_EVENT')\nfilegroup(name = '{name}')\n"),
        )
        .unwrap();
    }

    fn run(
        &self,
        target: &str,
    ) -> Result<
        AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>>,
        BuildCommandError,
    > {
        self.runtime.build_command_with_bzlmod_inputs(
            &[TargetPattern::parse(target).unwrap()],
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[],
            root_setting_overlay(None),
        )
    }
}

#[test]
fn public_singleton_cold_terminal_events_and_observed_route() {
    let fixture = PublicSingletonFixture::new();
    let cold = fixture.run("//pkg:all").unwrap();
    let a = cold.terminal_for_test().dupe();
    assert!(a.as_ref().is_ok());
    assert_eq!(
        accepted_output_text(&cold),
        ["MODULE_EVENT", "PACKAGE_EVENT"]
    );
    assert!(
        accepted_native_snapshot(&fixture.runtime)
            .selected
            .repository_requests()
            .is_empty()
    );
    let after_cold = fixture.audit.build_root_counts();
    assert!(after_cold.0 > 0);
    assert_eq!(after_cold.1, 0);
}

#[test]
fn public_singleton_warm_reuses_epoch_without_event_replay() {
    let fixture = PublicSingletonFixture::new();
    fixture.run("//pkg:all").unwrap();
    let cold_epoch = accepted_native_snapshot(&fixture.runtime).path_observations;
    let warm = fixture.run("//pkg:all").unwrap();
    assert_eq!(accepted_output_text(&warm), Vec::<&str>::new());
    let warm_epoch = accepted_native_snapshot(&fixture.runtime).path_observations;
    assert!(
        cold_epoch
            .observations()
            .iter()
            .all(|(demand, result)| { Arc::ptr_eq(result, warm_epoch.get(demand).unwrap()) })
    );
}

#[test]
fn public_singleton_edit_delete_restore_lifecycle() {
    let fixture = PublicSingletonFixture::new();
    let a = fixture.run("//pkg:all").unwrap().terminal_for_test().dupe();
    fixture.write_build("b");
    let b = fixture.run("//pkg:all").unwrap();
    assert_ne!(a.as_ref(), b.terminal_for_test().as_ref());
    fs::remove_file(&fixture.build_file).unwrap();
    assert!(
        fixture
            .run("//pkg:all")
            .unwrap()
            .terminal_for_test()
            .as_ref()
            .is_err()
    );
    fixture.write_build("a");
    let restored = fixture.run("//pkg:all").unwrap();
    assert_eq!(a.as_ref(), restored.terminal_for_test().as_ref());
}

#[test]
fn public_singleton_legacy_route_isolation() {
    let fixture = PublicSingletonFixture::new();
    fixture.run("//pkg:all").unwrap();
    let before_legacy = fixture.audit.build_root_counts();
    let legacy = fixture.run("//pkg:a").unwrap();
    assert!(legacy.terminal_for_test().as_ref().is_ok());
    let after_legacy = fixture.audit.build_root_counts();
    assert_eq!(after_legacy.0, before_legacy.0);
    assert!(after_legacy.1 > before_legacy.1);
}

#[test]
fn terminal_epoch_replaces_equal_arcs_and_conflicts_abort_before_publication() {
    let workspace = tempfile::tempdir().unwrap();
    fs::write(
        workspace.path().join("MODULE.bazel"),
        "module(name = 'abort')\n",
    )
    .unwrap();
    fs::create_dir(workspace.path().join("pkg")).unwrap();
    fs::write(
        workspace.path().join("pkg/BUILD.bazel"),
        "filegroup(name = 'a')\n",
    )
    .unwrap();
    let runtime = test_runtime(workspace.path()).unwrap();
    let target = TargetPattern::parse("//pkg:all").unwrap();
    let accepted = runtime
        .build_command_with_bzlmod_inputs(
            std::slice::from_ref(&target),
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[],
            root_setting_overlay(None),
        )
        .unwrap();
    assert!(accepted.terminal_for_test().as_ref().is_ok());

    let host = runtime.process_host.default_configuration_inputs().unwrap();
    let configuration = SlugConfiguration::default_target(&host).unwrap();
    let key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new(runtime.workspace.clone()).unwrap(),
        std::slice::from_ref(&target),
        ConfigurationKey::from_slug(configuration),
    )
    .unwrap();
    let observed_key = BuildCommandRootObservationKey::new(key).unwrap();
    let driven = runtime
        .drive_command(
            NativeDemandRequestInputBundle::normalized_initial(),
            PointerDistinctObservedBuildRoot::exact(observed_key.clone()),
        )
        .unwrap();
    let snapshot = accepted_native_snapshot(&runtime);
    assert!(
        driven
            .accepted
            .terminal_for_test()
            .observations
            .observations()
            .iter()
            .all(|(demand, result)| Arc::ptr_eq(
                result,
                snapshot.path_observations.get(demand).unwrap()
            ))
    );
    let prior = snapshot;
    let error = runtime
        .drive_command(
            NativeDemandRequestInputBundle::normalized_initial(),
            PointerDistinctObservedBuildRoot::conflicting(
                observed_key,
                &workspace.path().join("pkg/BUILD.bazel"),
            ),
        )
        .unwrap_err();
    assert!(matches!(error, NativeDemandSessionError::PathEpoch(_)));
    assert_current_native_snapshot(&runtime, &prior);
}

#[test]
fn observed_build_identity_and_epoch_union_are_restricted_and_left_stable() {
    let accepted = singleton_package_all_key("//pkg:all");
    let observed = BuildCommandRootObservationKey::new(accepted.clone()).unwrap();
    assert_eq!(observed.to_string(), format!("observed-{accepted}"));

    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let configuration = build_test_configuration("target");
    for targets in [vec![], vec![TargetPattern::parse("//pkg:t").unwrap()]] {
        let legacy =
            BuildCommandRootKey::new(workspace.clone(), &targets, configuration.clone()).unwrap();
        assert!(BuildCommandRootObservationKey::new(legacy).is_none());
    }
    let multi = BuildCommandRootKey::new(
        workspace.clone(),
        &[
            TargetPattern::parse("//pkg:all").unwrap(),
            TargetPattern::parse("//other:all").unwrap(),
        ],
        configuration.clone(),
    )
    .unwrap();
    let observed_multi = BuildCommandRootObservationKey::new(multi.clone()).unwrap();
    assert_eq!(observed_multi.0, multi);
    assert!(observed_multi.initializes_request_revision());
    assert!(matches!(
        observed_multi.observed_selection_association(),
        ObservedSelectionAssociation::SelectedDependencySuperset
    ));
    let external = BuildCommandRootKey::new(
        workspace,
        &[TargetPattern::parse("@repo//pkg:t").unwrap()],
        configuration,
    )
    .unwrap();
    assert_eq!(
        BuildCommandRootObservationKey::new(external.clone())
            .unwrap()
            .0,
        external
    );

    let demand = BuildRootEpoch::demand("/same", PathObservationOperation::Lstat);
    let result = PathObservationResult::Lstat(PathOperationResult::Missing);
    let left = PathObservationEpoch::new([(demand.dupe(), result.clone())]).unwrap();
    let duplicate = PathObservationEpoch::new([(demand.dupe(), result)]).unwrap();
    let first = left.get(&demand).unwrap().dupe();
    let compute_error =
        external_build_compute_error(BuildAnalysisMode::Observed, "source compute", left.dupe())
            .unwrap();
    let PreparationOutcome::Complete(Ok((Err(error), prefix))) = compute_error else {
        panic!("observed child compute error lost its semantic prefix");
    };
    assert!(matches!(
        error.kind,
        BuildCommandErrorKind::Infrastructure(_)
    ));
    assert_eq!(prefix, left);
    let merged = union_build_observations(&left, &duplicate).unwrap();
    assert!(Arc::ptr_eq(merged.get(&demand).unwrap(), &first));
    let conflicting = PathObservationEpoch::new([(
        demand.dupe(),
        PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
            PathNodeKind::RegularFile,
            1,
            1,
            1,
            1,
            0o644,
        ))),
    )])
    .unwrap();
    assert!(union_build_observations(&merged, &conflicting).is_err());
}

#[test]
fn observed_multi_reducer_and_selected_superset_preserve_total_order_and_arcs() {
    let first = BuildRootEpoch::demand("/first", PathObservationOperation::FileBytes);
    let second = BuildRootEpoch::demand("/second", PathObservationOperation::FileBytes);
    let first_result = Arc::new(PathObservationResult::FileBytes(
        PathOperationResult::Present(Arc::from(&b"first"[..])),
    ));
    let second_result = Arc::new(PathObservationResult::FileBytes(
        PathOperationResult::Present(Arc::from(&b"second"[..])),
    ));
    let certified_error = |demand: PathObservationDemand, result: Arc<PathObservationResult>| {
        observed_multi_branch_complete(
            Err(BuildCommandError::new(BuildCommandErrorKind::RootSource {
                observation: result.as_ref().clone(),
                source_certificate: Some(Box::new(SourceCertificate::new(demand, result))),
            })),
            PathObservationEpoch::empty(),
        )
    };
    let branches = vec![
        certified_error(first.dupe(), first_result.dupe()),
        certified_error(second.dupe(), second_result.dupe()),
    ];
    let PreparationOutcome::Complete(Ok((Err(selected), epoch, Some(certificate)))) =
        finish_observed_multi_build_branches(PathObservationEpoch::empty(), branches)
    else {
        panic!("two Complete semantic branches did not retain a certificate");
    };
    assert!(matches!(
        selected.kind,
        BuildCommandErrorKind::RootSource { ref observation, .. }
            if observation == first_result.as_ref()
    ));
    for (demand, result) in [(&first, &first_result), (&second, &second_result)] {
        assert!(Arc::ptr_eq(epoch.get(demand).unwrap(), result));
        assert!(Arc::ptr_eq(
            certificate.observations().get(demand).unwrap(),
            result
        ));
    }

    let need = build_test_need("/workspace/need");
    assert!(matches!(
        finish_observed_multi_build_branches(
            PathObservationEpoch::empty(),
            vec![
                certified_error(first.dupe(), first_result.dupe()),
                PreparationOutcome::Need(need),
            ],
        ),
        PreparationOutcome::Need(_)
    ));
    let conflicting = Arc::new(PathObservationResult::FileBytes(
        PathOperationResult::Missing,
    ));
    assert!(matches!(
        finish_observed_multi_build_branches(
            PathObservationEpoch::from_shared([(first.dupe(), first_result.dupe(),)]).unwrap(),
            vec![
                PreparationOutcome::Need(build_test_need("/workspace/need")),
                certified_error(first.dupe(), conflicting),
            ],
        ),
        PreparationOutcome::Complete(Err(_))
    ));
    let incompatible_a = slug_bzlmod_v2::SourcePreparationNeeds::root_module_bootstrap(
        slug_bzlmod_v2::RootModuleBootstrapRequest {
            workspace: NormalizedAbsolutePath::new("/workspace").unwrap(),
        },
    );
    let incompatible_b = slug_bzlmod_v2::SourcePreparationNeeds::root_module_bootstrap(
        slug_bzlmod_v2::RootModuleBootstrapRequest {
            workspace: NormalizedAbsolutePath::new("/other").unwrap(),
        },
    );
    assert!(matches!(
        finish_observed_multi_build_branches(
            PathObservationEpoch::empty(),
            vec![
                PreparationOutcome::Need(incompatible_a),
                PreparationOutcome::Need(incompatible_b),
            ],
        ),
        PreparationOutcome::Complete(Ok((
            Err(BuildCommandError {
                kind: BuildCommandErrorKind::Infrastructure(_),
            }),
            _,
            None
        )))
    ));

    let workspace = tempfile::tempdir().unwrap();
    let runtime = test_runtime(workspace.path()).unwrap();
    let mut snapshot = accepted_native_snapshot(&runtime);
    snapshot.path_observations = PathObservationEpoch::from_shared([
        (first.dupe(), first_result.dupe()),
        (second.dupe(), second_result.dupe()),
    ])
    .unwrap();
    snapshot.selected = SelectedWorkspaceDemands::for_test([], [first.dupe(), second.dupe()]);
    let terminal =
        PathObservationEpoch::from_shared([(first.dupe(), first_result.dupe())]).unwrap();
    validate_observed_terminal_with_association(
        &terminal,
        &snapshot,
        ObservedSelectionAssociation::SelectedDependencySuperset,
    )
    .unwrap();
    let fresh = PathObservationEpoch::new([(first.dupe(), first_result.as_ref().clone())]).unwrap();
    assert!(matches!(
        validate_observed_terminal_with_association(
            &fresh,
            &snapshot,
            ObservedSelectionAssociation::SelectedDependencySuperset,
        ),
        Err(NativeDemandSessionError::ObservedTerminal(
            ObservedTerminalMismatch::ResultArc
        ))
    ));
    let request = local_native_request(
        &NormalizedAbsolutePath::new(workspace.path().canonicalize().unwrap()).unwrap(),
        "dep+",
        ".",
    );
    snapshot.selected = SelectedWorkspaceDemands::for_test([request.dupe()], [first.dupe()]);
    validate_observed_terminal_with_association(
        &terminal,
        &snapshot,
        ObservedSelectionAssociation::SelectedDependencySuperset,
    )
    .unwrap();
    assert!(matches!(
        validate_observed_terminal_with_association(
            &terminal,
            &snapshot,
            ObservedSelectionAssociation::StrictPathOnly,
        ),
        Err(NativeDemandSessionError::ObservedTerminal(
            ObservedTerminalMismatch::RepositoryRequests
        ))
    ));
    assert!(matches!(
        validate_observed_terminal_with_association(
            &terminal,
            &snapshot,
            ObservedSelectionAssociation::ClosureRepositories,
        ),
        Err(NativeDemandSessionError::ObservedTerminal(
            ObservedTerminalMismatch::Length
        ))
    ));
    snapshot.selected =
        SelectedWorkspaceDemands::for_test_with_validation([], request, first.dupe());
    validate_observed_terminal_with_association(
        &terminal,
        &snapshot,
        ObservedSelectionAssociation::SelectedDependencySuperset,
    )
    .unwrap();
    assert!(matches!(
        validate_observed_terminal_with_association(
            &terminal,
            &snapshot,
            ObservedSelectionAssociation::StrictPathOnly,
        ),
        Err(NativeDemandSessionError::ObservedTerminal(
            ObservedTerminalMismatch::RepositoryValidations
        ))
    ));
    snapshot.selected = SelectedWorkspaceDemands::for_test([], [first.dupe(), second.dupe()]);
    let extra = BuildRootEpoch::demand("/extra", PathObservationOperation::Lstat);
    assert!(matches!(
        validate_observed_terminal_with_association(
            &PathObservationEpoch::new([
                (first, first_result.as_ref().clone()),
                (
                    extra,
                    PathObservationResult::Lstat(PathOperationResult::Missing),
                ),
            ])
            .unwrap(),
            &snapshot,
            ObservedSelectionAssociation::SelectedDependencySuperset,
        ),
        Err(NativeDemandSessionError::ObservedTerminal(
            ObservedTerminalMismatch::Demand
        ))
    ));
}

struct PublicMultiFixture {
    _stable_parent: tempfile::TempDir,
    workspace: tempfile::TempDir,
    good_defs: &'static str,
    audit: Arc<ExternalQueryActivationAudit>,
    command_policy: BzlmodCommandPolicyKey,
    runtime: WorkspaceRuntime,
    targets: [TargetPattern; 3],
}

impl PublicMultiFixture {
    fn new() -> Self {
        let stable_parent = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir_in(stable_parent.path()).unwrap();
        external_source_fixture::write(workspace.path());
        let prerequisites = fs::read_to_string(workspace.path().join("MODULE.bazel"))
            .unwrap()
            .lines()
            .filter(|line| {
                !line.starts_with("module(") && !line.starts_with("register_execution_platforms(")
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(
            workspace.path().join("MODULE.bazel"),
            format!("print('MODULE')\nmodule(name = 'multi')\n{prerequisites}\n"),
        )
        .unwrap();
        let good_defs = "print('BZL')\ndef _leaf(ctx):\n    print('LEAF_ANALYSIS')\n    return [DefaultInfo(files = depset([]))]\nleaf = rule(implementation = _leaf)\ndef _impl(ctx):\n    print('ANALYSIS')\n    return [DefaultInfo(files = depset([]))]\nprobe = rule(implementation = _impl, attrs = {'dep': attr.label()})\n";
        fs::write(workspace.path().join("defs.bzl"), good_defs).unwrap();
        fs::write(
            workspace.path().join("BUILD.bazel"),
            "print('BUILD')\nload('//:defs.bzl', 'probe')\nexports_files(['one.txt', 'two.txt'])\nprobe(name = 'rule', dep = '//dep:leaf')\n",
        )
        .unwrap();
        fs::create_dir(workspace.path().join("dep")).unwrap();
        fs::write(
            workspace.path().join("dep/BUILD.bazel"),
            "load('//:defs.bzl', 'leaf')\nleaf(name = 'leaf')\n",
        )
        .unwrap();
        fs::write(workspace.path().join("one.txt"), b"one").unwrap();
        fs::write(workspace.path().join("two.txt"), b"two").unwrap();
        let audit = Arc::new(ExternalQueryActivationAudit::default());
        let command_policy = configured_test_command_policy(workspace.path());
        let runtime = test_runtime(workspace.path())
            .unwrap()
            .with_activation_audit(audit.dupe());
        let targets = [
            TargetPattern::parse("//:one.txt").unwrap(),
            TargetPattern::parse("//:rule").unwrap(),
            TargetPattern::parse("//:two.txt").unwrap(),
        ];
        Self {
            _stable_parent: stable_parent,
            workspace,
            good_defs,
            audit,
            command_policy,
            runtime,
            targets,
        }
    }

    fn run(
        &self,
    ) -> Result<
        AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>>,
        BuildCommandError,
    > {
        self.runtime.build_command_with_bzlmod_inputs(
            &self.targets,
            self.command_policy.clone(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[],
            root_setting_overlay(None),
        )
    }
}

#[test]
fn public_multi_cold_aggregates_targets_and_repository_inputs() {
    let fixture = PublicMultiFixture::new();
    let cold = fixture.run().unwrap();
    assert_eq!(
        accepted_output_text(&cold),
        ["MODULE", "BZL", "BUILD", "LEAF_ANALYSIS", "ANALYSIS"]
    );
    let public = cold.terminal_for_test().as_ref().as_ref().unwrap();
    assert_eq!(
        public
            .targets
            .iter()
            .map(|target| target.pattern.as_ref())
            .collect::<Vec<_>>(),
        ["//:one.txt", "//:rule", "//:two.txt"]
    );
    assert!(public.targets[0].source_certificate.is_none());
    assert!(public.targets[1].analysis.is_some());
    assert!(public.targets[2].source_certificate.is_none());
    let snapshot = accepted_native_snapshot(&fixture.runtime);
    assert_eq!(
        snapshot
            .selected
            .repository_requests()
            .iter()
            .map(|request| request.id.canonical_repo.to_string())
            .collect::<Vec<_>>(),
        [
            "@@abseil-cpp+",
            "@@apple_support+",
            "@@bazel_features+",
            "@@buildozer+",
            "@@platforms",
            "@@platforms+",
            "@@protobuf+",
            "@@rules_apple+",
            "@@rules_cc+",
            "@@rules_java+",
            "@@rules_license+",
            "@@rules_python+",
            "@@rules_shell+",
            "@@rules_swift+",
            "@@zlib+",
        ]
    );
    assert_eq!(snapshot.selected.repository_validations().len(), 14);
}

#[test]
fn public_multi_observed_superset_certificate_and_dependency_order() {
    let fixture = PublicMultiFixture::new();
    let checkpoint = fixture.audit.checkpoint();
    let cold = fixture.run().unwrap();
    let public = cold.terminal_for_test().as_ref().as_ref().unwrap();
    let snapshot = accepted_native_snapshot(&fixture.runtime);
    let host = fixture
        .runtime
        .process_host
        .default_configuration_inputs()
        .unwrap();
    let root = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new(fixture.runtime.workspace.clone()).unwrap(),
        &fixture.targets,
        ConfigurationKey::from_slug(SlugConfiguration::default_target(&host).unwrap()),
    )
    .unwrap();
    let observed_key = BuildCommandRootObservationKey::new(root.clone()).unwrap();
    let tracker = Arc::new(ObservedBuildTracker::default());
    let observed = fixture
        .runtime
        .runtime
        .block_on(compute_observed_build_with_epoch(
            &fixture.runtime,
            &observed_key,
            snapshot.path_observations.dupe(),
            tracker.dupe(),
        ));
    let observed = complete_observed_build(&observed);
    assert_eq!(observed.result().as_ref().as_ref().unwrap(), public);
    assert!(
        observed.observations().observations().len()
            < snapshot.path_observations.observations().len()
    );
    validate_observed_terminal_with_association(
        observed.observations(),
        &snapshot,
        ObservedSelectionAssociation::SelectedDependencySuperset,
    )
    .unwrap();
    assert!(matches!(
        observed_key.terminal_demand_association(observed),
        TerminalDemandAssociation::ClosureOnly
    ));
    let certificate = observed.source_certificate().unwrap();
    for source in ["one.txt", "two.txt"] {
        assert!(
            certificate
                .observations()
                .observations()
                .iter()
                .any(|(demand, result)| demand.path().as_path().ends_with(source)
                    && Arc::ptr_eq(result, snapshot.path_observations.get(demand).unwrap()))
        );
    }
    assert!(
        certificate
            .observations()
            .observations()
            .iter()
            .all(|(demand, result)| Arc::ptr_eq(
                result,
                observed.observations().get(demand).unwrap()
            ))
    );
    let dependencies = tracker.take_root_dependencies().pop().unwrap();
    let revision = dependencies
        .iter()
        .position(|dependency| dependency.starts_with("root-host-request-revision:"))
        .unwrap();
    assert!(
        dependencies
            .iter()
            .enumerate()
            .filter(|(_, dependency)| {
                dependency.starts_with("observed-host-repository-source-file:")
            })
            .all(|(position, _)| revision < position)
    );
    let (observed_roots, neutral_roots, legacy_roots) = fixture.audit.exact_build_root_counts();
    assert!(observed_roots > 0);
    assert_eq!((neutral_roots, legacy_roots), (0, 0));
    fixture.audit.assert_phase_clean(checkpoint, 0);
}

#[test]
fn public_multi_source_edit_restore_without_event_replay() {
    let fixture = PublicMultiFixture::new();
    fixture.run().unwrap();
    assert!(accepted_output_text(&fixture.run().unwrap()).is_empty());
    let host = fixture
        .runtime
        .process_host
        .default_configuration_inputs()
        .unwrap();
    let root = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new(fixture.runtime.workspace.clone()).unwrap(),
        &fixture.targets,
        ConfigurationKey::from_slug(SlugConfiguration::default_target(&host).unwrap()),
    )
    .unwrap();
    let observed_key = BuildCommandRootObservationKey::new(root).unwrap();
    fs::write(fixture.workspace.path().join("one.txt"), b"ONE").unwrap();
    assert!(accepted_output_text(&fixture.run().unwrap()).is_empty());
    let edited_snapshot = accepted_native_snapshot(&fixture.runtime);
    let edited_outcome = fixture
        .runtime
        .runtime
        .block_on(compute_observed_build_with_epoch(
            &fixture.runtime,
            &observed_key,
            edited_snapshot.path_observations.dupe(),
            Arc::new(ObservedBuildTracker::default()),
        ));
    let edited = complete_observed_build(&edited_outcome);
    assert!(
        edited
            .source_certificate()
            .unwrap()
            .observations()
            .observations()
            .iter()
            .any(|(demand, result)| {
                demand.path().as_path().ends_with("one.txt")
                    && matches!(
                        result.as_ref(),
                        PathObservationResult::FileBytes(PathOperationResult::Present(bytes))
                            if bytes.as_ref() == b"ONE"
                    )
                    && Arc::ptr_eq(
                        result,
                        edited_snapshot.path_observations.get(demand).unwrap(),
                    )
            })
    );
    fs::write(fixture.workspace.path().join("one.txt"), b"one").unwrap();
    assert!(accepted_output_text(&fixture.run().unwrap()).is_empty());
}

#[test]
fn public_multi_analysis_failure_is_atomic_and_recovers() {
    let fixture = PublicMultiFixture::new();
    let broken_defs = fixture.good_defs.replace(
        "    print('ANALYSIS')\n    return [DefaultInfo(files = depset([]))]",
        "    fail('BROKEN_ANALYSIS')",
    );
    fs::write(fixture.workspace.path().join("defs.bzl"), &broken_defs).unwrap();
    let failure_audit = Arc::new(ExternalQueryActivationAudit::default());
    let failure_runtime = test_runtime(fixture.workspace.path())
        .unwrap()
        .with_activation_audit(failure_audit.dupe());
    let failure_run = || {
        failure_runtime.build_command_with_bzlmod_inputs(
            &fixture.targets,
            fixture.command_policy.clone(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[],
            root_setting_overlay(None),
        )
    };
    let failed = failure_run().unwrap();
    let failed_text = accepted_output_text(&failed);
    assert!(failed_text.is_empty());
    let failed_terminal = failed.terminal_for_test();
    let failed_error = failed_terminal.as_ref().as_ref().unwrap_err();
    assert!(matches!(
        &failed_error.kind,
        BuildCommandErrorKind::Analysis(_)
    ));
    let failed_snapshot = accepted_native_snapshot(&failure_runtime);
    assert!(failed_snapshot.selected.repository_requests().is_empty());
    assert!(failed_snapshot.selected.repository_validations().is_empty());
    let (observed_roots, neutral_roots, legacy_roots) = failure_audit.exact_build_root_counts();
    assert!(observed_roots > 0);
    assert_eq!((neutral_roots, legacy_roots), (0, 0));
    fs::write(fixture.workspace.path().join("defs.bzl"), fixture.good_defs).unwrap();
    let recovery_runtime = test_runtime(fixture.workspace.path()).unwrap();
    let recovered = recovery_runtime
        .build_command_with_bzlmod_inputs(
            &fixture.targets,
            fixture.command_policy,
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[],
            root_setting_overlay(None),
        )
        .unwrap();
    assert!(recovered.terminal_for_test().as_ref().is_ok());
}

#[tokio::test]
async fn observed_build_matches_legacy_arcs_events_and_isolates_key_families() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(ObservedBuildTracker::default());
    let mut user_data = UserComputationData {
        activation_tracker: Some(tracker.dupe()),
        ..Default::default()
    };
    user_data.data.set(CaptureEvaluationEvents);
    let mut builder = BuildRootEpoch::base(1);
    builder.package("pkg", "print('PACKAGE')\nfilegroup(name = 'target')\n", 1);
    let epoch = builder.build();
    let legacy_key = singleton_package_all_key("//pkg:all");
    let observed_key = BuildCommandRootObservationKey::new(legacy_key.clone()).unwrap();
    let mut observed_transaction =
        build_root_transaction_with_data(&dice, epoch.dupe(), user_data).await;
    let observed_outcome = observed_transaction.compute(&observed_key).await.unwrap();
    let observed = complete_observed_build(&observed_outcome);
    let evaluation = observed.result().as_ref().as_ref().unwrap();
    assert_eq!(evaluation.loaded_package_count(), 1);
    assert_eq!(evaluation.analyzed_target_count(), 0);
    assert_eq!(evaluation.declared_action_count(), 0);
    assert_eq!(evaluation.targets[0].pattern.as_ref(), "//pkg:all");
    assert!(evaluation.action_closure.is_empty());
    assert_observed_epoch_uses_input_arcs(observed.observations(), &epoch);
    assert!(BuildCommandRootObservationKey::validity(&observed_outcome));
    assert!(BuildCommandRootObservationKey::equality(
        &observed_outcome,
        &observed_outcome
    ));

    let activations = tracker.take();
    assert!(activations.iter().any(|entry| {
        entry.key.starts_with("observed-build-command-root:")
            && entry.kind == dice::ActivationKind::Evaluated
            && entry.batch.is_none()
    }));
    assert!(activations.iter().any(|entry| {
        entry.key.starts_with("observed-host-package-load:")
            && entry.batch.as_ref().is_some_and(|batch| {
                batch.events().iter().any(|event| {
                    matches!(
                        event,
                        EvaluationEvent::StarlarkPrint { text, .. } if text == "PACKAGE"
                    )
                })
            })
    }));
    assert!(
        activations
            .iter()
            .all(|entry| !entry.key.starts_with("build-command-root:")
                && !entry.key.starts_with("root-module-loading-anchor:")
                && !entry.key.starts_with("host-package-load:"))
    );

    let legacy_data = UserComputationData {
        activation_tracker: Some(tracker.dupe()),
        ..Default::default()
    };
    let mut legacy = build_root_transaction_with_data(&dice, epoch, legacy_data).await;
    let legacy_outcome = legacy.compute(&legacy_key).await.unwrap();
    let slug_bzlmod_v2::SourcePreparationOutcome::Complete(legacy_result) = legacy_outcome else {
        panic!("legacy singleton package-all returned Need");
    };
    assert_eq!(observed.result().as_ref(), legacy_result.as_ref());
    let activations = tracker.take();
    assert!(
        activations
            .iter()
            .any(|entry| entry.key.starts_with("build-command-root:"))
    );
    assert!(activations.iter().all(|entry| {
        !entry.key.starts_with("observed-build-command-root:")
            && !entry
                .key
                .starts_with("observed-root-module-loading-anchor:")
            && !entry.key.starts_with("observed-host-package-load:")
    }));
    assert!(
        tracker
            .take_root_dependencies()
            .last()
            .unwrap()
            .iter()
            .all(
                |dependency| !dependency.starts_with("root-host-request-revision:")
                    && !dependency.starts_with("observed-host-repository-source-file:")
            )
    );
}

#[tokio::test]
async fn observed_build_terminal_polarity_keeps_only_complete_semantic_prefixes() {
    let key = BuildCommandRootObservationKey::new(singleton_package_all_key("//pkg:all")).unwrap();

    let need_dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let mut need = build_root_transaction(&need_dice, BuildRootEpoch::base(2).build()).await;
    let need = need.compute(&key).await.unwrap();
    assert!(matches!(
        need,
        slug_bzlmod_v2::SourcePreparationOutcome::Need(_)
    ));
    assert!(!BuildCommandRootObservationKey::validity(&need));
    assert!(!BuildCommandRootObservationKey::equality(&need, &need));

    let anchor_dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let mut anchor_epoch = BuildRootEpoch::base(3);
    anchor_epoch.file("/workspace/MODULE.bazel", "this is invalid (", 3);
    anchor_epoch.package("pkg", "filegroup(name = 'target')\n", 3);
    let anchor_epoch = anchor_epoch.build();
    let mut anchor = build_root_transaction(&anchor_dice, anchor_epoch.dupe()).await;
    let anchor = anchor.compute(&key).await.unwrap();
    let anchor = complete_observed_build(&anchor);
    assert!(matches!(
        anchor.result().as_ref(),
        Err(BuildCommandError {
            kind: BuildCommandErrorKind::RootAnchor(_),
        })
    ));
    assert_observed_epoch_uses_input_arcs(anchor.observations(), &anchor_epoch);
    assert!(
        anchor
            .observations()
            .observations()
            .iter()
            .all(|(demand, _)| !demand.path().as_path().starts_with("/workspace/pkg"))
    );

    let package_dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let mut package_epoch = BuildRootEpoch::base(4);
    package_epoch.deleted_package("pkg", 4);
    let package_epoch = package_epoch.build();
    let mut package = build_root_transaction(&package_dice, package_epoch.dupe()).await;
    let package = package.compute(&key).await.unwrap();
    let package = complete_observed_build(&package);
    assert!(matches!(
        package.result().as_ref(),
        Err(BuildCommandError {
            kind: BuildCommandErrorKind::Package(_),
        })
    ));
    assert_observed_epoch_uses_input_arcs(package.observations(), &package_epoch);
    assert!(
        package
            .observations()
            .observations()
            .iter()
            .any(|(demand, _)| demand.path().as_path().starts_with("/workspace/pkg"))
    );

    let outer_dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let outer_error = PathObservationEpoch::from_shared([(
        BuildRootEpoch::demand("/mismatch", PathObservationOperation::Lstat),
        Arc::new(PathObservationResult::FileBytes(
            PathOperationResult::Missing,
        )),
    )])
    .unwrap_err()
    .into();
    let mut outer_data = UserComputationData::default();
    outer_data
        .data
        .set(ForceBuildCommandRootObservationOuter(outer_error));
    let mut outer_epoch = BuildRootEpoch::base(5);
    outer_epoch.package("pkg", "filegroup(name = 'target')\n", 5);
    let mut outer =
        build_root_transaction_with_data(&outer_dice, outer_epoch.build(), outer_data).await;
    let outer = NativeCommandRoot::compute(&key, &mut outer)
        .await
        .unwrap_err();
    assert!(matches!(outer, NativeDemandSessionError::Computation(_)));
}

#[tokio::test]
async fn observed_build_replays_lifecycle_and_cancellation_without_parent_publication() {
    let key = BuildCommandRootObservationKey::new(singleton_package_all_key("//pkg:all")).unwrap();
    let epoch = |variant: i64, target: Option<&str>| {
        let mut epoch = BuildRootEpoch::base(variant);
        match target {
            Some(target) => {
                epoch.package("pkg", &format!("filegroup(name = '{target}')\n"), variant)
            }
            None => epoch.deleted_package("pkg", variant),
        }
        epoch.build()
    };
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let mut missing = build_root_transaction(&dice, epoch(10, None)).await;
    let missing = missing.compute(&key).await.unwrap();
    assert!(complete_observed_build(&missing).result().is_err());
    let mut created = build_root_transaction(&dice, epoch(11, Some("v1"))).await;
    let created = created.compute(&key).await.unwrap();
    let mut warm = build_root_transaction(&dice, epoch(11, Some("v1"))).await;
    let warm = warm.compute(&key).await.unwrap();
    assert!(BuildCommandRootObservationKey::equality(&created, &warm));
    assert!(Arc::ptr_eq(
        complete_observed_build(&created).result(),
        complete_observed_build(&warm).result()
    ));
    let mut edited = build_root_transaction(&dice, epoch(12, Some("v2"))).await;
    let edited = edited.compute(&key).await.unwrap();
    assert!(!BuildCommandRootObservationKey::equality(&created, &edited));
    let mut deleted = build_root_transaction(&dice, epoch(13, None)).await;
    assert!(
        complete_observed_build(&deleted.compute(&key).await.unwrap())
            .result()
            .is_err()
    );
    let mut restored = build_root_transaction(&dice, epoch(11, Some("v1"))).await;
    let restored = restored.compute(&key).await.unwrap();
    assert!(BuildCommandRootObservationKey::equality(
        &created, &restored
    ));

    let cancelled_dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(ObservedBuildTracker::default());
    let mut data = UserComputationData {
        activation_tracker: Some(tracker.dupe()),
        ..Default::default()
    };
    data.data.set(CaptureEvaluationEvents);
    let complete_epoch = epoch(20, Some("target"));
    let mut cancelled =
        build_root_transaction_with_data(&cancelled_dice, complete_epoch.dupe(), data).await;
    let mut future = Box::pin(cancelled.compute(&key));
    std::future::poll_fn(|context| {
        assert!(Future::poll(future.as_mut(), context).is_pending());
        Poll::Ready(())
    })
    .await;
    drop(future);
    assert!(
        tracker
            .take()
            .iter()
            .all(|entry| { !entry.key.starts_with("observed-build-command-root:") })
    );
    drop(cancelled);

    let mut recovery = build_root_transaction(&cancelled_dice, complete_epoch).await;
    let recovered = recovery.compute(&key).await.unwrap();
    assert!(complete_observed_build(&recovered).result().is_ok());
}

#[test]
fn build_branch_collection_has_total_infrastructure_need_and_error_precedence() {
    let first = build_test_error("//first:missing");
    let second = build_test_error("//second:missing");
    let complete_error = |error| {
        BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(
            error,
        )))
    };

    let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(selected)) =
        collect_build_branches(vec![
            complete_error(first.clone()),
            complete_error(second.clone()),
        ])
        .unwrap()
    else {
        panic!("Complete errors did not remain terminal");
    };
    assert_eq!(selected, first);
    let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(selected)) =
        collect_build_branches(vec![
            complete_error(second.clone()),
            complete_error(first.clone()),
        ])
        .unwrap()
    else {
        panic!("reversed Complete errors did not remain terminal");
    };
    assert_eq!(selected, second);

    let need_a = build_test_need("/workspace/a");
    let need_b = build_test_need("/workspace/b");
    let slug_bzlmod_v2::SourcePreparationOutcome::Need(combined) = collect_build_branches(vec![
        complete_error(first),
        BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Need(need_a)),
        BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Need(need_b)),
    ])
    .unwrap() else {
        panic!("reached Needs did not dominate a Complete error");
    };
    let paths = combined.path_observations().unwrap().demands();
    assert_eq!(paths.len(), 2);

    let infrastructure = external_build_compute_error(
        BuildAnalysisMode::Legacy,
        "cancelled",
        PathObservationEpoch::empty(),
    )
    .unwrap_err();
    assert_eq!(
        collect_build_branches(vec![
            BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Need(
                build_test_need("/workspace/need"),
            )),
            BuildBranchResult::Infrastructure(infrastructure.clone()),
        ])
        .unwrap_err(),
        infrastructure
    );

    let conflicting_a = slug_bzlmod_v2::SourcePreparationNeeds::root_module_bootstrap(
        slug_bzlmod_v2::RootModuleBootstrapRequest {
            workspace: NormalizedAbsolutePath::new("/workspace").unwrap(),
        },
    );
    let conflicting_b = slug_bzlmod_v2::SourcePreparationNeeds::root_module_bootstrap(
        slug_bzlmod_v2::RootModuleBootstrapRequest {
            workspace: NormalizedAbsolutePath::new("/other").unwrap(),
        },
    );
    assert!(
        collect_build_branches(vec![
            BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Need(
                conflicting_a,
            )),
            BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Need(
                conflicting_b,
            )),
        ])
        .is_err()
    );
}

fn neutral_key(pattern: &str) -> Option<SingletonRootSingleBuildCommandKey> {
    SingletonRootSingleBuildCommandKey::new(
        BuildCommandRootKey::new(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            &[TargetPattern::parse(pattern).unwrap()],
            build_test_configuration("neutral"),
        )
        .unwrap(),
    )
}

fn complete_neutral(
    outcome: &SingletonRootSingleDriverOutcome,
) -> &SingletonRootSingleBuildCommandTerminal {
    let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(terminal)) = outcome else {
        panic!("neutral build root did not complete: {outcome:?}");
    };
    terminal
}

#[test]
fn neutral_identity_and_source_carrier_are_complete_only_and_exact() {
    let key = neutral_key("//pkg:source.txt").unwrap();
    assert!(key.to_string().starts_with("neutral-build-command-root:"));
    assert!(neutral_key("//pkg:all").is_none());
    assert!(neutral_key("@repo//pkg:source.txt").is_none());
    let multi = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        &[
            TargetPattern::parse("//pkg:one").unwrap(),
            TargetPattern::parse("//pkg:two").unwrap(),
        ],
        build_test_configuration("neutral"),
    )
    .unwrap();
    assert!(SingletonRootSingleBuildCommandKey::new(multi).is_none());

    let demand = BuildRootEpoch::demand(
        "/workspace/pkg/source.txt",
        PathObservationOperation::FileBytes,
    );
    let result = Arc::new(PathObservationResult::FileBytes(
        PathOperationResult::Present(Arc::from(&b"source"[..])),
    ));
    let inputs = PathObservationEpoch::new([(demand.dupe(), result.as_ref().clone())]).unwrap();
    assert!(!Arc::ptr_eq(inputs.get(&demand).unwrap(), &result));
    let semantic = BuildCommandError::new(BuildCommandErrorKind::RootSource {
        observation: result.as_ref().clone(),
        source_certificate: Some(Box::new(SourceCertificate::new(
            demand.dupe(),
            result.dupe(),
        ))),
    });
    let completed = singleton_root_single_complete(Err(semantic), &inputs);
    let terminal = complete_neutral(&completed);
    let observations = terminal.observations.as_ref().unwrap();
    assert!(Arc::ptr_eq(observations.get(&demand).unwrap(), &result));
    assert!(Arc::ptr_eq(
        terminal.source_certificate().unwrap().observation(),
        &result
    ));
    assert!(
        SingletonRootSingleBuildCommandKey::validity(&completed)
            && SingletonRootSingleBuildCommandKey::equality(&completed, &completed)
    );

    let semantic_only = singleton_root_single_complete(
        Err(BuildCommandError::new(BuildCommandErrorKind::Analysis(
            AnalysisError::message("semantic"),
        ))),
        &inputs,
    );
    assert!(complete_neutral(&semantic_only).observations.is_none());

    let need: SingletonRootSingleDriverOutcome =
        slug_bzlmod_v2::SourcePreparationOutcome::Need(build_test_need("/workspace/pkg"));
    assert!(!SingletonRootSingleBuildCommandKey::validity(&need));
    assert!(!SingletonRootSingleBuildCommandKey::equality(&need, &need));

    let conflicting = Arc::new(PathObservationResult::FileBytes(
        PathOperationResult::Missing,
    ));
    let conflict = singleton_root_single_complete(
        Err(BuildCommandError::new(BuildCommandErrorKind::RootSource {
            observation: conflicting.as_ref().clone(),
            source_certificate: Some(Box::new(SourceCertificate::new(demand, conflicting))),
        })),
        &inputs,
    );
    assert!(matches!(
        conflict,
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(_))
    ));
    assert!(SingletonRootSingleBuildCommandKey::validity(&conflict));
}

#[derive(Debug)]
struct NeutralActivation {
    key: String,
    batch: Option<EventBatch>,
}

#[derive(Default)]
struct NeutralFamilyTracker {
    activations: Mutex<Vec<NeutralActivation>>,
    forbidden: Mutex<Vec<String>>,
    neutral_roots: AtomicUsize,
    observed_analyses: AtomicUsize,
}

impl ActivationTracker for NeutralFamilyTracker {
    fn key_activated(
        &self,
        _key: &DynKey,
        _deps: &mut dyn Iterator<Item = &DynKey>,
        _activation: ActivationData,
    ) {
    }

    fn tracks_rich_activations(&self) -> bool {
        true
    }

    fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
        let text = key.to_string();
        if key.downcast_ref::<BuildCommandRootKey>().is_some()
            || key.downcast_ref::<RootModuleLoadingAnchorKey>().is_some()
            || key.downcast_ref::<RootPackageLoadKey>().is_some()
            || key.downcast_ref::<ConfiguredNodeAnalysisKey>().is_some()
            || text.starts_with("resolved-path:")
        {
            self.forbidden.lock().unwrap().push(text.clone());
        }
        if key
            .downcast_ref::<SingletonRootSingleBuildCommandKey>()
            .is_some()
        {
            self.neutral_roots.fetch_add(1, Ordering::Relaxed);
        }
        if key
            .downcast_ref::<ConfiguredNodeAnalysisObservationKey>()
            .is_some()
        {
            self.observed_analyses.fetch_add(1, Ordering::Relaxed);
        }
        self.activations.lock().unwrap().push(NeutralActivation {
            key: text,
            batch: activation
                .evaluation_data()
                .and_then(
                    slug_loading_v2::bzl_module::LoadingEventBatch::batch_from_evaluation_data,
                )
                .map(Dupe::dupe),
        });
    }
}

#[tokio::test]
async fn neutral_rule_and_filegroup_use_one_observed_family_and_child_events() {
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(NeutralFamilyTracker::default());
    let mut data = UserComputationData {
        activation_tracker: Some(tracker.dupe()),
        ..Default::default()
    };
    data.data.set(CaptureEvaluationEvents);
    let mut epoch = BuildRootEpoch::base(70);
    epoch.file(
        "/workspace/MODULE.bazel",
        "print('MODULE')\nmodule(name = 'neutral')\n",
        70,
    );
    epoch.package("rules", "", 70);
    epoch.file(
            "/workspace/rules/defs.bzl",
            "print('BZL')\ndef _impl(ctx):\n    print('ANALYSIS')\n    return [DefaultInfo(files = depset([]))]\nprobe = rule(implementation = _impl)\n",
            70,
        );
    epoch.package(
            "pkg",
            "print('BUILD')\nload('//rules:defs.bzl', 'probe')\nprobe(name = 'rule')\nfilegroup(name = 'files')\n",
            70,
        );
    let epoch = epoch.build();
    let mut transaction = build_root_transaction_with_data(&dice, epoch.dupe(), data).await;
    let rule_key = neutral_key("//pkg:rule").unwrap();
    let rule = transaction.compute(&rule_key).await.unwrap();
    let rule = complete_neutral(&rule);
    let evaluation = rule.result.as_ref().as_ref().unwrap();
    assert!(evaluation.targets[0].analysis.is_some());
    assert!(rule.observations.is_none());

    let filegroup_key = neutral_key("//pkg:files").unwrap();
    let filegroup = transaction.compute(&filegroup_key).await.unwrap();
    let filegroup = complete_neutral(&filegroup);
    let evaluation = filegroup.result.as_ref().as_ref().unwrap();
    assert!(evaluation.targets[0].analysis.is_none());
    assert!(filegroup.observations.is_none());

    assert!(tracker.forbidden.lock().unwrap().is_empty());
    assert_eq!(tracker.neutral_roots.load(Ordering::Relaxed), 2);
    assert!(tracker.observed_analyses.load(Ordering::Relaxed) > 0);
    let activations = std::mem::take(&mut *tracker.activations.lock().unwrap());
    assert!(
        activations
            .iter()
            .filter(|entry| entry.key.starts_with("neutral-build-command-root:"))
            .all(|entry| entry.batch.is_none())
    );
    let texts = activations
        .iter()
        .filter_map(|entry| entry.batch.as_ref())
        .flat_map(EventBatch::events)
        .filter_map(|event| match event {
            EvaluationEvent::StarlarkPrint { text, .. } => Some(text.as_str()),
            EvaluationEvent::Diagnostic { .. } => None,
            EvaluationEvent::RepositoryExecuteOutput { .. } => {
                panic!("unexpected repository output in text-only fixture")
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(texts, ["MODULE", "BZL", "BUILD", "ANALYSIS"]);

    let cancelled = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let cancelled_tracker = Arc::new(NeutralFamilyTracker::default());
    let mut cancelled_data = UserComputationData {
        activation_tracker: Some(cancelled_tracker.dupe()),
        ..Default::default()
    };
    cancelled_data.data.set(CaptureEvaluationEvents);
    let mut cancelled_transaction =
        build_root_transaction_with_data(&cancelled, epoch.dupe(), cancelled_data).await;
    let mut future = Box::pin(cancelled_transaction.compute(&rule_key));
    std::future::poll_fn(|context| {
        assert!(Future::poll(future.as_mut(), context).is_pending());
        Poll::Ready(())
    })
    .await;
    drop(future);
    assert!(
        cancelled_tracker
            .activations
            .lock()
            .unwrap()
            .iter()
            .all(|entry| !entry.key.starts_with("neutral-build-command-root:"))
    );
    drop(cancelled_transaction);
    let mut recovery = build_root_transaction(&cancelled, epoch).await;
    assert!(
        complete_neutral(&recovery.compute(&rule_key).await.unwrap())
            .result
            .as_ref()
            .is_ok()
    );
}

#[derive(Clone)]
struct PointerDistinctNeutralRoot(SingletonRootSingleBuildCommandKey);

#[async_trait]
impl NativeCommandRoot for PointerDistinctNeutralRoot {
    type Terminal = SingletonRootSingleBuildCommandTerminal;

    fn initializes_request_revision(&self) -> bool {
        self.0.initializes_request_revision()
    }

    fn source_certificate<'a>(
        &self,
        terminal: &'a Self::Terminal,
    ) -> Option<&'a SourceCertificate> {
        self.0.source_certificate(terminal)
    }

    fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        self.0.observations(terminal)
    }

    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        self.0.observed_selection_association()
    }

    fn terminal_observed_selection_association(
        &self,
        terminal: &Self::Terminal,
    ) -> ObservedSelectionAssociation {
        self.0.terminal_observed_selection_association(terminal)
    }

    fn allows_unavailable_terminal_roots(&self, terminal: &Self::Terminal) -> bool {
        self.0.allows_unavailable_terminal_roots(terminal)
    }

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>
    {
        let outcome = NativeCommandRoot::compute(&self.0, transaction).await?;
        Ok(outcome.map(|mut terminal| {
            terminal.observations = terminal.observations.map(|observations| {
                PathObservationEpoch::from_shared(
                    observations
                        .observations()
                        .iter()
                        .map(|(demand, result)| (demand.dupe(), Arc::new(result.as_ref().clone()))),
                )
                .unwrap()
            });
            if let Some(observations) = &terminal.observations {
                rebind_build_result_certificate(&mut terminal.result, observations);
            }
            terminal
        }))
    }
}

#[test]
fn public_neutral_source_preserves_exact_arcs_and_associates_terminal_epoch() {
    let workspace = tempfile::tempdir().unwrap();
    fs::write(
        workspace.path().join("MODULE.bazel"),
        "print('MODULE')\nmodule(name = 'neutral_source')\n",
    )
    .unwrap();
    fs::create_dir(workspace.path().join("pkg")).unwrap();
    fs::write(
        workspace.path().join("pkg/BUILD.bazel"),
        "print('BUILD')\nexports_files(['source.txt'])\n",
    )
    .unwrap();
    fs::write(workspace.path().join("pkg/source.txt"), b"source").unwrap();
    let audit = Arc::new(ExternalQueryActivationAudit::default());
    let runtime = test_runtime(workspace.path())
        .unwrap()
        .with_activation_audit(audit.dupe());
    let target = TargetPattern::parse("//pkg:source.txt").unwrap();
    let run = || {
        runtime.build_command_with_bzlmod_inputs(
            std::slice::from_ref(&target),
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[],
            root_setting_overlay(None),
        )
    };
    let cold = run().unwrap();
    assert_eq!(accepted_output_text(&cold), ["MODULE", "BUILD"]);
    assert!(cold.terminal_for_test().as_ref().is_ok());
    let (observed, neutral, legacy) = audit.exact_build_root_counts();
    assert_eq!(observed, 0);
    assert!(neutral > 0);
    assert_eq!(legacy, 0);
    assert!(audit.take_configured_roots().is_empty());
    let accepted = accepted_native_snapshot(&runtime);
    let certificate = cold
        .terminal_for_test()
        .as_ref()
        .as_ref()
        .unwrap()
        .source_certificate()
        .unwrap();
    assert!(Arc::ptr_eq(
        certificate.observation(),
        accepted
            .path_observations
            .get(certificate.demand())
            .unwrap()
    ));

    let warm = run().unwrap();
    assert!(accepted_output_text(&warm).is_empty());
    let warm_epoch = accepted_native_snapshot(&runtime).path_observations;
    assert!(
        accepted
            .path_observations
            .observations()
            .iter()
            .all(|(demand, result)| Arc::ptr_eq(result, warm_epoch.get(demand).unwrap()))
    );
    let host = runtime.process_host.default_configuration_inputs().unwrap();
    let configuration = SlugConfiguration::default_target(&host).unwrap();
    let key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new(runtime.workspace.clone()).unwrap(),
        std::slice::from_ref(&target),
        ConfigurationKey::from_slug(configuration),
    )
    .unwrap();
    let driven = runtime
        .drive_command(
            NativeDemandRequestInputBundle::normalized_initial(),
            PointerDistinctNeutralRoot(SingletonRootSingleBuildCommandKey::new(key).unwrap()),
        )
        .unwrap();
    let associated = accepted_native_snapshot(&runtime).path_observations;
    assert!(
        driven
            .accepted
            .terminal_for_test()
            .observations
            .as_ref()
            .unwrap()
            .observations()
            .iter()
            .all(|(demand, result)| Arc::ptr_eq(result, associated.get(demand).unwrap()))
    );
    assert!(run().unwrap().terminal_for_test().as_ref().is_ok());
}

#[test]
fn public_external_single_uses_observed_family_and_full_source_certificate() {
    let workspace = tempfile::tempdir().unwrap();
    // Authoritative canonical source metadata uses selected module routes.
    // Supply those module declarations locally, preserving this fixture's
    // independent root/dep events and repository source controls.
    external_source_fixture::write(workspace.path());
    let prerequisites = fs::read_to_string(workspace.path().join("MODULE.bazel"))
        .unwrap()
        .lines()
        .filter(|line| {
            !line.starts_with("module(") && !line.starts_with("register_execution_platforms(")
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(
            workspace.path().join("MODULE.bazel"),
            format!("print('MODULE')\nmodule(name = 'root')\nbazel_dep(name = 'dep', version = '1.0.0')\nlocal_path_override(module_name = 'dep', path = 'dep')\n{prerequisites}\n"),
        )
        .unwrap();
    fs::write(
        workspace.path().join("BUILD.bazel"),
        "print('ROOT_BUILD')\nfilegroup(name = 'root')\n",
    )
    .unwrap();
    fs::create_dir(workspace.path().join("dep")).unwrap();
    fs::write(
        workspace.path().join("dep/MODULE.bazel"),
        "module(name = 'dep', version = '1.0.0')\n",
    )
    .unwrap();
    fs::create_dir(workspace.path().join("dep/pkg")).unwrap();
    fs::write(
        workspace.path().join("dep/pkg/BUILD.bazel"),
        "print('EXTERNAL_BUILD')\nexports_files(['source.txt'])\nfilegroup(name = 'rule')\n",
    )
    .unwrap();
    let source = workspace.path().join("dep/pkg/source.txt");
    fs::write(&source, b"A").unwrap();
    let audit = Arc::new(ExternalQueryActivationAudit::default());
    let runtime = test_runtime(workspace.path())
        .unwrap()
        .with_activation_audit(audit.dupe());
    let target = TargetPattern::parse("@dep//pkg:source.txt").unwrap();
    let host = runtime.process_host.default_configuration_inputs().unwrap();
    let root_key = BuildCommandRootKey::new(
        NormalizedAbsolutePath::new(runtime.workspace.clone()).unwrap(),
        std::slice::from_ref(&target),
        ConfigurationKey::from_slug(SlugConfiguration::default_target(&host).unwrap()),
    )
    .unwrap();
    let observed_key = BuildCommandRootObservationKey::new(root_key).unwrap();
    let run = |target: &TargetPattern| {
        runtime.build_command_with_bzlmod_inputs(
            std::slice::from_ref(target),
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[format!(
                "file://{}/empty-registry",
                workspace.path().display()
            )],
            root_setting_overlay(None),
        )
    };
    let source_result = |snapshot: &AcceptedNativeDemandSnapshot| {
        snapshot
            .path_observations
            .observations()
            .iter()
            .filter(|(demand, _)| demand.path().as_path().ends_with("dep/pkg/source.txt"))
            .max_by_key(|(demand, _)| demand.operation() == PathObservationOperation::FileBytes)
            .map(|(_, result)| result.dupe())
            .expect("selected epoch retains the external source terminal")
    };
    let external_build_event = |snapshot: &AcceptedNativeDemandSnapshot| {
        snapshot.events.entries.iter().find_map(|(node, batch)| {
            batch
                .events()
                .iter()
                .any(|event| {
                    matches!(
                        event,
                        EvaluationEvent::StarlarkPrint { text, .. }
                            if text == "EXTERNAL_BUILD"
                    )
                })
                .then(|| (*node, batch.dupe()))
        })
    };

    let checkpoint = audit.checkpoint();
    let cold = run(&target).unwrap();
    let evaluation = cold.terminal_for_test().as_ref().as_ref().unwrap();
    assert_eq!(accepted_output_text(&cold), ["MODULE", "EXTERNAL_BUILD"]);
    assert!(evaluation.is_observed_exported_source());
    let snapshot = accepted_native_snapshot(&runtime);
    assert!(!snapshot.selected.repository_requests().is_empty());
    assert!(!snapshot.selected.repository_validations().is_empty());
    let certificate = evaluation.source_certificate().unwrap();
    assert!(certificate.observations().observations().len() > 1);
    assert!(
        certificate
            .observations()
            .observations()
            .iter()
            .all(|(demand, result)| Arc::ptr_eq(
                result,
                snapshot.path_observations.get(demand).unwrap()
            ))
    );
    assert!(matches!(
        source_result(&snapshot).as_ref(),
        PathObservationResult::FileBytes(PathOperationResult::Present(bytes))
            if bytes.as_ref() == b"A"
    ));
    let legacy_tracker = Arc::new(ObservedBuildTracker::default());
    let legacy_observations = observe_workspace(workspace.path()).unwrap();
    let legacy = runtime.runtime.block_on(async {
        let data = UserComputationData {
            activation_tracker: Some(legacy_tracker.dupe()),
            cycle_detector: Some(bzl_load_cycle_detector()),
            ..Default::default()
        };
        let mut updater = runtime.dice.updater_with_data(data);
        updater
            .changed_to(vec![(
                WorkspaceSnapshotKey {
                    workspace: runtime.workspace.clone(),
                },
                Arc::new(WorkspaceSnapshot {
                    files: Arc::new(
                        legacy_observations
                            .files
                            .into_iter()
                            .map(|file| (file.path, file.value))
                            .collect(),
                    ),
                }),
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceRawSnapshotKey {
                    workspace: runtime.workspace.clone(),
                },
                Arc::new(WorkspaceRawSnapshot {
                    files: Arc::new(
                        legacy_observations
                            .raw_files
                            .into_iter()
                            .map(|file| (file.path, file.value))
                            .collect(),
                    ),
                }),
            )])
            .unwrap();
        let mut transaction = updater.commit().await;
        transaction.compute(&observed_key.0).await.unwrap()
    });
    let PreparationOutcome::Complete(legacy) = legacy else {
        panic!("legacy external branch returned Need");
    };
    let legacy = legacy.as_ref().as_ref().unwrap();
    assert_eq!(legacy.anchor, evaluation.anchor);
    assert_eq!(legacy.targets[0].pattern, evaluation.targets[0].pattern);
    assert_eq!(legacy.targets[0].package, evaluation.targets[0].package);
    assert_eq!(
        legacy.targets[0].completion,
        evaluation.targets[0].completion
    );
    assert!(
        legacy_tracker
            .take()
            .iter()
            .all(|entry| !entry.key.starts_with("observed-"))
    );
    let without = |suffix: &str| {
        PathObservationEpoch::from_shared(
            snapshot
                .path_observations
                .observations()
                .iter()
                .filter(|(demand, _)| !demand.path().as_path().ends_with(suffix))
                .map(|(demand, result)| (demand.dupe(), result.dupe())),
        )
        .unwrap()
    };
    async fn probe_with_epoch(
        runtime: &WorkspaceRuntime,
        key: &BuildCommandRootObservationKey,
        epoch: PathObservationEpoch,
        known: &PathObservationEpoch,
        tracker: Arc<ObservedBuildTracker>,
    ) -> ObservedBuildOutcome {
        let mut data = runtime.user_computation_data(None).unwrap();
        data.activation_tracker = Some(tracker);
        let mut updater = runtime.dice.updater_with_data(data);
        slug_workspace_v2::inject_path_observation_inputs(
            &mut updater,
            &epoch,
            known.observations().keys().map(Dupe::dupe),
        )
        .unwrap();
        let mut transaction = updater.commit().await;
        runtime.request_revision.bind_cycle_detector(&transaction);
        transaction.compute(key).await.unwrap()
    }
    let tracker = Arc::new(ObservedBuildTracker::default());
    let package_need = runtime.runtime.block_on(probe_with_epoch(
        &runtime,
        &observed_key,
        without("dep/pkg/BUILD.bazel"),
        &snapshot.path_observations,
        tracker.dupe(),
    ));
    assert!(matches!(package_need, PreparationOutcome::Need(_)));
    let activations = tracker.take();
    assert!(
        activations
            .iter()
            .any(|entry| entry.key.starts_with("observed-repository-package-load:"))
    );
    assert!(activations.iter().all(|entry| {
        entry.kind != dice::ActivationKind::Evaluated
            || (!entry
                .key
                .starts_with("observed-host-repository-source-file:")
                && !entry.key.starts_with("root-host-request-revision:"))
    }));
    assert!(
        tracker
            .take_root_dependencies()
            .pop()
            .unwrap()
            .iter()
            .all(
                |dependency| !dependency.starts_with("root-host-request-revision:")
                    && !dependency.starts_with("observed-host-repository-source-file:"),
            )
    );
    let source_need = runtime.runtime.block_on(probe_with_epoch(
        &runtime,
        &observed_key,
        without("dep/pkg/source.txt"),
        &snapshot.path_observations,
        tracker.dupe(),
    ));
    assert!(matches!(source_need, PreparationOutcome::Need(_)));
    tracker.take();
    let dependencies = tracker.take_root_dependencies().pop().unwrap();
    let revision = dependencies
        .iter()
        .position(|dependency| dependency.starts_with("root-host-request-revision:"))
        .unwrap();
    let source_position = dependencies
        .iter()
        .position(|dependency| dependency.starts_with("observed-host-repository-source-file:"))
        .unwrap();
    assert!(revision < source_position);
    audit.assert_phase_clean(checkpoint, 0);
    let (observed, neutral, legacy) = audit.exact_build_root_counts();
    assert!(observed > 0);
    assert_eq!((neutral, legacy), (0, 0));

    let warm = run(&target).unwrap();
    assert!(accepted_output_text(&warm).is_empty());
    let warm_snapshot = accepted_native_snapshot(&runtime);
    assert!(
        snapshot
            .path_observations
            .observations()
            .iter()
            .all(|(demand, result)| Arc::ptr_eq(
                result,
                warm_snapshot.path_observations.get(demand).unwrap()
            ))
    );

    fs::write(&source, b"B").unwrap();
    let edited = run(&target).unwrap();
    assert!(accepted_output_text(&edited).is_empty());
    let edited_snapshot = accepted_native_snapshot(&runtime);
    assert_eq!(
        external_build_event(&snapshot),
        external_build_event(&edited_snapshot)
    );
    assert!(matches!(
        source_result(&edited_snapshot).as_ref(),
        PathObservationResult::FileBytes(PathOperationResult::Present(bytes))
            if bytes.as_ref() == b"B"
    ));
    fs::remove_file(&source).unwrap();
    let missing = run(&target).unwrap();
    assert!(accepted_output_text(&missing).is_empty());
    let missing_snapshot = accepted_native_snapshot(&runtime);
    assert_eq!(
        external_build_event(&edited_snapshot),
        external_build_event(&missing_snapshot)
    );
    let missing = missing.terminal_for_test().as_ref().as_ref().unwrap_err();
    assert!(missing.source_certificate().is_some());
    assert!(matches!(
        source_result(&missing_snapshot).as_ref(),
        PathObservationResult::Lstat(PathOperationResult::Missing)
    ));
    fs::create_dir(&source).unwrap();
    let directory = run(&target).unwrap();
    let directory_evaluation = directory.terminal_for_test().as_ref().as_ref().unwrap();
    assert!(directory_evaluation.source_certificate().is_some());
    assert!(matches!(
        source_result(&accepted_native_snapshot(&runtime)).as_ref(),
        PathObservationResult::Lstat(PathOperationResult::Present(lstat))
            if lstat.kind() == PathNodeKind::Directory
    ));
    fs::remove_dir(&source).unwrap();
    fs::write(&source, b"A").unwrap();
    assert!(run(&target).unwrap().terminal_for_test().as_ref().is_ok());

    let wrong_kind = TargetPattern::parse("@dep//pkg:rule").unwrap();
    let wrong = run(&wrong_kind).unwrap();
    let error = wrong.terminal_for_test().as_ref().as_ref().unwrap_err();
    assert!(matches!(
        error.kind,
        BuildCommandErrorKind::ExternalTargetKind
    ));
    assert!(error.source_certificate().is_none());
    assert!(
        accepted_native_snapshot(&runtime)
            .path_observations
            .observations()
            .iter()
            .all(|(demand, _)| !demand.path().as_path().ends_with("dep/pkg/rule"))
    );

    let missing_target = TargetPattern::parse("@dep//pkg:missing").unwrap();
    let missing_target = run(&missing_target).unwrap();
    assert!(matches!(
        missing_target.terminal_for_test().as_ref(),
        Err(BuildCommandError {
            kind: BuildCommandErrorKind::TargetNotFound { .. }
        })
    ));
    let missing_repo = TargetPattern::parse("@unknown//pkg:source.txt").unwrap();
    let missing_repo = run(&missing_repo).unwrap();
    let missing_repo = missing_repo
        .terminal_for_test()
        .as_ref()
        .as_ref()
        .unwrap_err();
    assert!(matches!(
        missing_repo.kind,
        BuildCommandErrorKind::RepositoryRoute(_)
    ));
    assert!(missing_repo.source_certificate().is_none());
    // Preserve the external-to-root request transition with a scalar loading
    // target; native wildcard acceptance with repositories remains deferred.
    let root = TargetPattern::parse("//:root").unwrap();
    let root = run(&root).unwrap();
    assert!(
        root.terminal_for_test().as_ref().is_ok(),
        "root loading target failed after external build: {:?}",
        root.terminal_for_test()
    );
    assert_eq!(accepted_output_text(&root), ["ROOT_BUILD"]);

    let driven = runtime
        .drive_command(
            NativeDemandRequestInputBundle::normalized_initial(),
            PointerDistinctObservedBuildRoot::exact(observed_key),
        )
        .unwrap();
    let snapshot = accepted_native_snapshot(&runtime);
    assert!(
        driven
            .accepted
            .terminal_for_test()
            .observations
            .observations()
            .iter()
            .all(|(demand, result)| Arc::ptr_eq(
                result,
                snapshot.path_observations.get(demand).unwrap()
            ))
    );
}

#[tokio::test]
async fn archive_override_restores_unsupported_route_after_nonregistry_bridge_fallback() {
    use crate::runtime::generated_repository_definition::tests::EXTENSION_A;
    use crate::runtime::generated_repository_definition::tests::WORKSPACE;
    use crate::runtime::generated_repository_definition::tests::transaction;
    use crate::runtime::root_apparent_repository_definition::tests::CompositionTracker;
    use crate::runtime::root_apparent_repository_definition::tests::local_materialized_transaction;

    let module = "module(name='root')\nbazel_dep(name='dep', version='1')\narchive_override(module_name='dep', urls=['https://example.invalid/dep.tgz'], integrity='sha256-archive')\n";
    let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
    let apparent = slug_identity_v2::ApparentRepoName::new("dep").unwrap();
    let route_key =
        slug_bzlmod_v2::RootRepositoryRouteKey::new(workspace.clone(), apparent).unwrap();
    let build = BuildCommandRootKey::new(
        workspace.clone(),
        &[TargetPattern::parse("@dep//pkg:source.txt").unwrap()],
        build_test_configuration("target"),
    )
    .unwrap();
    let immutable = slug_bzlmod_v2::RepositoryMaterializationSuccess::Immutable {
        path_policy: slug_bzlmod_v2::RepositoryMaterializationPathPolicy::LegacyUnbounded,
        source_identity: Arc::from("sha256-archive"),
        generation_root: std::path::PathBuf::from("/immutable/archive-override"),
        observation_instance: slug_workspace_v2::PathObservationInstanceId::new(73),
    };
    let materialized_epoch = |epoch: &PathObservationEpoch| {
        let demand = |path, operation| {
            PathObservationDemand::new(
                PathObservationNamespace::Materialization(
                    slug_workspace_v2::PathObservationInstanceId::new(73),
                ),
                NormalizedAbsolutePath::new(path).unwrap(),
                operation,
            )
        };
        let directory = || {
            Arc::new(PathObservationResult::Lstat(PathOperationResult::Present(
                slug_workspace_v2::PathLstat::new(PathNodeKind::Directory, 1, 1, 1, 1, 0o755),
            )))
        };
        PathObservationEpoch::from_shared(
            epoch
                .observations()
                .iter()
                .map(|(demand, result)| (demand.dupe(), result.dupe()))
                .chain([
                    (demand("/", PathObservationOperation::Lstat), directory()),
                    (
                        demand("/immutable", PathObservationOperation::Lstat),
                        directory(),
                    ),
                    (
                        demand(
                            "/immutable/archive-override",
                            PathObservationOperation::Lstat,
                        ),
                        directory(),
                    ),
                    (
                        demand(
                            "/immutable/archive-override/MODULE.bazel",
                            PathObservationOperation::Lstat,
                        ),
                        Arc::new(PathObservationResult::Lstat(PathOperationResult::Present(
                            slug_workspace_v2::PathLstat::new(
                                PathNodeKind::RegularFile,
                                1,
                                1,
                                1,
                                1,
                                0o644,
                            ),
                        ))),
                    ),
                    (
                        demand(
                            "/immutable/archive-override/MODULE.bazel",
                            PathObservationOperation::FileBytes,
                        ),
                        Arc::new(PathObservationResult::FileBytes(
                            PathOperationResult::Present(Arc::from(
                                &b"module(name='dep', version='1')\n"[..],
                            )),
                        )),
                    ),
                ]),
        )
        .unwrap()
    };

    let legacy_dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let legacy_tracker = Arc::new(CompositionTracker::default());
    let mut legacy = transaction(
        &legacy_dice,
        module,
        EXTENSION_A,
        true,
        Some(legacy_tracker.clone()),
    )
    .await;
    let original = legacy.compute(&route_key).await.unwrap();
    let PreparationOutcome::Complete(original) = original else {
        panic!("archive route must complete before the bridge")
    };
    let original = original.as_ref().as_ref().unwrap_err().clone();
    assert!(original.is_generated_route_fallback());
    let PreparationOutcome::Need(need) = legacy.compute(&build).await.unwrap() else {
        panic!("legacy archive bridge must request materialization")
    };
    let request = need
        .repository_materializations()
        .values()
        .next()
        .unwrap()
        .clone();
    let mut legacy = local_materialized_transaction(
        &legacy_dice,
        &workspace,
        request,
        legacy_tracker,
        immutable.clone(),
    )
    .await;
    let epoch = legacy.compute(&PathObservationEpochKey).await.unwrap();
    let epoch = materialized_epoch(&epoch);
    let mut updater = legacy_dice.updater();
    updater
        .changed_to(vec![(PathObservationEpochKey, epoch)])
        .unwrap();
    let mut legacy = updater.commit().await;
    let legacy_outcome = legacy.compute(&build).await.unwrap();
    let PreparationOutcome::Complete(legacy) = legacy_outcome else {
        panic!("legacy archive bridge must complete after materialization: {legacy_outcome:?}")
    };
    let legacy = legacy.as_ref().as_ref().unwrap_err();
    assert!(
        matches!(&legacy.kind, BuildCommandErrorKind::RepositoryRoute(error) if error.to_string() == original.to_string())
    );
    assert!(legacy.source_certificate().is_none());

    let observed_dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let observed_tracker = Arc::new(CompositionTracker::default());
    let mut observed = transaction(
        &observed_dice,
        module,
        EXTENSION_A,
        true,
        Some(observed_tracker.clone()),
    )
    .await;
    let observed_key = BuildCommandRootObservationKey::new(build).unwrap();
    let PreparationOutcome::Need(need) = observed.compute(&observed_key).await.unwrap() else {
        panic!("observed archive bridge must request materialization")
    };
    let request = need
        .repository_materializations()
        .values()
        .next()
        .unwrap()
        .clone();
    let mut observed = local_materialized_transaction(
        &observed_dice,
        &workspace,
        request,
        observed_tracker,
        immutable,
    )
    .await;
    let epoch = observed.compute(&PathObservationEpochKey).await.unwrap();
    let epoch = materialized_epoch(&epoch);
    let mut updater = observed_dice.updater();
    updater
        .changed_to(vec![(PathObservationEpochKey, epoch)])
        .unwrap();
    let mut observed = updater.commit().await;
    let PreparationOutcome::Complete(Ok(observed)) = observed.compute(&observed_key).await.unwrap()
    else {
        panic!("observed archive bridge must complete after materialization")
    };
    let observed = observed.result().as_ref().as_ref().unwrap_err();
    assert!(
        matches!(&observed.kind, BuildCommandErrorKind::RepositoryRoute(error) if error.to_string() == original.to_string())
    );
    assert!(observed.source_certificate().is_none());
}

#[test]
fn generated_route_observed_outer_preserves_only_the_public_prefix() {
    let demand = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new("/public-prefix").unwrap(),
        PathObservationOperation::Lstat,
    );
    let result = Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing));
    let prefix = PathObservationEpoch::from_shared([(demand.dupe(), result.dupe())]).unwrap();
    let outer = PathObservationEpoch::from_shared([(
        demand.dupe(),
        Arc::new(PathObservationResult::FileBytes(
            PathOperationResult::Missing,
        )),
    )])
    .unwrap_err()
    .into();
    let outcome = external_build_generated_route_outer(
        slug_identity_v2::ApparentRepoName::new("generated").unwrap(),
        HostRootRepositoryLoadRouteObservationError::Merge(outer),
        prefix,
    )
    .unwrap();
    let PreparationOutcome::Complete(Ok((Err(error), returned))) = outcome else {
        panic!("generated observation outer must become a complete route error")
    };
    assert!(matches!(
        error.kind,
        BuildCommandErrorKind::GeneratedRouteObservation { .. }
    ));
    assert!(error.source_certificate().is_none());
    assert_eq!(returned.observations().len(), 1);
    assert!(Arc::ptr_eq(returned.get(&demand).unwrap(), &result));
}
