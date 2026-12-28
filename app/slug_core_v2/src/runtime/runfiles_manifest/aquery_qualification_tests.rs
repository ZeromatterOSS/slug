use slug_analysis_v2::ConfiguredSpawnActionView;
use slug_identity_v2::CanonicalLabel;

use super::BuildCommandEvaluation;

#[path = "aquery_bazel_edge_tests.rs"]
mod bazel;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_cargo_build_script_fields.rs"]
mod cargo_build_script_fields;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_cargo_build_script_qualification.rs"]
mod cargo_build_script_qualification;
#[path = "aquery_declared_args_tests.rs"]
mod declared_args;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_dep_info_probe.rs"]
mod dep_info;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_crate_info_probe.rs"]
mod crate_info;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_cc_info_probe.rs"]
mod cc_info;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_edges.rs"]
mod edges;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_file_write_text.rs"]
mod file_write_text;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_edge_fixture.rs"]
mod fixture;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_inventory.rs"]
mod inventory;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_repo_mapping_qualification.rs"]
mod repo_mapping;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_rustc_crate_root.rs"]
mod rustc_crate_root;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_rustc_dirname_pair.rs"]
mod rustc_dirname_pair;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_rustc_wrapper_pair.rs"]
mod rustc_wrapper_pair;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_slug_edges.rs"]
mod slug_edges;

use declared_args::DeclaredArgsObservation;

struct DeclaredEdge<'a> {
    producer: (&'a str, &'a str),
    consumer: (&'a str, &'a str),
    source_path: &'a str,
    output_path: &'a str,
}

fn same_label(actual: &CanonicalLabel, expected: &CanonicalLabel) -> bool {
    actual.package() == expected.package() && actual.target() == expected.target()
}

fn selected_spawn<'a>(
    evaluation: &'a BuildCommandEvaluation,
    owner: &CanonicalLabel,
    mnemonic: &str,
) -> ConfiguredSpawnActionView<'a> {
    let mut actions = evaluation
        .analyses()
        .flat_map(|configured| configured.actions())
        .filter(|action| {
            same_label(action.context().owner().label(), owner)
                && action
                    .spawn_spec()
                    .is_some_and(|spawn| spawn.mnemonic() == mnemonic)
        });
    let action = actions
        .next()
        .unwrap_or_else(|| panic!("missing {mnemonic} for {owner}"));
    assert!(actions.next().is_none(), "ambiguous {mnemonic} for {owner}");
    ConfiguredSpawnActionView::from_configured_action(action).unwrap()
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn pinned_rules_rust_file_mapper_inventory(
    evaluation: &BuildCommandEvaluation,
) -> Result<serde_json::Value, &'static str> {
    use slug_build_api_v2::ActionOutputKind;
    use slug_build_api_v2::AnalysisArtifact;
    use slug_build_api_v2::AnalysisValueKind;
    use slug_build_api_v2::RetainedArgCall;
    use slug_build_api_v2::RetainedArgsInputs;
    use slug_build_api_v2::RetainedCommandLineSegment;
    use slug_build_api_v2::RetainedVectorSource;

    use crate::runtime::aquery_receipt::PinnedFileMapper;
    use crate::runtime::aquery_receipt::pinned_file_mapper;

    let owner = CanonicalLabel::parse("@@//app/slug_cli_v2:slug").unwrap();
    let mut candidates = evaluation
        .analyses()
        .flat_map(|configured| configured.actions())
        .filter(|action| {
            same_label(action.context().owner().label(), &owner)
                && action
                    .spawn_spec()
                    .is_some_and(|spawn| spawn.mnemonic() == "Rustc")
        });
    let action = candidates.next().ok_or("missing_root_rustc")?;
    if candidates.next().is_some() {
        return Err("ambiguous_root_rustc");
    }
    let selected =
        ConfiguredSpawnActionView::from_configured_action(action).map_err(|_| "root_rustc_view")?;
    let spawn = selected.spec();
    crate::runtime::aquery_receipt::check_pinned_file_mapper_owner(evaluation, action)?;

    const MAX_RECIPE_ROWS: usize = 4096;
    let mut remaining = MAX_RECIPE_ROWS;
    let mut stdlib = None;
    let mut output_dir = None;
    for (segment_ordinal, segment) in spawn.command_line().segments().iter().enumerate() {
        remaining = remaining.checked_sub(1).ok_or("recipe_limit")?;
        let RetainedCommandLineSegment::ArgsSnapshot(snapshot) = segment else {
            continue;
        };
        for (call_ordinal, call) in snapshot.recipe().calls().iter().enumerate() {
            remaining = remaining.checked_sub(1).ok_or("recipe_limit")?;
            let RetainedArgCall::AddAll(vector) = call else {
                continue;
            };
            let RetainedVectorSource::Mapped { inputs, mapper, .. } = vector.source() else {
                continue;
            };
            let options = vector.options();
            match pinned_file_mapper(mapper.published_callable()) {
                Some(PinnedFileMapper::Dirname)
                    if options.before_each.as_deref() == Some("-L") && options.uniquify =>
                {
                    if !matches!(
                        inputs,
                        RetainedArgsInputs::Depset(_) | RetainedArgsInputs::PublishedDepset(_)
                    ) || inputs.is_empty()
                    {
                        return Err("stdlib_operand_shape");
                    }
                    if stdlib
                        .replace((segment_ordinal, call_ordinal, inputs))
                        .is_some()
                    {
                        return Err("ambiguous_stdlib_callback");
                    }
                }
                Some(PinnedFileMapper::OutDir)
                    if options.format_each.as_deref() == Some("--out-dir=%s") =>
                {
                    if options.expand_directories {
                        return Err("out_dir_expands_directories");
                    }
                    let RetainedArgsInputs::Sequence(operands) = inputs else {
                        return Err("out_dir_operand_shape");
                    };
                    let [operand] = operands.as_ref() else {
                        return Err("out_dir_operand_shape");
                    };
                    let AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner, output }) =
                        operand.kind()
                    else {
                        return Err("out_dir_operand_shape");
                    };
                    if owner != &selected.owner().artifact_owner()
                        || output.kind() != ActionOutputKind::File
                        || !spawn.outputs().contains(output)
                    {
                        return Err("out_dir_output_binding");
                    }
                    if output_dir
                        .replace([segment_ordinal, call_ordinal])
                        .is_some()
                    {
                        return Err("ambiguous_out_dir_callback");
                    }
                }
                _ => {}
            }
        }
    }
    let (segment, call, inputs) = stdlib.ok_or("missing_stdlib_callback")?;
    check_pinned_rust_std_bindings(evaluation, &selected, inputs, [segment, call], output_dir)
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn check_pinned_rust_std_bindings(
    evaluation: &BuildCommandEvaluation,
    selected: &ConfiguredSpawnActionView<'_>,
    inputs: &slug_build_api_v2::RetainedArgsInputs,
    dirname: [usize; 2],
    out_dir: Option<[usize; 2]>,
) -> Result<serde_json::Value, &'static str> {
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::AnalysisValueKind;
    use slug_build_api_v2::AnalysisValueType;
    use slug_build_api_v2::RetainedArgsInputs;
    use slug_build_api_v2::published_value::PublishedNode;

    fn files(value: &AnalysisValue) -> Option<&AnalysisDepset> {
        match value.kind() {
            AnalysisValueKind::Depset(files)
                if files.element_type() == AnalysisValueType::Artifact =>
            {
                Some(files)
            }
            _ => None,
        }
    }

    let toolchain_type = CanonicalLabel::parse("@@rules_rust+//rust:toolchain_type").unwrap();
    let mut scope = selected
        .context()
        .toolchain()
        .ok_or("missing_toolchain_scope")?
        .rows()
        .iter()
        .filter(|row| same_label(row.requested().label(), &toolchain_type));
    let toolchain = scope
        .next()
        .and_then(|row| row.selected())
        .ok_or("missing_rust_toolchain")?;
    if scope.next().is_some() {
        return Err("ambiguous_rust_toolchain");
    }
    let provider = toolchain.info();
    if !provider.identity().is_builtin("ToolchainInfo") {
        return Err("toolchain_provider_type");
    }
    let std = provider.field("rust_std").ok_or("missing_rust_std")?;
    let provider_files = files(std).ok_or("rust_std_type")?;
    let (mapped, original) = match inputs {
        RetainedArgsInputs::PublishedDepset(input) => (input.depset(), Some(input.original())),
        RetainedArgsInputs::Depset(input) => (input, None),
        RetainedArgsInputs::Sequence(_) => return Err("stdlib_operand_shape"),
    };

    // Obtain the exact native declared route before any flattening. Leave
    // physical node identity and the independently guarded sealed row visible.
    let same_provider_occurrence = mapped.shares_occurrence_with(provider_files);
    let same_provider_files = same_pinned_stdlib_file_slots(mapped, provider_files);
    use crate::runtime::aquery_receipt::pinned_stdlib_declared_input;
    use crate::runtime::aquery_receipt::same_pinned_stdlib_file_slots;
    let declared = pinned_stdlib_declared_input(selected.spec().inputs(), provider_files, &mut 8192);
    let owner = evaluation
        .analyses()
        .find(|owner| owner.configured_target_key() == Some(selected.owner()))
        .ok_or("missing_configured_owner")?;
    let sealed = match original.map(|original| (original, original.node())) {
        Some((original, PublishedNode::Depset(set))) => {
            let successors = original
                .arena()
                .depset_inputs(set)
                .map_err(|_| "sealed_slots")?;
            if successors.len() <= 128 && successors.iter().all(|edge| !edge.is_transitive()) {
                "direct"
            } else {
                "other_depset"
            }
        }
        Some((_, PublishedNode::Native(_))) => "native",
        Some(_) => "other",
        None => "absent",
    };
    let same_provider_descriptor = original
        .zip(std.original_origin())
        .is_some_and(|(mapped, provider)| mapped.same_original(provider));
    let mut declaration = None;
    let input_refusal = match declared.as_ref() {
        Ok((route, node)) => {
            let same_occurrence = mapped.shares_occurrence_with(node);
            let ordered_files_equal = same_pinned_stdlib_file_slots(mapped, node);
            declaration = Some(serde_json::json!({
                "source": route.source,
                "transitive_slots": route.path(),
                "member_slots": node.successors().len(),
                "same_occurrence": same_occurrence,
                "ordered_files_equal": ordered_files_equal,
            }));
            (!same_occurrence || !ordered_files_equal).then_some("declared_slots")
        }
        Err(reason) => Some(*reason),
    };
    // These are separate actual siblings of the retained selected ToolchainInfo.
    let paths_rejected = provider.field("rust_std_paths").is_some_and(|paths| {
        matches!(paths.kind(), AnalysisValueKind::Depset(paths)
            if paths.element_type() == AnalysisValueType::String)
            && files(paths).is_none()
    });
    let containing_set_rejected = provider
        .field("all_files")
        .and_then(files)
        .is_some_and(|all_files| !mapped.shares_occurrence_with(all_files));
    let refusal = if !same_provider_occurrence {
        Some("provider_occurrence")
    } else if !same_provider_files {
        Some("provider_slots")
    } else if input_refusal.is_some() {
        input_refusal
    } else if !paths_rejected || !containing_set_rejected {
        Some("toolchain_sibling_controls")
    } else {
        out_dir.is_none().then_some("missing_out_dir_callback")
    };
    Ok(serde_json::json!({
        "matched": refusal.is_none(),
        "refusal": refusal,
        "dirname": dirname,
        "out_dir": out_dir,
        "sealed_shape": sealed,
        "same_provider_occurrence": same_provider_occurrence,
        "same_provider_files": same_provider_files,
        "same_provider_descriptor": same_provider_descriptor,
        "mapped_slots": mapped.successors().len(),
        "provider_slots": provider_files.successors().len(),
        "owner_actions": owner.actions().len(),
        "owner_providers": owner.providers().len(),
        "input_sources": selected.spec().inputs().sources().len(),
        "tool_sources": selected.spec().tools().sources().len(),
        "declared_input": declaration,
        "string_sibling_rejected": paths_rejected,
        "containing_file_sibling_rejected": containing_set_rejected,
    }))
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
#[ignore = "requires the installed qualification launcher and pinned offline Bazel fixture"]
fn installed_lalrpop_declared_edge_matches_bazel() {
    use slug_analysis_v2::ConfigurationKind;
    use slug_build_api_v2::ActionOutputKind;
    use slug_build_api_v2::AnalysisArtifact;

    use crate::runtime::spawn_query_inputs::visit_declared_artifacts;

    let edge = DeclaredEdge {
        producer: (
            "@@//starlark-rust/starlark_syntax:build_script",
            "CargoBuildScriptRun",
        ),
        consumer: ("@@//starlark-rust/starlark_syntax:starlark_syntax", "Rustc"),
        source_path: "starlark-rust/starlark_syntax/src/syntax/grammar.lalrpop",
        output_path: "starlark-rust/starlark_syntax/build_script.out_dir",
    };
    let producer_label = CanonicalLabel::parse(edge.producer.0).unwrap();
    let consumer_label = CanonicalLabel::parse(edge.consumer.0).unwrap();
    let grammar =
        CanonicalLabel::parse("@@//starlark-rust/starlark_syntax:src/syntax/grammar.lalrpop")
            .unwrap();
    let target = edge.consumer.0.strip_prefix("@@").unwrap();
    let accepted = fixture::prepared_aquery(target, |graph| {
        bazel::check_bazel_edge(graph, &edge).unwrap();
    });
    let evaluation = accepted.terminal().evaluation.as_ref().as_ref().unwrap();
    let producer = selected_spawn(evaluation, &producer_label, edge.producer.1);
    let consumer = selected_spawn(evaluation, &consumer_label, edge.consumer.1);
    let configuration = producer.owner().configuration();
    assert_eq!(configuration.kind(), ConfigurationKind::Target);
    assert_eq!(configuration, consumer.owner().configuration());
    let mut outputs = producer
        .spec()
        .outputs()
        .iter()
        .filter(|out| out.root_relative_path() == edge.output_path);
    let output = outputs.next().expect("missing LALRPOP output");
    assert!(outputs.next().is_none(), "ambiguous LALRPOP output");
    assert_eq!(output.kind(), ActionOutputKind::Directory);
    assert_eq!(
        configuration.slug_configuration(),
        Some(output.root().configuration())
    );
    let generated = AnalysisArtifact::Derived {
        owner: producer.owner().artifact_owner(),
        output: output.clone(),
    };
    let mut grammar_declared = false;
    visit_declared_artifacts(producer.spec(), |artifact| {
        grammar_declared |= matches!(artifact, AnalysisArtifact::Source(label)
            if same_label(label, &grammar) && artifact.path() == edge.source_path);
    })
    .unwrap();
    assert!(
        grammar_declared,
        "build script must declare the grammar input"
    );
    let mut generated_consumed = false;
    visit_declared_artifacts(consumer.spec(), |artifact| {
        generated_consumed |= artifact == &generated;
    })
    .unwrap();
    assert!(
        generated_consumed,
        "Rustc must consume the producer's declared directory"
    );
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
#[ignore = "requires the protected self-workspace and pinned Bazel declaration inventory"]
fn installed_production_declaration_inventory() {
    use inventory::ConfigurationRole;
    use inventory::DeclarationInventory;
    use inventory::OutputPath;
    use inventory::compare_declarations;
    use slug_analysis_v2::ConfigurationKind;

    use crate::runtime::aquery_text::text_mnemonic;

    const TARGET: &str = "//app/slug_cli_v2:slug";
    const ROOT_OWNER: &str = "@@//app/slug_cli_v2:slug";
    let mut bazel_inventory = DeclarationInventory::default();
    let accepted = fixture::prepared_aquery(TARGET, |bytes| {
        bazel::collect_bazel_declarations(bytes, &mut bazel_inventory).unwrap();
        assert!(
            bazel_inventory.has_owner(ROOT_OWNER),
            "Bazel production root owns no actions in the receipt"
        );
    });
    let evaluation = accepted.terminal().evaluation.as_ref().as_ref().unwrap();
    let mut slug = DeclarationInventory::default();
    for action in evaluation.analyses().flat_map(|node| node.actions()) {
        let owner = action.context().owner();
        let role = match owner.configuration().kind() {
            ConfigurationKind::Target => ConfigurationRole::Target,
            ConfigurationKind::Exec => ConfigurationRole::Exec,
            ConfigurationKind::HostLike => ConfigurationRole::HostLike,
            ConfigurationKind::NoConfig => panic!("NoConfig target unexpectedly owns an action"),
        };
        let outputs = action.outputs();
        assert!(outputs.len() <= inventory::MAX_OUTPUT_NAMES);
        let mut path_bytes = 0;
        for output in outputs {
            let len = output.root_relative_path().len();
            assert!(len <= inventory::MAX_PATH_BYTES);
            path_bytes += len;
            assert!(path_bytes <= inventory::MAX_INVENTORY_BYTES);
        }
        let paths = outputs
            .iter()
            .map(|output| OutputPath::Bin(output.root_relative_path().to_owned()))
            .collect();
        slug.record(
            owner.label().to_string(),
            text_mnemonic(action).to_owned(),
            role,
            paths,
        )
        .unwrap();
    }
    assert!(
        slug.has_owner(ROOT_OWNER),
        "Slug production root owns no actions"
    );
    println!(
        "SLUG_DECLARATION_INVENTORY {}",
        compare_declarations(&bazel_inventory, &slug)
    );
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
#[ignore = "requires the protected self-workspace and pinned Bazel action graph"]
fn installed_production_generated_edges() {
    let fixture = fixture::manifest();
    let windows = fixture::rustc_family_windows(&fixture).expect("Rustc family window manifest");
    if windows.is_empty() {
        drop(compare_installed_edges(&fixture, None, None));
        return;
    }
    // Only the immutable accepted command crosses this boundary. Each pass
    // reads and binds its own inputs and drops its render and both graphs
    // before the next sidecar is opened.
    let mut accepted = None;
    for index in 0..=windows.len() {
        accepted = compare_installed_edges(&fixture, Some(index), accepted);
        assert!(accepted.is_some());
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
type AcceptedAquery = crate::runtime::AcceptedCommand<crate::runtime::PreparedAqueryText<'static>>;

#[cfg(feature = "installed-cquery-diagnostic")]
fn compare_installed_edges(
    fixture: &serde_json::Value,
    window: Option<usize>,
    previous: Option<AcceptedAquery>,
) -> Option<AcceptedAquery> {
    const TARGET: &str = "//app/slug_cli_v2:slug";
    const ROOT_OWNER: &str = "@@//app/slug_cli_v2:slug";
    let bootstrap = fixture::is_installed_bootstrap(fixture);
    let check_retained_cargo_normalized = fixture
        .get("check_retained_cargo_normalized")
        .is_some_and(|value| {
            value.as_bool().expect("check_retained_cargo_normalized must be a boolean")
        });
    assert!(!check_retained_cargo_normalized || bootstrap,
        "retained qualification requires the bootstrap profile");
    assert!(!check_retained_cargo_normalized
        || (fixture["require_aquery_terminal_proof"] == true
            && fixture["require_rustc_dirname_binding"] == true),
        "retained Cargo qualification requires the ordinary terminal and dirname proofs");
    let dep_info = fixture.get("dep_info_observable").map(|_| dep_info::DepInfoInputs::read(fixture));
    let dep_rows = dep_info.as_ref().map(dep_info::DepInfoInputs::rows);
    let crate_info = fixture.get("crate_info_observable").map(|_| crate_info::CrateInfoInputs::read(fixture));
    let crate_rows = crate_info.as_ref().map(crate_info::CrateInfoInputs::rows);
    let cc_info = fixture
        .get("cc_info_observable")
        .map(|_| cc_info::CcInfoInputs::read(fixture));
    let cc_rows = cc_info.as_ref().map(cc_info::CcInfoInputs::rows);
    let mut dep_files = if crate_rows.is_some() || cc_rows.is_some() {
        Some(
            dep_info::BazelFiles::from_bounded_files(
                crate_rows.iter().flat_map(crate_info::SelectedRows::files)
                    .chain(dep_rows.iter().flat_map(dep_info::SelectedRows::files))
                    .chain(cc_rows.iter().flat_map(cc_info::SelectedRows::files)),
            ).expect("combined provider File coordinate limit"),
        )
    } else {
        dep_rows.as_ref().map(dep_info::SelectedRows::bazel_files)
    };
    let compare_manifest = fixture
        .get("compare_repo_mapping_manifest")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("compare_repo_mapping_manifest must be a boolean")
        });
    let compare_file_write = fixture
        .get("compare_file_write_fields")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("compare_file_write_fields must be a boolean")
        });
    let inspect_fixed_environment = fixture
        .get("compare_fixed_environment_map")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("compare_fixed_environment_map must be a boolean")
        });
    let inspect_parameter_execution_link = fixture
        .get("compare_cache_rustc_parameter_execution_link")
        .is_some_and(|value| {
            value.as_bool().expect("compare_cache_rustc_parameter_execution_link must be a boolean")
        });
    assert!(!inspect_parameter_execution_link || bootstrap, "cache Rustc parameter link requires bootstrap");
    let inspect_pinned_mapper =
        fixture
            .get("inspect_pinned_rust_file_mapper")
            .is_some_and(|value| {
                value
                    .as_bool()
                    .expect("inspect_pinned_rust_file_mapper must be a boolean")
            });
    let inspect_cargo_provider_join =
        fixture
            .get("inspect_pinned_cargo_provider_join")
            .is_some_and(|value| {
                value
                    .as_bool()
                    .expect("inspect_pinned_cargo_provider_join must be a boolean")
            });
    let inspect_cache_owner = fixture
        .get("inspect_cache_rustc_owner")
        .and_then(serde_json::Value::as_bool) == Some(true);
    let crate_root = fixture
        .get("rustc_crate_root")
        .map(rustc_crate_root::Fixture::read)
        .transpose()
        .unwrap();
    assert!(
        bootstrap
            || !(compare_manifest
                || compare_file_write
                || inspect_fixed_environment
                || crate_root.is_some()
                || inspect_pinned_mapper
                || inspect_cargo_provider_join),
        "action fields require the bootstrap profile"
    );
    let mut bazel_crate_root = crate_root
        .as_ref()
        .map(|fixture| rustc_crate_root::BazelCapture {
            witness: &fixture.bazel,
            coordinates: None,
        });
    let dirname_stream = fixture::bazel_rustc_dirname_stream(fixture);
    let mut bazel_dirnames = match &dirname_stream {
        Ok(Some((primary, bytes))) => Some(rustc_dirname_pair::BazelCapture::new(primary, bytes)),
        Ok(None) => None,
        Err(reason) => Some(Err(*reason)),
    };
    let mut bazel_wrapper = fixture::bazel_rustc_wrapper(fixture).map(|bytes| {
        rustc_wrapper_pair::BazelCapture::read(&bytes?, fixture["bazel_graph_sha256"].as_str())
    });
    let logical_words = fixture::bazel_rustc_logical_words(fixture);
    let logical_words_requested = logical_words.is_some();
    let logical_words_status = logical_words.map(|words| {
        let capture = bazel_wrapper.as_mut().and_then(|row| row.as_mut().ok()).ok_or("rustc_logical_word_wrapper_scope")?;
        capture.with_logical_words(&words?)
    });
    let mut bazel_tokens = edges::ConfigurationTokens::default();
    let file_write_bytes = fixture::bazel_file_write_text(fixture);
    let file_write_text = file_write_bytes
        .as_ref()
        .map(|bytes| bytes.as_ref().map(Vec::as_slice).map_err(String::as_str));
    let mut fixed_environment = None;
    let native_text_bytes = fixture::bazel_native_environment_text(fixture);
    let native_text = native_text_bytes.as_ref().map(|bytes| {
        bytes
            .as_ref()
            .map(Vec::as_slice)
            .map_err(|_| "native_text_custody")
            .and_then(fixed_environment::NativeTextRoster::parse)
    });
    let contributor_capture = fixture::bazel_rustc_contributors(fixture);
    let contributors_requested = contributor_capture.is_some();
    let contributor_status = contributor_capture.map(|bytes| {
        let capture = bazel_wrapper.as_mut().and_then(|row| row.as_mut().ok()).ok_or("rustc_cache_contributor_wrapper")?;
        capture.with_contributors(&bytes?)
    });
    let inspect_family_commands = fixture.get("inspect_family_commands").is_some_and(|value|
        value.as_bool().expect("inspect_family_commands must be a boolean"));
    let mut family_capture = fixture::bazel_family_commands(fixture).map(|bytes| {
        cargo_build_script_fields::BazelFamilyCommands::read(&bytes?, fixture["bazel_graph_sha256"].as_str().ok_or("family_command_graph_digest")?)
    });
    let inspect_rustc_family = fixture.get("inspect_rustc_family_commands").is_some_and(|value|value.as_bool().expect("inspect Rustc family commands boolean"));
    if inspect_rustc_family && let Some(Ok(capture))=family_capture.as_mut() {
        let bytes = match window {
            None | Some(0) => fixture::rustc_family_commands(fixture)
                .unwrap_or(Err("rustc_family_capture_unavailable")),
            Some(index) => fixture::rustc_family_window(fixture, index),
        };
        capture.with_rustc(bytes);
    }
    let (bazel_graph, manifest, file_writes) = bazel::collect_bazel_file_fields_with_dirnames(
        &fixture::bazel_graph(fixture),
        bootstrap.then_some(&mut bazel_tokens),
        compare_manifest,
        compare_file_write,
        bazel_crate_root.as_mut(),
        file_write_text,
        bazel_dirnames.as_mut().and_then(|capture| capture.as_mut().ok()),
        dep_files.as_mut(),
        bazel_wrapper.as_mut().and_then(|capture| capture.as_mut().ok()),
        inspect_fixed_environment.then_some(&mut fixed_environment),
        native_text,
        family_capture.as_mut().and_then(|row| row.as_mut().ok()),
    )
    .unwrap();
    assert!(
        bazel_graph.has_owner(ROOT_OWNER),
        "Bazel graph omits the production root"
    );
    let shared_fixture = (dep_info.is_some() || crate_info.is_some() || cc_info.is_some()
        || check_retained_cargo_normalized)
        .then(|| fixture::bootstrap_inputs(fixture));
    let mut root_terminal = rustc_crate_root::Terminal::new(crate_root.as_ref());
    let root_requested = root_terminal.pending();
    let receipt_requested = root_requested
        || inspect_family_commands
        || check_retained_cargo_normalized
        || bazel_dirnames.as_ref().is_some_and(Result::is_ok)
        || (bazel_dirnames.is_none() && bazel_wrapper.as_ref().is_some_and(Result::is_ok));
    let accepted = if let Some(previous) = previous {
        assert!(bootstrap && receipt_requested && shared_fixture.is_none());
        previous
    } else if let Some(inputs) = &shared_fixture {
        inputs.prepare_bootstrap_aquery(receipt_requested)
    } else if bootstrap {
        fixture::prepared_bootstrap_aquery_with_terminal_receipt(fixture, receipt_requested)
    } else {
        fixture::prepared_aquery_from_manifest(fixture, TARGET)
    };
    let evaluation = accepted.terminal().evaluation.as_ref().as_ref().unwrap();
    let mut slug_tokens = edges::ConfigurationTokens::default();
    let request = if bazel_dirnames.as_ref().is_some_and(Result::is_ok) {
        rustc_crate_root::pinned_dirname_request(evaluation)
    } else {
        Err("rustc_dirname_not_requested")
    };
    let mut rustc_inputs = None;
    let slug_graph = slug_edges::collect_slug_edges_with_roles(
        evaluation, bootstrap.then_some(&mut slug_tokens),
        request.as_ref().ok().map(|request| (request.ordinal(), &mut rustc_inputs)),
    ).unwrap();
    assert!(
        slug_graph.has_owner(ROOT_OWNER),
        "Slug graph omits the production root"
    );
    let comparison = if bootstrap {
        edges::compare_generated_edges_with_configurations(
            &bazel_graph,
            &slug_graph,
            &bazel_tokens,
            &slug_tokens,
        )
    } else {
        edges::compare_generated_edges_and_pair(&bazel_graph, &slug_graph)
    };
    let (mut report, counterparts, error) = match comparison {
        Ok((report, counterparts)) => (report, counterparts, None),
        Err(error) => (
            edges::declaration_pair_refusal_report(&bazel_graph, &slug_graph, &error),
            Vec::new(),
            Some(error),
        ),
    };
    if bootstrap {
        report["production_edge_profile"] = serde_json::Value::from("installed_bootstrap");
    }
    if let Some(manifest) = manifest {
        let verdict = if report["configuration_pairs"].is_array() {
            repo_mapping::compare(evaluation, &slug_graph, &counterparts, &manifest)
                .unwrap_or_else(|error| serde_json::json!({"matched": false, "error": error}))
        } else {
            serde_json::json!({"matched": false, "error": "edge pairing unavailable"})
        };
        report["repo_mapping_manifest"] = verdict;
    }
    if let Some(file_writes) = file_writes {
        let verdict = if report["configuration_pairs"].is_array()
            && report["edges_equal"].as_bool() == Some(true)
            && report["source_exec_paths"]["edges_equal"].as_bool() == Some(true)
        {
            compare_literal_file_write_fields(evaluation, &counterparts, file_writes)
                .unwrap_or_else(|error| serde_json::json!({"matched": false, "error": error}))
        } else {
            serde_json::json!({"matched": false, "error": "complete edge pairing unavailable"})
        };
        report["literal_file_write_fields"] = verdict;
    }
    let mut fixed_role_roster = None;
    if inspect_fixed_environment {
        let result = if error.is_none()
            && report["configuration_pairs"].as_array().is_some()
            && report["edges_equal"].as_bool() == Some(true)
            && report["source_exec_paths"]["edges_equal"].as_bool() == Some(true)
            && report["owner_execution_platforms"]["matched"].as_bool() == Some(true)
        {
            fixed_environment
                .ok_or("missing_bazel_fixed_environment")
                .and_then(|captured| captured)
                .and_then(|captured| captured.compare(
                    evaluation, &slug_graph, &counterparts, &report,
                ))
        } else {
            Err("complete_edge_pairing_unavailable")
        };
        match result {
            Ok((mut fixed, native, census, roster, native_fields, release_fixed, tree_constructor)) => {
                if let Some(cpp) = fixed.as_object_mut().and_then(|row| row.remove("cpp_compile")) {
                    report["canonical_cpp_compile"] = cpp;
                }
                report["canonical_release_rustc_fixed_environment_roles"] = release_fixed;
                report["canonical_native_environment_field_roles"] = native_fields;
                report["canonical_native_symlink_tree_constructor_class"] = tree_constructor;
                fixed_role_roster = Some(roster);
                report["canonical_native_environment_census"] = census;
                report["canonical_fixed_environment"] = fixed;
                report["canonical_native_environment_classes"] = serde_json::json!({
                    "scope": "pinned_bazel_9_2_native_action_key",
                    "paired_actions": report["canonical_fixed_environment"]["paired_actions"],
                    "proved": native.iter().sum::<usize>(),
                    "rows": native,
                });
            }
            Err(reason) => {
                report["canonical_fixed_environment"] =
                    serde_json::json!({"matched": false, "reason": reason});
            }
        }
    }
    let wrapper_request = bazel_wrapper.as_ref().and_then(|result| result.as_ref().ok())
        .map(|capture| rustc_crate_root::pinned_cache_wrapper_request(evaluation, capture.wants_path_roles())
            .map(|request| request.with_logical_words(capture.wants_logical_words())));
    let path_roles_requested = bazel_wrapper.as_ref().and_then(|result| result.as_ref().ok())
        .is_some_and(rustc_wrapper_pair::BazelCapture::wants_path_roles);
    let mut family_comparison = family_capture.map(|capture| {
        let capture=capture?;
        if error.is_some() || report["configuration_pairs"].as_array().is_none()
            || report["edges_equal"]!=true || report["source_exec_paths"]["edges_equal"]!=true {return Err("family_command_edge_pairing");}
        cargo_build_script_fields::FamilyComparison::new(capture,&bazel_graph,&slug_graph,&counterparts,fixed_role_roster.take())
            .map(|comparison| std::rc::Rc::new(std::cell::RefCell::new(comparison)))
    });
    let mut family_rendered = false;
    let mut wrapper_observed = Err("rustc_wrapper_existing_terminal_unavailable");
    let mut cache_owner = serde_json::Value::Null;
    let mut stage1_cache_projection = None;
    if let Some(capture) = bazel_dirnames {
        let proof = (|| {
            let bazel = capture?.finish()?;
            if error.is_some() || report["edges_equal"].as_bool() != Some(true)
                || report["source_exec_paths"]["edges_equal"].as_bool() != Some(true)
            {
                return Err("rustc_dirname_edge_pairing");
            }
            let request = request?;
            let input_roles = rustc_inputs.as_deref().ok_or("rustc_dirname_slug_input_role")?;
            use crate::runtime::aquery_receipt::CargoCallbackProbe;
            use crate::runtime::aquery_receipt::check_cargo_callback_for_test;

            let cargo = pinned_cargo_action(evaluation).ok();
            let expected_callback = cargo.and_then(|(ordinal, action)| {
                let (_, (callback, _)) =
                    check_cargo_callback_for_test(evaluation, action, ordinal).ok()?;
                Some((ordinal, callback.ok()?.witness))
            });
            let mut cargo_probe = cargo.map(|(ordinal, _)| CargoCallbackProbe::new(ordinal));
            let mut slug = Err("rustc_dirname_render_unavailable");
            let wrapper = wrapper_request.as_ref().and_then(|request| request.as_ref().ok().copied())
                .map(|request| (request, &mut wrapper_observed));
            let owner_probe = if inspect_cache_owner && bootstrap {
                Some((rustc_crate_root::pinned_cache_owner_scope(evaluation), &mut cache_owner))
            } else {
                None
            };
            let family=family_comparison.as_ref().and_then(|value|value.as_ref().ok())
                .map(|observer| -> std::rc::Rc<std::cell::RefCell<dyn crate::runtime::aquery_receipt::FamilyCommandObserver + '_>> { observer.clone() });
            family_rendered = family.is_some();
            let rendered = root_terminal
                .observe(accepted.terminal().render_terminal_with_family(
                    cargo_probe.as_mut(),
                    Some((request, &mut slug)),
                    owner_probe,
                    wrapper,
                    family,
                ))
                .map(|(_, stderr)| stderr);
            if rendered.is_err() && family_rendered {
                family_comparison = Some(Err("family_command_render_unavailable"));
            }
            report["selected_aquery_terminal"] =
                cargo_build_script_qualification::paired_terminal_diagnostics(
                    evaluation,
                    rendered.as_deref().ok(),
                    expected_callback,
                    cargo_probe.as_ref(),
                    request.ordinal(),
                    #[cfg(feature = "native-probe-observer")]
                    cargo.map(|(_, action)| action),
                );
            let stderr = rendered.map_err(|_| "rustc_dirname_render_unavailable")?;
            if inspect_parameter_execution_link {
                stage1_cache_projection = Some(cache_rustc_stage1_projection_packet(&stderr));
            }
            let slug = slug?;
            report["rustc_dirname_slug_local"] = slug.report;
            rustc_dirname_pair::compare(
                evaluation, &bazel_graph, &slug_graph, &counterparts,
                &bazel, request.ordinal(), input_roles, &slug.contributors?,
            )
        })();
        report["rustc_dirname_pair"] = proof.unwrap_or_else(|reason|
            serde_json::json!({"matched": false, "reason": reason}));
    } else if error.is_none()
        && report["configuration_pairs"].as_array().is_some()
        && report["edges_equal"].as_bool() == Some(true)
        && report["source_exec_paths"]["edges_equal"].as_bool() == Some(true)
        && let Some(Ok(wrapper)) = &wrapper_request
    {
        let family=family_comparison.as_ref().and_then(|value|value.as_ref().ok())
            .map(|observer| -> std::rc::Rc<std::cell::RefCell<dyn crate::runtime::aquery_receipt::FamilyCommandObserver + '_>> { observer.clone() });
        family_rendered=family.is_some();
        match root_terminal.observe(accepted.terminal().render_terminal_with_family(
            None,
            None,
            None,
            Some((*wrapper, &mut wrapper_observed)),
            family,
        )) {
            Ok((stdout, stderr)) => {
                drop(stdout);
                if inspect_parameter_execution_link {
                    stage1_cache_projection = Some(cache_rustc_stage1_projection_packet(&stderr));
                }
            }
            Err(_) => {
                wrapper_observed=Err("rustc_wrapper_render_unavailable");
                if family_rendered {family_comparison=Some(Err("family_command_render_unavailable"));}
            }
        }
    }
    if inspect_family_commands {
        if !family_rendered && let Some(Ok(observer))=family_comparison.as_ref() {
            let observer: std::rc::Rc<std::cell::RefCell<dyn crate::runtime::aquery_receipt::FamilyCommandObserver + '_>> = observer.clone();
            if root_terminal
                .observe(accepted.terminal().render_terminal_with_family(
                    None,
                    None,
                    None,
                    None,
                    Some(observer),
                ))
                .is_err()
            {
                family_comparison = Some(Err("family_command_render_unavailable"));
            }
        }
        let mut family_result = match family_comparison.take() {
            Some(Ok(comparison))=>std::rc::Rc::try_unwrap(comparison).map(|comparison|comparison.into_inner().finish())
                .unwrap_or_else(|_|serde_json::json!({"matched":false,"reason":"family_command_observer_held"})),
            Some(Err(reason))=>serde_json::json!({"matched":false,"reason":reason}),
            None=>serde_json::json!({"matched":false,"reason":"family_command_capture_unavailable"}),
        };
        if inspect_rustc_family {
            report["rustc_family_argv"] = family_result.as_object_mut().and_then(|row|row.remove("rustc_family_argv"))
                .unwrap_or_else(||serde_json::json!({"matched":false,"reason":"rustc_family_capture_unavailable"}));
        }
        if inspect_fixed_environment {
            report["canonical_fixed_environment_roles"] = family_result.as_object_mut()
                .and_then(|row| row.remove("canonical_fixed_environment_roles"))
                .unwrap_or_else(|| serde_json::json!({"matched":false,"reason":"fixed_roles_unavailable"}));
        }
        // Keep the family-command schema unchanged on the standalone argv pass.
        if let Some(paths) = family_result
            .as_object_mut()
            .and_then(|row| row.remove("cpp_configured_gcc_path_only"))
            && let Some(cpp) = report.get_mut("canonical_cpp_compile")
        {
            cpp["configured_gcc_path_only"] = paths;
        }
        report["family_command_argv"] = family_result;
    }
    drop(family_comparison);
    if let Some((fixture, capture)) = crate_root.as_ref().zip(bazel_crate_root) {
        report["rustc_crate_root"] = if report["configuration_pairs"].is_array()
            && report["edges_equal"].as_bool() == Some(true)
            && report["source_exec_paths"]["edges_equal"].as_bool() == Some(true)
        {
            if root_terminal.pending() {
                // No dirname, wrapper or family observer requested a render.
                drop(root_terminal.observe(accepted.terminal().render_terminal()));
            }
            fixture
                .compare(
                    root_terminal,
                    evaluation,
                    &bazel_graph,
                    &slug_graph,
                    &counterparts,
                    capture.coordinates,
                )
                .unwrap_or_else(|error| serde_json::json!({"matched": false, "error": error}))
        } else {
            serde_json::json!({"matched": false, "error": "complete edge pairing unavailable"})
        };
    }
    if let Some(capture) = bazel_wrapper {
        let proof = (|| {
            let mut capture = capture?;
            if report["configuration_pairs"].as_array().is_none()
                || report["edges_equal"].as_bool() != Some(true)
                || report["source_exec_paths"]["edges_equal"].as_bool() != Some(true)
            {
                return Err("rustc_wrapper_edge_pairing");
            }
            wrapper_request.ok_or("rustc_wrapper_selected_action")??;
            if capture.wants_contributors() {
                let result = (|| {
                    let request = rustc_crate_root::pinned_cache_mapper_pair_request(evaluation)?.with_contributor_words();
                    let mut observed = Err("rustc_cache_contributor_render");
                    drop(accepted.terminal().render_terminal_inner(None, Some((request, &mut observed)), None, None)
                        .map_err(|_| "rustc_cache_contributor_render")?);
                    observed
                })();
                capture.set_local_contributors(result);
            }
            capture.compare_with_evaluation(&bazel_graph, &slug_graph, &counterparts, wrapper_observed?, Some(evaluation))
        })();
        let mut proof = proof.unwrap_or_else(|reason|
            serde_json::json!({"matched": false, "reason": reason}));
        let execution_link = proof.as_object_mut().and_then(|row| row.remove("parameter_execution_link"));
        if inspect_parameter_execution_link {
            report["cache_rustc_parameter_execution_link"] = execution_link.unwrap_or_else(|| {
                serde_json::json!({"matched": false, "reason": "rustc_parameter_execution_link_unavailable"})
            });
        }
        if let Some(paths) = proof.as_object_mut().and_then(|row| row.remove("path_roles")) {
            report["cache_rustc_path_roles"] = paths;
        } else if path_roles_requested {
            report["cache_rustc_path_roles"] = serde_json::json!({
                "matched": false, "reason": proof["reason"].as_str().unwrap_or("rustc_wrapper_path_roles_unavailable"),
            });
        }
        if let Some(compiler) = proof.as_object_mut().and_then(|row| row.remove("compiler_word_role")) {
            report["cache_rustc_compiler_word_role"] = compiler;
        }
        if let Some(stdlib) = proof.as_object_mut().and_then(|row| row.remove("stdlib_search")) {
            report["cache_rustc_stdlib_search"] = stdlib;
        }
        if let Some(registration) = proof.as_object_mut().and_then(|row| row.remove("bound_source_graph")) {
            report["cache_rustc_bound_source_graph"] = registration;
        }
        if let Some(grammar) = proof.as_object_mut().and_then(|row| row.remove("logical_open_grammar")) {
            report["cache_rustc_open_word_grammar"] = grammar;
        }
        if let Some(words) = proof.as_object_mut().and_then(|row| row.remove("logical_words")) {
            report["cache_rustc_logical_words"] = words;
        } else if logical_words_requested {
            report["cache_rustc_logical_words"] = serde_json::json!({
                "matched": false,
                "reason": logical_words_status.and_then(Result::err).unwrap_or("rustc_logical_word_observation"),
            });
        }
        if contributors_requested {
            report["cache_rustc_contributor_groups"] = proof.as_object_mut().and_then(|row| row.remove("cache_contributors"))
                .unwrap_or_else(|| serde_json::json!({"matched": false, "reason": contributor_status.and_then(Result::err).unwrap_or("rustc_cache_contributor_pair")}));
        }
        report["cache_rustc_wrapper_arg_files"] = proof;
    }
    if inspect_cache_owner {
        use serde_json::json;

        let terminal = &report["selected_aquery_terminal"];
        let paired = &report["rustc_dirname_pair"];
        report["cache_rustc_toolchains"] = if !bootstrap || paired["matched"].as_bool() != Some(true) {
            json!({"status": "open", "reason": "paired_dirname"})
        } else if terminal["status"] != "observed"
            || terminal["cargo_callback"]["matched"].as_bool() != Some(true)
            || terminal["build_membership"]["matched"].as_bool() != Some(true)
            || terminal["rustc_dirname_binding"]["matched"].as_bool() != Some(true)
            || terminal["rustc_dirname_binding"]["ordinal"] != paired["slug_action"]
        {
            json!({"status": "open", "reason": "terminal_prerequisites"})
        } else if cache_owner["scope"] != "retained_owner_publication"
            || cache_owner["actions"] != json!(["rustc", "symlink"])
            || !cache_owner["toolchains"].as_array().is_some_and(|rows| rows.len() == 2)
        {
            json!({"status": "open", "reason": "owner_observation"})
        } else {
            json!({
                "status": "observed",
                "scope": "retained_action_toolchains",
                "declarations_sha256": cache_owner["declarations_sha256"].take(),
                "first_ordinal": cache_owner["first_ordinal"].take(),
                "rustc_ordinal": cache_owner["rustc_ordinal"].take(),
                "toolchains": cache_owner["toolchains"].take(),
            })
        };
    }
    if inspect_parameter_execution_link && report.get("cache_rustc_parameter_execution_link").is_none() {
        report["cache_rustc_parameter_execution_link"] = serde_json::json!({
            "matched": false, "reason": "rustc_parameter_execution_link_unavailable"
        });
    }
    if inspect_parameter_execution_link {
        report["cache_rustc_stage1_projection"] = stage1_cache_projection.unwrap_or_else(|| {
            serde_json::json!({"status":"open","reason":"render_unavailable"})
        });
    }
    if inspect_pinned_mapper {
        report["pinned_rust_file_mapper_inventory"] =
            pinned_rules_rust_file_mapper_inventory(evaluation)
                .unwrap_or_else(|reason| serde_json::json!({"matched": false, "refusal": reason}));
    }
    if inspect_cargo_provider_join {
        match pinned_cargo_provider_join(evaluation) {
            Ok((join, frame)) => {
                report["pinned_cargo_provider_join"] = join;
                report["pinned_cargo_operand_supplement"] = frame;
            }
            Err(reason) => {
                report["pinned_cargo_provider_join"] =
                    serde_json::json!({"matched": false, "refusal": reason});
            }
        }
    }
    if inspect_fixed_environment && native_text_bytes.as_ref().is_some_and(Result::is_ok) {
        report["bazel_native_environment_text_sha256"] =
            fixture["bazel_native_environment_text"]["sha256"].clone();
    }
    if root_requested || inspect_fixed_environment || dep_info.is_some() || crate_info.is_some() || cc_info.is_some() {
        report["bazel_graph_sha256"] = fixture["bazel_graph_sha256"].clone();
    }
    if let Some(index) = window {
        report["rustc_family_window"] = index.into();
        report["bazel_graph_sha256"] = fixture["bazel_graph_sha256"].clone();
        let encoded = report.to_string();
        assert!(encoded.len() <= 64 << 10);
        println!("\nSLUG_GENERATED_EDGE_REPORT {encoded}");
        let pin = if index == 0 {
            &fixture["rustc_family_commands"]["sha256"]
        } else {
            &fixture["rustc_family_windows"][index - 1]
        };
        assert_eq!(report["rustc_family_argv"]["sidecar_sha256"], *pin);
        assert_eq!(
            report["family_command_argv"]["sidecar_sha256"],
            fixture["family_commands"]["sha256"]
        );
    } else {
        println!("\nSLUG_GENERATED_EDGE_REPORT {report}");
    }
    if let Some(error) = error {
        panic!("{error}");
    }
    if bootstrap {
        assert_eq!(
            report["edges_equal"].as_bool(),
            Some(true),
            "bootstrap generated artifact or workspace status membership differs"
        );
        assert_eq!(
            report["source_exec_paths"]["edges_equal"].as_bool(),
            Some(true),
            "bootstrap declared source execution-path membership differs"
        );
    }
    if inspect_cargo_provider_join {
        assert_eq!(
            report["pinned_cargo_provider_join"]["matched"].as_bool(),
            Some(true),
            "pinned Cargo provider File join refused"
        );
    }

    if window.is_some() {
        assert!(shared_fixture.is_none());
        return Some(accepted);
    }
    if check_retained_cargo_normalized || dep_info.is_some() || crate_info.is_some() || cc_info.is_some() {
        let paired_aquery = || dep_info::PairedAquery {
            evaluation,
            bazel: &bazel_graph,
            slug: &slug_graph,
            bazel_tokens: &bazel_tokens,
            counterparts: &counterparts,
            proof: &report,
            bazel_files: dep_files.as_ref().unwrap(),
        };
        let paired = dep_info.as_ref().zip(dep_rows.as_ref()).map(|(dep_info, rows)| {
            dep_info.pair(rows, paired_aquery())
        });
        let paired_crate = crate_info.as_ref().zip(crate_rows.as_ref()).map(|(crate_info, rows)| {
            crate_info.pair(rows, paired_aquery())
        });
        let paired_cc = cc_info.as_ref().zip(cc_rows.as_ref()).map(|(cc_info, rows)| {
            cc_info.pair(rows, paired_aquery())
        });
        // The cross-system pairing precedes retirement of its projections.
        // DepInfo keeps only its existing admitted handles and bounded rows.
        drop(rustc_inputs);
        let projections = (
            bazel_graph, slug_graph, bazel_tokens,
            slug_tokens, counterparts, report, dep_files, dirname_stream,
            file_write_bytes, crate_root,
        );
        if check_retained_cargo_normalized {
            // Move the very same accepted evaluation into the ordinary Cargo
            // terminal render. The preparation callback cannot start a command.
            drop(projections);
            cargo_build_script_qualification::check_bootstrap_aquery(fixture, |_| accepted);
        } else {
            // Preserve the prior standalone DepInfo retirement order.
            drop((accepted, projections));
        }
        // Both preceding Aquery uses have retired before any later Cquery.
        if crate_info.is_some() || cc_info.is_some() {
            let dep = dep_info.as_ref().zip(paired).and_then(|(origin, paired)| {
                match paired {
                    Ok(paired) => Some((origin, paired)),
                    Err(reason) => { origin.report_open(reason); None }
                }
            });
            let crate_pair = crate_info.as_ref().zip(paired_crate).and_then(|(origin, paired)| {
                match paired {
                    Ok(paired) => Some((origin, paired)),
                    Err(reason) => { origin.report_open(reason); None }
                }
            });
            let cc_pair = cc_info.as_ref().zip(paired_cc).and_then(|(origin, paired)| {
                match paired {
                    Ok(paired) => Some((origin, paired)),
                    Err(reason) => { origin.report_open(reason); None }
                }
            });
            let dep_origin = dep.as_ref().map(|(origin, _)| *origin);
            let crate_origin = crate_pair.as_ref().map(|(origin, _)| *origin);
            let cc_origin = cc_pair.as_ref().map(|(origin, _)| *origin);
            if dep_origin.is_some() || crate_origin.is_some() || cc_origin.is_some() {
                if let Err(reason) = dep_info::with_cquery(shared_fixture.as_ref().unwrap(), |evaluation| {
                    if let Some((origin, paired)) = dep
                        && let Err(reason) = paired.compare(evaluation)
                    {
                        origin.report_open(reason);
                    }
                    if let Some((origin, paired)) = crate_pair
                        && let Err(reason) = paired.compare(evaluation)
                    {
                        origin.report_open(reason);
                    }
                    if let Some((origin, paired)) = cc_pair
                        && let Err(reason) = paired.compare(evaluation)
                    {
                        origin.report_open(reason);
                    }
                }) {
                    if let Some(origin) = dep_origin {
                        origin.report_open(reason);
                    }
                    if let Some(origin) = crate_origin {
                        origin.report_open(reason);
                    }
                    if let Some(origin) = cc_origin {
                        origin.report_open(reason);
                    }
                }
            }
        } else if let Some((dep_info, paired)) = dep_info.as_ref().zip(paired)
            && let Err(reason) = paired.and_then(|paired| {
                paired.finish(shared_fixture.as_ref().unwrap())
            })
        {
            dep_info.report_open(reason);
        }
    }
    if check_retained_cargo_normalized {
        // The individual positive reports remain mandatory at qualification.
        println!("SLUG_INSTALLED_RETAINED_STAGE0_COMPLETED {}", serde_json::json!({
            "cargo": check_retained_cargo_normalized,
            "cquery_cutoff": false,
            "dep_info": dep_info.is_some(),
        }));
    }
    None
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn pinned_cargo_action(
    evaluation: &BuildCommandEvaluation,
) -> Result<(u32, &slug_analysis_v2::ConfiguredAction), &'static str> {
    let owner = CanonicalLabel::parse(cargo_build_script_fields::OWNER).unwrap();
    let mut candidates = evaluation
        .analyses()
        .flat_map(|configured| configured.actions())
        .enumerate()
        .filter(|(_, action)| {
            let label = action.context().owner().label();
            label.package().repo().is_root()
                && same_label(label, &owner)
                && action.spawn_spec().is_some_and(|spawn| {
                    spawn.mnemonic() == cargo_build_script_fields::FAMILY
                })
        });
    let (ordinal, action) = candidates.next().ok_or("missing_cargo_action")?;
    if candidates.next().is_some() {
        return Err("ambiguous_cargo_action");
    }
    let ordinal = u32::try_from(ordinal).map_err(|_| "cargo_action_ordinal")?;
    Ok((ordinal, action))
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn pinned_cargo_provider_join(
    evaluation: &BuildCommandEvaluation,
) -> Result<(serde_json::Value, serde_json::Value), &'static str> {
    let (ordinal, action) = pinned_cargo_action(evaluation)?;
    let metrics = crate::runtime::aquery_receipt::check_cargo_provider_file_join(
        evaluation, action, ordinal,
    )?;
    Ok(cargo_provider_reports(ordinal, metrics))
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn cargo_provider_reports(
    ordinal: u32,
    [visits, bytes, wire_visits, wire_bytes]: [usize; 4],
) -> (serde_json::Value, serde_json::Value) {
    (
        serde_json::json!({
            "matched": true,
            "action": ordinal,
            "input_route": "child_occurrence",
            "swapped_pair_refused": true,
        }),
        serde_json::json!({
            "action": ordinal,
            "visits": visits,
            "bytes": bytes,
            "wire_visits": wire_visits,
            "wire_bytes": wire_bytes,
            "one_short_rolled_back": true,
        }),
    )
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn compare_literal_file_write_fields(
    evaluation: &BuildCommandEvaluation,
    counterparts: &[usize],
    captures: bazel::FileWriteCapture,
) -> Result<serde_json::Value, String> {
    use std::collections::BTreeMap;

    use slug_analysis_v2::ConfiguredActionView;
    use slug_build_api_v2::ActionKind;
    use slug_build_api_v2::ActionOutputKind;

    let captures = match captures {
        Ok(fields) => fields,
        Err((ordinal, error)) => {
            return Ok(serde_json::json!({
                "matched": false,
                "error": error,
                "bazel_action": ordinal,
                "slug_action": ordinal.and_then(|ordinal| counterparts.get(ordinal)),
            }));
        }
    };
    let mut by_counterpart = BTreeMap::new();
    let includes_empty = captures.includes_empty;
    for (ordinal, fields) in captures.fields {
        let right = *counterparts
            .get(ordinal)
            .ok_or("Bazel FileWrite lacks a paired action")?;
        if by_counterpart.insert(right, fields).is_some() {
            return Err("multiple Bazel FileWrite actions pair with one Slug action".into());
        }
    }
    let count = by_counterpart.len();
    for (ordinal, action) in evaluation
        .analyses()
        .flat_map(|node| node.actions())
        .enumerate()
    {
        let spec: &slug_build_api_v2::ActionSpec = action;
        let ActionKind::Write {
            content,
            is_executable,
        } = spec.kind()
        else {
            continue;
        };
        if spec.mnemonic() != "FileWrite" || (content.is_empty() && !includes_empty) {
            continue;
        }
        let view = ConfiguredActionView::from_configured_action(action)?;
        crate::runtime::file_write_aquery_text::validate_file_write_query_context(&view)?;
        if view.output().kind() != ActionOutputKind::File {
            return Err("literal Slug FileWrite must declare a regular file".into());
        }
        let fields = by_counterpart.remove(&ordinal);
        let comparison = fields.as_ref().map_or_else(
            || Err("a Slug literal FileWrite has no paired Bazel content"),
            |fields| fields.compare(content, *is_executable, view.execution_platform().label()),
        );
        if let Err(error) = comparison {
            let owner = view.owner().label().to_string();
            let output = view.output().path();
            if owner.len() > inventory::MAX_PATH_BYTES || output.len() > inventory::MAX_PATH_BYTES {
                return Err("literal FileWrite mismatch identity exceeds its byte bound".into());
            }
            return Ok(serde_json::json!({
                "matched": false,
                "error": error,
                "first_mismatch": {
                    "slug_action": ordinal,
                    "owner": owner,
                    "output": output,
                    "bazel": fields.as_ref().and_then(|fields| file_write_body_summary(fields.contents())),
                    "slug": file_write_body_summary(content),
                },
            }));
        }
    }
    if count == 0 || !by_counterpart.is_empty() {
        return Err("Bazel and Slug lack a complete literal FileWrite pairing".into());
    }
    Ok(serde_json::json!({
        "matched": true,
        "mnemonic": "FileWrite",
        "scope": if includes_empty { "scalar content" } else { "nonempty scalar content" },
        "paired_actions": count,
        "action_key_compared": false,
        "action_key_deferral": "FileWrite exact Bazel ActionKey projection is deferred to M9",
    }))
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn file_write_body_summary(contents: &str) -> Option<serde_json::Value> {
    use sha2::Digest;
    use sha2::Sha256;

    // The retained strings widen Bazel's internal bytes one-to-one.
    let bytes = repo_mapping::latin1_bytes(contents).ok()?;
    Some(serde_json::json!({
        "bytes": bytes.len(),
        "sha256": format!("{:x}", Sha256::digest(&bytes)),
    }))
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn literal_file_write_summary_commits_logical_bytes() {
    use sha2::Digest;
    use sha2::Sha256;

    let body = file_write_body_summary("Ã©\r\n").unwrap();
    assert_eq!(body["bytes"], 4);
    assert_eq!(
        body["sha256"],
        format!("{:x}", Sha256::digest(b"\xc3\xa9\r\n"))
    );
    assert!(file_write_body_summary("雪").is_none());
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
#[ignore = "requires the installed Stage 0 bootstrap profile, no REAPI endpoint"]
fn installed_bootstrap_resolves_input_drift_producer() {
    use serde_json::json;
    use sha2::Digest;
    use sha2::Sha256;

    const MAX_ACTIONS: usize = 4096;
    let fixture = fixture::manifest();
    let digest = |name: &str| {
        fixture.get(name).map(|value| {
            let text = value
                .as_str()
                .expect("producer witness digest must be text");
            let mut result = [0; 32];
            hex::decode_to_slice(text, &mut result).expect("invalid producer witness SHA-256");
            assert_eq!(
                text,
                hex::encode(result),
                "noncanonical producer witness SHA-256"
            );
            result
        })
    };
    let index = |name: &str, min: usize, max: usize| {
        fixture.get(name).map(|value| {
            let index = value
                .as_u64()
                .and_then(|value| usize::try_from(value).ok())
                .filter(|index| (min..=max).contains(index))
                .expect("producer witness count or ordinal exceeds its bound");
            index
        })
    };
    let expected = digest("producer_sha256").expect("missing requested producer_sha256");
    let prior_count = index("prior_plan_count", 1, MAX_ACTIONS);
    let prior_ordinal = index("prior_plan_ordinal", 0, MAX_ACTIONS - 1);
    let prior_order = digest("prior_producer_order_sha256");
    // A retired execution receipt can require the complete ordered plan in
    // addition to the unique producer match. Ordinary lookup stays advisory.
    let require_prior_plan = fixture.get("require_prior_plan").map_or(false, |value| {
        value
            .as_bool()
            .expect("require_prior_plan must be a boolean")
    });
    if require_prior_plan {
        assert!(
            prior_count.is_some() && prior_ordinal.is_some() && prior_order.is_some(),
            "strict producer lookup requires exact prior count, ordinal and order"
        );
    }
    if let Some((ordinal, count)) = prior_ordinal.zip(prior_count) {
        assert!(
            ordinal < count,
            "prior producer ordinal is outside its plan"
        );
    }

    let accepted = fixture::prepared_bootstrap_aquery(&fixture);
    let evaluation = accepted.terminal().evaluation.as_ref().as_ref().unwrap();
    let plan = evaluation.requested_action_prerequisites().unwrap();
    let count = plan.actions().len();
    let mut report = json!({
        "active_plan_count": count,
        "active_plan_ordinal": null,
        "active_producer_order_sha256": null,
        "matched_occurrences": null,
        "prior_plan_count_matches": prior_count.map(|prior| prior == count),
        "prior_plan_ordinal_matches": null,
        "prior_producer_order_matches": null,
        "producer_sha256": hex::encode(expected),
    });
    if count > MAX_ACTIONS {
        report["refusal"] = json!("action_limit");
        println!("\nSLUG_BOOTSTRAP_PRODUCER {report}");
        panic!("producer lookup exceeds its action bound");
    }

    let inspect = |legacy_format| {
        let mut enc = [0; 64];
        let mut last_match = None;
        let mut matches = 0usize;
        let mut order = Sha256::new();
        order.update(b"[");
        for (ordinal, step) in plan.actions().iter().enumerate() {
            let digest = step
                .bootstrap_producer_sha256_for_diagnostic(legacy_format)
                .expect("bounded producer identity");
            if digest == expected {
                matches += 1;
                last_match = Some(ordinal);
            }
            if ordinal != 0 {
                order.update(b",");
            }
            // Same compact JSON array encoded by the public bootstrap checkpoint.
            hex::encode_to_slice(digest, &mut enc).unwrap();
            order.update(b"\"");
            order.update(enc);
            order.update(b"\"");
        }
        order.update(b"]");
        let order: [u8; 32] = order.finalize().into();
        (matches, last_match, order)
    };
    let current = inspect(false);
    let (matches, last_match, order) = if current.0 == 0 {
        let legacy = inspect(true);
        if legacy.0 == 0 { current } else { legacy }
    } else {
        current
    };
    report["active_producer_order_sha256"] = json!(hex::encode(order));
    report["prior_producer_order_matches"] = json!(prior_order.map(|prior| prior == order));
    report["matched_occurrences"] = json!(matches);
    if matches != 1 {
        report["refusal"] = json!(if matches == 0 {
            "not_found"
        } else {
            "ambiguous"
        });
        println!("\nSLUG_BOOTSTRAP_PRODUCER {report}");
        panic!("expected a unique exact producer fingerprint");
    }
    let plan_ordinal = last_match.unwrap();
    report["active_plan_ordinal"] = json!(plan_ordinal);
    report["prior_plan_ordinal_matches"] = json!(prior_ordinal.map(|prior| prior == plan_ordinal));
    if require_prior_plan {
        if prior_count != Some(count)
            || prior_ordinal != Some(plan_ordinal)
            || prior_order != Some(order)
        {
            report["refusal"] = json!("prior_plan_coordinate_mismatch");
            println!("\nSLUG_BOOTSTRAP_PRODUCER {report}");
            panic!("the unique producer is outside the attested ordered plan coordinate");
        }
        report["prior_plan_coordinate_verified"] = json!(true);
    }

    let action = plan.actions()[plan_ordinal].action();
    let owner = action.context().owner();
    let owner_label = owner.label().to_string();
    let mut declaration = evaluation
        .analyses()
        .filter(|node| node.configured_target_key() == Some(owner))
        .flat_map(|node| node.actions().iter().enumerate())
        .filter_map(|(ordinal, candidate)| std::ptr::eq(action, candidate).then_some(ordinal));
    let action_ordinal = declaration.next().expect("missing owning declaration");
    assert!(declaration.next().is_none(), "duplicate owning declaration");
    assert!(owner_label.len() <= 4096 && action.mnemonic().len() <= 256);
    assert!(action.outputs().len() <= 64);
    let mut output_bytes = 0;
    let outputs = action
        .outputs()
        .iter()
        .map(|output| {
            output_bytes += output.path().len();
            assert!(output.path().len() <= 4096 && output_bytes <= 16 * 1024);
            json!({
                "path": output.path(),
                "kind": format!("{:?}", output.kind()),
                "metadata": format!("{:?}", output.metadata()),
            })
        })
        .collect::<Vec<_>>();
    report["owner_ordinal"] = json!(action_ordinal);
    report["owner"] = json!(owner_label);
    report["configuration_kind"] = json!(format!("{:?}", owner.configuration().kind()));
    report["mnemonic"] = json!(action.mnemonic());
    report["outputs"] = json!(outputs);
    if require_prior_plan {
        let mut generated = Vec::new();
        let mut bytes = 0;
        let mut truncated = false;
        for input in plan.actions()[plan_ordinal].inputs() {
            let Some(producer_ordinal) = input.producer() else {
                continue;
            };
            assert!(
                producer_ordinal < plan_ordinal,
                "input producer must precede its consumer"
            );
            let producer = plan.actions()[producer_ordinal].action();
            let path = input.artifact().path();
            let owner = producer.context().owner().label().to_string();
            let size = path.len() + owner.len() + producer.mnemonic().len();
            if generated.len() == 64 || bytes + size > 16 * 1024 {
                truncated = true;
                break;
            }
            bytes += size;
            generated.push(json!({
                "path": path, "producer_plan_ordinal": producer_ordinal,
                "producer_owner": owner, "producer_mnemonic": producer.mnemonic(),
            }));
        }
        report["generated_inputs"] = json!(generated);
        report["generated_inputs_truncated"] = json!(truncated);
    }
    let selected = evaluation.action_prerequisites(owner, action_ordinal);
    report["selected_action_chain_count"] =
        json!(selected.as_ref().ok().map(|plan| plan.actions().len()));
    if let Err(error) = selected {
        report["selected_action_chain_refusal"] =
            json!(error.chars().take(256).collect::<String>());
    }
    println!("\nSLUG_BOOTSTRAP_PRODUCER {report}");
}


/// An independent declared fixed-map comparison over the authenticated fixture.
/// Its optional diagnostics never revise the ordinary graph receipt or its
/// authored order. Digests retain exact strings and distinguish empty values.
#[cfg(feature = "installed-cquery-diagnostic")]
mod fixed_environment {
    use std::collections::BTreeMap;

    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use slug_analysis_v2::{
        ConfiguredAction, ConfiguredCppCompileActionView, ConfiguredSpawnActionView,
        ConfiguredSymlinkActionView, ConfiguredSolibActionView, ConfiguredBuildInfoActionView,
    };
    use slug_build_api_v2::{ActionKind, ActionOutput, ActionOutputKind, ActionOutputMetadata,
        ActionSpec, AnalysisArtifact, AnalysisConfiguredTargetKey,
        BuildInfoTransformKind, RunfilesSupportActionSpec, RunfilesSymlinkMode, SymlinkTarget};
    use slug_configuration_v2::CanonicalStringMap;
    use slug_configuration_v2::RetainedActionEnvironment;

    use super::{BuildCommandEvaluation, bazel, edges, inventory, repo_mapping};

    // The same field and text envelope as the existing selected Spawn
    // comparator. It applies independently to each side's entire roster.
    const MAX_FIELDS: usize = super::cargo_build_script_fields::MAX_FIELDS;
    const MAX_BYTES: usize = super::cargo_build_script_fields::MAX_FIELD_BYTES;
    type Reason = &'static str;

    struct Allowance {
        fields: usize,
        bytes: usize,
        exhausted: bool,
    }

    impl Default for Allowance {
        fn default() -> Self {
            Self {
                fields: MAX_FIELDS,
                bytes: MAX_BYTES,
                exhausted: false,
            }
        }
    }

    impl Allowance {
        fn take(&mut self, fields: usize, bytes: usize) -> Result<(), Reason> {
            if self.exhausted || fields > self.fields || bytes > self.bytes {
                self.exhausted = true;
                return Err("fixed_environment_limit");
            }
            self.fields -= fields;
            self.bytes -= bytes;
            Ok(())
        }
    }

    #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
    #[repr(u8)]
    enum NativeClass {
        #[default]
        Unproved,
        ArtifactSymlink,
        ExecutableSymlink,
        RunfilesTree,
        SourceManifest,
        RepoManifest,
        TreeFixedMap,
        SolibPathKey,
        BuildInfoStableKey,
        BuildInfoVolatileKey,
    }

    impl NativeClass {
        fn matches_spec(self, action: &ActionSpec) -> bool {
            let [output] = action.outputs() else { return false };
            match self {
                Self::ArtifactSymlink | Self::ExecutableSymlink => {
                    action.symlink_spec().is_some_and(|spec| {
                        spec.output() == output && output.kind() == ActionOutputKind::File
                            && matches!(spec.target(), SymlinkTarget::Artifact {
                                require_executable, use_exec_root_for_source: false, ..
                            } if *require_executable == (self == Self::ExecutableSymlink))
                    })
                }
                Self::RunfilesTree => {
                    matches!(action.runfiles_support_spec(),
                        Some(RunfilesSupportActionSpec::RunfilesTree { support, output: tree })
                        if tree == output && output.kind() == ActionOutputKind::RunfilesTree
                            && matches!(&support.tree, AnalysisArtifact::Derived { output: artifact, .. }
                                if artifact == tree))
                }
                Self::Unproved | Self::SourceManifest | Self::RepoManifest | Self::TreeFixedMap | Self::SolibPathKey | Self::BuildInfoStableKey | Self::BuildInfoVolatileKey => {
                    false
                }
            }
        }

        fn index(self) -> Option<usize> {
            match self {
                Self::ArtifactSymlink => Some(0),
                Self::ExecutableSymlink => Some(1),
                Self::RunfilesTree => Some(2),
                Self::Unproved | Self::SourceManifest | Self::RepoManifest | Self::TreeFixedMap | Self::SolibPathKey | Self::BuildInfoStableKey | Self::BuildInfoVolatileKey => {
                    None
                }
            }
        }
    }

    // Pinned Bazel 9.2: ActionKeyComputer#getKey appends the selected
    // PlatformInfo, action exec properties, then ACTION_KEY_UNIQUIFIER.
    // SymlinkAction and RunfilesTreeAction override platform to
    // EMPTY_PLATFORM_INFO and return no exec properties. Its exact
    // PlatformInfo#addTo body uses ConstraintCollection#addToFingerprint;
    // Fingerprint.addString writes protobuf string length and UTF-8 bytes.
    // A nonzero key uniquifier, different inputPath, or different action
    // class does not match this exact digest. In particular each pinned
    // CommandAction key starts with a distinct own GUID or UUID.
    const SYMLINK_GUID: &str = "7f4fab4d-d0a7-4f0f-8649-1d0337a21fee";
    const INTERNAL_PLATFORM: &str = "@@bazel_tools//tools:internal_platform";

    fn bazel_native_action_key(guid: Option<&str>) -> String {
        fn string(hash: &mut Sha256, text: &str) {
            assert!(text.len() < 128); // these two pinned protobuf strings
            hash.update([text.len() as u8]);
            hash.update(text.as_bytes());
        }
        let mut hash = Sha256::new();
        if let Some(guid) = guid { string(&mut hash, guid); }
        append_empty_platform(&mut hash);
        hex::encode(hash.finalize())
    }

    fn append_empty_platform(hash: &mut Sha256) {
        hash.update([1]); // execution platform present
        hash.update([INTERNAL_PLATFORM.len() as u8]);
        hash.update(INTERNAL_PLATFORM.as_bytes());
        hash.update([0, 0]); // no constraint parent, zero constraint settings
        hash.update([1, 0]); // non-null empty remoteExecutionProperties
        hash.update([0, 0, 0, 0]); // platform exec properties, flags, required settings, allowed toolchains
        hash.update([0, 0]); // checkToolchainTypes false, missing-toolchain message absent
        hash.update([0, 0]); // action exec properties and key uniquifier
    }

    // Bazel 9.2 SolibSymlinkAction.computeKey hashes precisely the two
    // exec paths, then the same EMPTY_PLATFORM_INFO and empty properties.
    // Borrow the already-metered portable Solib pair's path components.
    // ASCII ensures Bazel internal path strings and JSON bytes agree.
    fn solib_path_key(output: &[&str], input: &[&str]) -> Option<[u8; 32]> {
        fn path(hash: &mut Sha256, components: &[&str]) -> Option<()> {
            if components.is_empty() || components.iter().any(|part|
                part.is_empty() || !part.is_ascii() || part.contains('/') || matches!(*part,"."|"..")) {
                return None;
            }
            let mut len=components.iter().try_fold(components.len()-1,|n,part|n.checked_add(part.len()))?;
            if len>inventory::MAX_PATH_BYTES{return None;}
            // Fingerprint.addPath -> protobuf writeStringNoTag.
            while len>=128 {hash.update([(len as u8)|0x80]);len>>=7;}
            hash.update([len as u8]);
            for (index,part) in components.iter().enumerate() {
                if index!=0 {hash.update(b"/");}
                hash.update(part.as_bytes());
            }
            Some(())
        }
        let mut hash=Sha256::new();
        path(&mut hash,output)?;
        path(&mut hash,input)?;
        append_empty_platform(&mut hash);
        Some(hash.finalize().into())
    }

    pub(super) fn proved_solib_path_key(raw:&Value, output:&[&str], input:&[&str], work:&mut usize)->bool {
        if raw["mnemonic"].as_str()!=Some("SolibSymlink")
            || !matches!(raw.get("discoversInputs"),None|Some(Value::Bool(false)))
            || raw.get("unresolvedSymlinkTarget").is_some()
            || raw.get("arguments").is_some_and(|v|v.as_array().is_none_or(|rows|!rows.is_empty()))
            || raw["outputIds"].as_array().is_none_or(|rows|rows.len()!=1 || rows[0]!=raw["primaryOutputId"])
        {return false;}
        let quote=output.iter().chain(input).try_fold(2usize,|n,part|
            n.checked_add(1+part.len().div_ceil(64)));
        let Some(left)=quote.and_then(|quote|work.checked_sub(quote)) else{return false;};
        *work=left;
        let Some(actual)=solib_path_key(output,input) else{return false;};
        let mut expected=[0u8;32];
        raw["actionKey"].as_str().is_some_and(|text|text.len()==64
            && text.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))
            && hex::decode_to_slice(text,&mut expected).is_ok() && actual==expected)
    }

    // Pinned Bazel 9.2 binary SHA 7668a95db1250f12c40407251e4e203b4ec8bf39bc495d2f485b2d8c99048694
    // contains callback source SHA 72cc98ddc39e4c7c66d23541c7b18e10b70fde6008e2883144554b7487e97514
    // and bundled exports ZIP SHA 2886c0e11cff540993e774e55f1bc1e5d1dff3c298e9498a46f9795bbd16e72f.
    // ConfiguredRuleClassProvider.BundledFileSystem.getDigest hashes the UTF-8
    // absolute virtual path /virtual_builtins_bzl/<member>. BzlLoadFunction folds
    // the 14 modules and 14 ordered load edges from exports.bzl into
    // b18c6d6c285e248c230bf72deb29c34096852abf56327479ef422bf261c64717.
    // The callback has no loads. Its module digest combines the source SHA
    // and this builtins digest. Require the exact ordinary ActionKey and
    // pinned action owner with paired status/template roles.
    const BUILD_INFO_MODULE: [u8;32] = [235, 96, 83, 16, 76, 236, 104, 67, 132, 179, 170, 235, 251, 9, 167, 40, 35, 73, 76, 69, 190, 166, 137, 93, 123, 24, 235, 132, 129, 6, 87, 237];

    fn build_info_host_key(platform:&str,volatile:bool)->Option<[u8;32]> {
        // PlatformInfo.addTo serializes declaration-order constraint settings.
        // Pinned platforms1.1.0 host/extension.bzl yields CPU then OS on
        // this verified x86_64 Linux host, no parent or exec properties.
        let constraints=match platform {
            "@@platforms//host:host"=>["@@platforms//cpu:cpu","@@platforms//cpu:x86_64","@@platforms//os:os","@@platforms//os:linux"],
            "@@platforms+//host:host"=>["@@platforms+//cpu:cpu","@@platforms+//cpu:x86_64","@@platforms+//os:os","@@platforms+//os:linux"],
            _=>return None,
        };
        fn string(hash:&mut Sha256,text:&str) {
            assert!(text.len()<128);
            hash.update([text.len() as u8]);hash.update(text.as_bytes());
        }
        let mut hash=Sha256::new();
        string(&mut hash,"7e4657a6-dd09-435e-9423-51d4846aad4a");
        hash.update([u8::from(volatile)]);
        hash.update(BUILD_INFO_MODULE);
        hash.update([1]);string(&mut hash,platform);
        hash.update([0,2]); // no parent, two constraint settings
        for constraint in constraints {string(&mut hash,constraint);}
        hash.update([1,0,0,0,0,0,0,1]); // empty properties/settings, default missing-toolchain message
        string(&mut hash,"For more information on platforms or toolchains see https://bazel.build/concepts/platforms-intro.");
        hash.update([0,0]); // action owner properties and key uniquifier
        Some(hash.finalize().into())
    }

    pub(super) fn build_info_owner_role(owner: &str) -> bool {
        owner == "@@bazel_tools//tools/build_defs/build_info:cc_build_info"
    }

    pub(super) fn build_info_output_role(path:&str,volatile:bool)->bool {
        path.rsplit('/').next()==Some(if volatile {"volatile_file.h"}else{"non_volatile_file.h"})
    }

    pub(super) fn build_info_template_role(path:&[&str])->Option<usize> {
        match path {
            ["external","bazel_tools","tools","build_defs","build_info","templates","non_volatile_file.h.template"]=>Some(0),
            ["external","bazel_tools","tools","build_defs","build_info","templates","volatile_file.h.template"]=>Some(1),
            _=>None,
        }
    }

    pub(super) fn proved_build_info_host_key(raw:&Value,volatile:bool,work:&mut usize)->bool {
        if raw["mnemonic"].as_str()!=Some("TranslateBuildInfo")
            || !matches!(raw.get("discoversInputs"),None|Some(Value::Bool(false)))
            || raw.get("unresolvedSymlinkTarget").is_some()
            || raw.get("arguments").is_some_and(|v|v.as_array().is_none_or(|rows|!rows.is_empty()))
            || raw.get("executionInfo").is_some_and(|v|v.as_array().is_none_or(|rows|!rows.is_empty()))
            || raw["outputIds"].as_array().is_none_or(|rows|rows.len()!=1||rows[0]!=raw["primaryOutputId"])
        {return false;}
        let Some(left)=work.checked_sub(32) else{return false;};
        *work=left;
        let Some(actual)=raw["executionPlatform"].as_str().and_then(|label|build_info_host_key(label,volatile)) else{return false;};
        let mut expected=[0u8;32];
        raw["actionKey"].as_str().is_some_and(|text|text.len()==64
            && text.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))
            && hex::decode_to_slice(text,&mut expected).is_ok() && actual==expected)
    }

    pub(super) struct NativeKeys {
        symlink: String,
        runfiles_tree: String,
    }

    impl NativeKeys {
        pub(super) fn new() -> Self {
            Self {
                symlink: bazel_native_action_key(Some(SYMLINK_GUID)),
                runfiles_tree: bazel_native_action_key(None),
            }
        }

        pub(super) fn is_executable_symlink(&self, action: &Value) -> bool {
            self.classify(action) == NativeClass::ExecutableSymlink
        }

        fn classify(&self, action: &Value) -> NativeClass {
            // The broad graph's ordinary producer and owner pairing is
            // independent of this exact class certificate. These classes
            // each have one primary output and no discovery/command words.
            if !matches!(action.get("discoversInputs"), None | Some(Value::Bool(false)))
                || action.get("unresolvedSymlinkTarget").is_some()
                || action.get("arguments").is_some_and(|value| value.as_array().is_none_or(|rows| !rows.is_empty()))
                || action["outputIds"].as_array().is_none_or(|rows| rows.len() != 1
                    || rows[0].as_u64().is_none_or(|id| id == 0)
                    || rows[0] != action["primaryOutputId"])
            {
                return NativeClass::Unproved;
            }
            match (action["mnemonic"].as_str(), action["actionKey"].as_str()) {
                (Some("Symlink"), Some(key)) if key == self.symlink => NativeClass::ArtifactSymlink,
                (Some("ExecutableSymlink"), Some(key)) if key == self.symlink => NativeClass::ExecutableSymlink,
                (Some("RunfilesTree"), Some(key)) if key == self.runfiles_tree => NativeClass::RunfilesTree,
                _ => NativeClass::Unproved,
            }
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct FixedMap {
        count: usize,
        keys: [u8; 32],
        values: [u8; 32],
        order: Option<[u8; 32]>,
        native: NativeClass,
    }
    // The one-byte class certificate fits the prior row's alignment padding.
    const _: () = assert!(std::mem::size_of::<FixedMap>() <= 112);

    fn framed(hash: &mut Sha256, text: &str) {
        // All text has already been debited from the 4 MiB bound.
        hash.update((text.len() as u32).to_be_bytes());
        hash.update(text.as_bytes());
    }

    fn values(rows: &[(&str, &str)]) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"slug.stage103.fixed-environment.values\0v1");
        hash.update((rows.len() as u32).to_be_bytes());
        for (key, value) in rows {
            framed(&mut hash, key);
            framed(&mut hash, value);
        }
        hash.finalize().into()
    }

    impl FixedMap {
        fn capture<'a>(
            rows: impl ExactSizeIterator<Item = Result<(&'a str, &'a str), Reason>>,
            allowance: &mut Allowance,
            retain_order: bool,
        ) -> Result<Self, Reason> {
            let count = rows.len();
            allowance.take(count, 0)?;
            // At most MAX_FIELDS borrowed pairs, one action at a time.
            let mut sorted = Vec::new();
            sorted
                .try_reserve_exact(count)
                .map_err(|_| "fixed_environment_storage")?;
            for row in rows {
                let (key, value) = row?;
                let bytes = key
                    .len()
                    .checked_add(value.len())
                    .ok_or("fixed_environment_limit")?;
                allowance.take(0, bytes)?;
                if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
                    return Err("invalid_fixed_environment_pair");
                }
                sorted.push((key, value));
            }
            if sorted.len() != count {
                return Err("fixed_environment_count");
            }
            let order = retain_order.then(|| values(&sorted));
            sorted.sort_unstable_by(|left, right| left.0.cmp(right.0));
            if sorted.windows(2).any(|pair| pair[0].0 == pair[1].0) {
                return Err("duplicate_fixed_environment_key");
            }
            let mut keys = Sha256::new();
            keys.update(b"slug.stage103.fixed-environment.keys\0v1");
            keys.update((count as u32).to_be_bytes());
            for (key, _) in &sorted {
                framed(&mut keys, key);
            }
            Ok(Self {
                count,
                keys: keys.finalize().into(),
                values: values(&sorted),
                order,
                native: NativeClass::Unproved,
            })
        }

        fn compare(self, other: Self) -> Result<(), Reason> {
            if self.count != other.count || self.keys != other.keys {
                return Err("fixed_environment_keys_differ");
            }
            if self.values != other.values {
                // A differing value may contain a generated path. Only an
                // independent typed role could normalize a specific range.
                return Err("fixed_environment_value_unresolved");
            }
            Ok(())
        }
    }

    // ActionGraphDump uses an empty client. CppCompileAction.getEffectiveEnvironment
    // inserts fixed declarations, then PWD on Linux, then toolchain entries.
    // Replacing either key leaves its insertion position unchanged. Borrow final
    // values from the same expansion even when a feature has overwritten them.
    fn capture_cpp_fixed(
        environment: &RetainedActionEnvironment,
        requirements: &CanonicalStringMap,
        effective: &CanonicalStringMap,
        allowance: &mut Allowance,
    ) -> Result<FixedMap, Reason> {
        let mut declared = environment.declared_fixed();
        if cfg!(target_os = "linux")
            && declared.len() == 1
            && let Some((path_key @ "PATH", _)) = declared.next()
            && requirements.get("requires-darwin").is_none()
            && effective.iter().len() == 2
            && let (Some(path), Some(pwd)) = (effective.get(path_key), effective.get("PWD"))
        {
            return FixedMap::capture(
                [Ok((path_key, path)), Ok(("PWD", pwd))].into_iter(),
                allowance,
                true,
            );
        }
        FixedMap::capture(effective.iter().map(Ok), allowance, false)
    }

    pub(super) const NATIVE_TEXT_BYTES: usize = 2 << 20;
    const NATIVE_TEXT_ROWS: usize = 1024;
    const NATIVE_TEXT_LINE: usize = 4096;

    // The text formatter emits this positive marker only for the pinned
    // FileContentsProvider interface. Its only implementations are
    // FileWriteAction, SourceManifestAction and RepoMappingManifestAction.
    // The latter two distinct native mnemonics identify the concrete class.
    // Environment text alone is a positive AbstractAction fixed-map
    // observation, not a certificate of SymlinkTree's concrete native class.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum TextClaim<'a> {
        SourceManifest,
        RepoManifest,
        TreePair(&'a str, &'a str),
    }

    #[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
    struct TextKey {
        family: &'static str,
        owner: String,
        configuration: String,
        platform: Option<slug_identity_v2::CanonicalLabel>,
        action_key: [u8; 32],
    }

    impl TextKey {
        fn read(
            family: &'static str,
            owner: &str,
            configuration: &str,
            platform: Option<&str>,
            key: &str,
        ) -> Result<Self, Reason> {
            if configuration.is_empty()
                || configuration.len() > NATIVE_TEXT_LINE
                || !configuration.bytes().all(|byte| byte.is_ascii_graphic())
                || key.len() != 64
                || !key
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            {
                return Err("native_text_identity");
            }
            let mut action_key = [0; 32];
            hex::decode_to_slice(key, &mut action_key).map_err(|_| "native_text_identity")?;
            let owner = super::file_write_text::label(owner).map_err(|_| "native_text_identity")?;
            let platform = platform
                .map(super::file_write_text::label)
                .transpose()
                .map_err(|_| "native_text_identity")?;
            Ok(Self {
                family,
                owner: owner.to_string(),
                configuration: configuration.to_owned(),
                platform,
                action_key,
            })
        }
    }

    fn text_family(family: &str) -> Option<&'static str> {
        match family {
            "SourceSymlinkManifest" => Some("SourceSymlinkManifest"),
            "RepoMappingManifest" => Some("RepoMappingManifest"),
            "SymlinkTree" => Some("SymlinkTree"),
            _ => None,
        }
    }

    struct TextRow<'a> {
        claim: Option<TextClaim<'a>>,
        text_duplicate: bool,
        raw_matches: usize,
        ordinal: Option<usize>,
    }

    pub(super) struct NativeTextRoster<'a> {
        rows: BTreeMap<TextKey, TextRow<'a>>,
        text_count: usize,
        raw_count: usize,
    }

    // The formatter does not escape its comma-delimited entry separator.
    // A singleton with unescaped ASCII and no delimiter is unambiguous.
    // Do not split more than one apparent row or infer empty from absence.
    fn text_pair(value: &str) -> Option<(&str, &str)> {
        let value = value.strip_prefix("  Environment: [")?.strip_suffix(']')?;
        if !value
            .bytes()
            .all(|byte| (b' '..=b'~').contains(&byte) && !b",[]\\".contains(&byte))
        {
            return None;
        }
        let (key, value) = value.split_once('=')?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return None;
        }
        Some((key, value))
    }

    impl<'a> NativeTextRoster<'a> {
        pub(super) fn parse(bytes: &'a [u8]) -> Result<Self, Reason> {
            if bytes.is_empty() || bytes.len() > NATIVE_TEXT_BYTES {
                return Err("native_text_byte_limit");
            }
            let text = std::str::from_utf8(bytes).map_err(|_| "native_text_utf8")?;
            let body = text.strip_suffix("\n\n").ok_or("native_text_framing")?;
            let mut result = Self {
                rows: BTreeMap::new(),
                text_count: 0,
                raw_count: 0,
            };
            for block in body.split("\n\n") {
                result.text_count += 1;
                if result.text_count > NATIVE_TEXT_ROWS
                    || block.split('\n').any(|line| {
                        line.len() > NATIVE_TEXT_LINE || line.chars().any(char::is_control)
                    })
                {
                    return Err("native_text_row_limit");
                }
                let mut lines = block.split('\n').peekable();
                if !lines
                    .next()
                    .is_some_and(|line| line.starts_with("action '") && line.ends_with('\''))
                {
                    return Err("native_text_title");
                }
                let mut field = |prefix| lines.next().and_then(|line| line.strip_prefix(prefix));
                let family = text_family(field("  Mnemonic: ").ok_or("native_text_mnemonic")?)
                    .ok_or("native_text_mnemonic")?;
                let owner = field("  Target: ").ok_or("native_text_identity")?;
                let configuration = field("  Configuration: ").ok_or("native_text_identity")?;
                let platform = if lines
                    .peek()
                    .is_some_and(|line| line.starts_with("  Execution platform: "))
                {
                    lines
                        .next()
                        .and_then(|line| line.strip_prefix("  Execution platform: "))
                } else {
                    None
                };
                let action_key = lines
                    .next()
                    .and_then(|line| line.strip_prefix("  ActionKey: "))
                    .ok_or("native_text_identity")?;
                let key = TextKey::read(family, owner, configuration, platform, action_key)?;
                let environment = if lines
                    .peek()
                    .is_some_and(|line| line.starts_with("  Environment: "))
                {
                    lines.next()
                } else {
                    None
                };
                if lines
                    .peek()
                    .is_some_and(|line| line.starts_with("  ExecutionInfo: {"))
                {
                    if !lines.next().is_some_and(|line| line.ends_with('}')) {
                        return Err("native_text_execution_info");
                    }
                }
                let marker = lines.next();
                if lines.next().is_some() {
                    return Err("native_text_unknown_field");
                }
                let claim = match (family, environment, marker) {
                    ("SourceSymlinkManifest", None, Some("  IsExecutable: false")) => {
                        Some(TextClaim::SourceManifest)
                    }
                    ("RepoMappingManifest", None, Some("  IsExecutable: false")) => {
                        Some(TextClaim::RepoManifest)
                    }
                    ("SymlinkTree", Some(text), None) => {
                        text_pair(text).map(|(key, value)| TextClaim::TreePair(key, value))
                    }
                    (_, _, None | Some("  IsExecutable: false" | "  IsExecutable: true")) => None,
                    _ => return Err("native_text_unknown_field"),
                };
                match result.rows.entry(key) {
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(TextRow {
                            claim,
                            text_duplicate: false,
                            raw_matches: 0,
                            ordinal: None,
                        });
                    }
                    std::collections::btree_map::Entry::Occupied(mut slot) => {
                        let row = slot.get_mut();
                        row.text_duplicate = true;
                        row.claim = None;
                    }
                }
            }
            Ok(result)
        }

        // Match the unique complete identity on the exact paired raw graph.
        // Even an ineligible duplicate raw row poisons the identity.
        pub(super) fn observe(
            &mut self,
            family: &str,
            owner: &str,
            configuration: &str,
            platform: Option<&str>,
            action_key: &str,
            ordinal: usize,
            shape: bool,
        ) {
            let Some(family) = text_family(family) else {
                return;
            };
            self.raw_count += 1;
            let Ok(key) = TextKey::read(family, owner, configuration, platform, action_key) else {
                return;
            };
            if let Some(row) = self.rows.get_mut(&key) {
                row.raw_matches += 1;
                row.ordinal = (row.raw_matches == 1 && shape).then_some(ordinal);
            }
        }

        fn finish(self) -> (Vec<(usize, TextClaim<'a>)>, Value) {
            let mut claims = Vec::new();
            let mut duplicates = 0;
            let mut unavailable = 0;
            for row in self.rows.into_values() {
                if row.text_duplicate || row.raw_matches > 1 {
                    duplicates += 1;
                } else if let (Some(ordinal), Some(claim)) = (row.ordinal, row.claim) {
                    claims.push((ordinal, claim));
                } else {
                    unavailable += 1;
                }
            }
            claims.sort_unstable_by_key(|(ordinal, _)| *ordinal);
            let report = json!({"status":"captured","text_rows":self.text_count,
                "raw_rows":self.raw_count,"joined":claims.len(),"ambiguous":duplicates,
                "unavailable":unavailable});
            (claims, report)
        }
    }

    pub(super) const RELEASE_RUSTC_OWNER: &str = "@@//app/slug_cli_v2:slug";
    const RELEASE_RUSTC_KEYS: [&str; 4] = [
        "SLUG_BOOTSTRAP_ADMISSION",
        "SLUG_BOOTSTRAP_WORKER_PIN",
        "SLUG_BOOTSTRAP_HELPER",
        "SLUG_BOOTSTRAP_WORKER",
    ];
    const RELEASE_PRODUCERS: [&str; 2] = [
        "@@//app/slug_repository_helper_v2:repository_helper_image",
        "@@//app/slug_reapi_v2/worker:native_support_worker",
    ];

    pub(super) fn release_producer_role(owner: &str) -> Option<usize> {
        RELEASE_PRODUCERS
            .iter()
            .position(|label| *label == owner || label.strip_prefix("@@") == Some(owner))
    }

    // The pinned rules_rust utils.bzl turns $(execpath ...) into
    // $${pwd}/$(execpath ...) before the final make expansion. Require the
    // literal ${pwd}/ affix, and bind its remainder to the declared File.
    const RELEASE_AFFIX: &str = "${pwd}/";
    pub(super) fn release_fixed_path(value: &str) -> Option<&str> {
        let path = value.strip_prefix(RELEASE_AFFIX)?;
        (path.len() <= inventory::MAX_PATH_BYTES
            && path.split('/').all(|part| {
                !matches!(part, "" | "." | "..")
                    && part.bytes().all(|byte| {
                        byte.is_ascii_graphic() && !matches!(byte, b'\\' | b'$' | b'{' | b'}')
                    })
            }))
        .then_some(path)
    }

    pub(super) const RELEASE_OUTPUTS: [&str; 2] = [
        "app/slug_repository_helper_v2/repository_helper_image",
        "app/slug_reapi_v2/worker/native_support_worker",
    ];

    pub(super) fn release_source_role(role: usize, path: &str) -> bool {
        let expected = match role {
            0 => "admission.tsv",
            1 => "worker.digest",
            _ => return false,
        };
        [
            "external/platforms/slug_bootstrap_profile/",
            "external/platforms+/slug_bootstrap_profile/",
        ]
        .iter()
        .any(|prefix| path.strip_prefix(*prefix) == Some(expected))
    }

    fn release_values<'a>(
        rows: impl Iterator<Item = Option<(&'a str, &'a str)>>,
    ) -> Option<[&'a str; 4]> {
        let mut values = [None; 4];
        for row in rows {
            let (key, value) = row?;
            if let Some(role) = RELEASE_RUSTC_KEYS.iter().position(|name| *name == key) {
                if values[role].replace(value).is_some() {
                    return None;
                }
            }
        }
        Some([values[0]?, values[1]?, values[2]?, values[3]?])
    }

    pub(super) fn release_rustc_values(raw: &Value) -> Option<[&str; 4]> {
        let rows = bazel::rows(raw, "environmentVariables").ok()?;
        if rows.len() > 256 {
            return None;
        }
        release_values(rows.iter().map(|row| bazel::environment_pair(row).ok()))
    }

    // Source roles retain literal exact values. Only the two authored
    // generated execpaths use independently proved paired producer slots.
    fn release_fixed_projection<'a>(
        rows: impl ExactSizeIterator<Item = Option<(&'a str, &'a str)>>,
        producers: [(usize, usize); 2],
    ) -> Option<ReleaseFixedProjection> {
        let count = rows.len();
        if count > 256 {
            return None;
        }
        let mut ordered = Vec::new();
        ordered.try_reserve_exact(count).ok()?;
        let mut bytes = 128usize << 10;
        for row in rows {
            let (key, value) = row?;
            bytes = bytes.checked_sub(key.len().checked_add(value.len())?.checked_mul(2)?)?;
            ordered.push((key, value));
        }
        let values = release_values(ordered.iter().copied().map(Some))?;
        let [Some(admission), Some(pin), Some(_), Some(_)] = values.map(release_fixed_path) else {
            return None;
        };
        if !release_source_role(0, admission) || !release_source_role(1, pin) {
            return None;
        }
        let generated = [values[2], values[3]].map(|value| Sha256::digest(value.as_bytes()).into());
        let hash = |rows: &[(&str, &str)]| {
            let mut hash = Sha256::new();
            hash.update(b"slug.stage103.release-rustc-fixed-roles\0v2");
            hash.update((rows.len() as u32).to_be_bytes());
            for (key, value) in rows {
                framed(&mut hash, key);
                if let Some(role) = RELEASE_RUSTC_KEYS[2..].iter().position(|name| name == key) {
                    let (action, output) = producers[role];
                    hash.update([1]);
                    framed(&mut hash, RELEASE_AFFIX);
                    hash.update((action as u32).to_be_bytes());
                    hash.update((output as u32).to_be_bytes());
                } else {
                    hash.update([0]);
                    framed(&mut hash, value);
                }
            }
            <[u8; 32]>::from(hash.finalize())
        };
        let in_order = hash(&ordered);
        ordered.sort_unstable_by_key(|row| row.0);
        if ordered.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return None;
        }
        Some(ReleaseFixedProjection {
            map: hash(&ordered),
            ordered: in_order,
            generated,
        })
    }

    struct ReleaseFixedProjection {
        map: [u8; 32],
        ordered: [u8; 32],
        generated: [[u8; 32]; 2],
    }

    #[derive(Default)]
    struct ReleaseFixedVerdict {
        normalized: bool,
        ordered: bool,
        changed: usize,
    }

    impl ReleaseFixedVerdict {
        fn compare(expected: &ReleaseFixedProjection, actual: &ReleaseFixedProjection) -> Self {
            let normalized = expected.map == actual.map;
            Self {
                normalized,
                ordered: normalized && expected.ordered == actual.ordered,
                changed: (0..2)
                    .filter(|&role| expected.generated[role] != actual.generated[role])
                    .count(),
            }
        }

        fn matched(&self, raw_unresolved: usize) -> bool {
            // Both generated execpaths differ on the protected release profile.
            raw_unresolved == 1 && self.normalized && self.ordered && self.changed == 2
        }
    }

    struct ReleaseFixed {
        ordinal: usize,
        producers: [(usize, usize); 2],
        projection: ReleaseFixedProjection,
    }

    pub(super) struct BazelCapture(
        Vec<Result<FixedMap, Reason>>,
        Value,
        Option<Result<ReleaseFixed, Reason>>,
    );

    // The original raw comparison and family observer borrow the identical
    // paired graph and accepted action roster. Carry only exact unresolved
    // coordinates and positively proved native executable roles between them.
    const ROLE_WORDS: usize = inventory::MAX_ACTIONS.div_ceil(64);

    pub(super) struct FixedRoleRoster {
        unresolved: [u64; ROLE_WORDS],
        executable: [u64; ROLE_WORDS],
        pub(super) count: usize,
    }

    impl FixedRoleRoster {
        fn new() -> Self {
            Self { unresolved: [0; ROLE_WORDS], executable: [0; ROLE_WORDS], count: 0 }
        }

        fn mark_unresolved(&mut self, ordinal: usize) {
            assert!(ordinal < inventory::MAX_ACTIONS);
            self.unresolved[ordinal / 64] |= 1 << (ordinal % 64);
            self.count += 1;
        }

        fn mark_executable(&mut self, ordinal: usize) {
            assert!(ordinal < inventory::MAX_ACTIONS);
            self.executable[ordinal / 64] |= 1 << (ordinal % 64);
        }

        pub(super) fn unresolved(&self, ordinal: usize) -> bool {
            self.unresolved.get(ordinal / 64).is_some_and(|word| word & (1 << (ordinal % 64)) != 0)
        }

        pub(super) fn executable(&self, ordinal: usize) -> bool {
            self.executable.get(ordinal / 64).is_some_and(|word| word & (1 << (ordinal % 64)) != 0)
        }
    }

    fn exact_release_output<'a>(
        outputs: &'a [ActionOutput],
        row: &edges::EdgeAction,
        consumer_config: usize,
        slot: usize,
        role: usize,
    ) -> Option<&'a ActionOutput> {
        let ([output], [inventory::OutputPath::Bin(path)]) = (outputs, row.outputs.as_slice())
        else {
            return None;
        };
        // The graph assigns IDs by exact Slug configuration equality.
        // Only the helper crosses the release transition.
        if slot != 0
            || row.repeated != 0
            || path.as_str() != *RELEASE_OUTPUTS.get(role)?
            || row.owner != *RELEASE_PRODUCERS.get(role)?
            || row.family != "Rustc"
            || row.role != inventory::ConfigurationRole::Target
            || consumer_config == 0
            || row.config_id == 0
            || (row.config_id == consumer_config) != (role == 1)
            || output.root_relative_path() != path.as_str()
            || output.kind() != ActionOutputKind::File
            || output.metadata() != ActionOutputMetadata::Ordinary
        {
            return None;
        }
        Some(output)
    }

    fn prove_release_fixed(
        proof: &ReleaseFixed,
        ordinal: usize,
        action: &ConfiguredAction,
        producers: [Option<&ConfiguredAction>; 2],
        slug: &edges::EdgeGraph,
        counterparts: &[usize],
    ) -> Result<ReleaseFixedVerdict, Reason> {
        let row = slug.actions.get(ordinal).ok_or("release_slug_consumer")?;
        if row.owner != RELEASE_RUSTC_OWNER
            || row.family != "Rustc"
            || row.role != inventory::ConfigurationRole::Target
            || action.outputs().first().is_none_or(|output| {
                output.root_relative_path() != "app/slug_cli_v2/slug"
                    || output.kind() != ActionOutputKind::File
                    || output.metadata() != ActionOutputMetadata::Ordinary
            })
        {
            return Err("release_slug_consumer");
        }
        let view = ConfiguredSpawnActionView::from_configured_action(action)
            .map_err(|_| "release_slug_consumer")?;
        let fixed = view.spec().environment();
        if fixed.declared_fixed().len() > 256 || row.source_inputs.len() > 8_192 {
            return Err("release_fixed_bound");
        }
        let values =
            release_values(fixed.declared_fixed().map(Some)).ok_or("release_fixed_keys")?;
        let [Some(admission), Some(pin), Some(helper), Some(worker)] =
            values.map(release_fixed_path)
        else {
            return Err("release_fixed_affix");
        };
        let paths = [admission, pin, helper, worker];
        if ![0, 1].into_iter().all(|role| {
            release_source_role(role, paths[role])
                && row
                    .source_inputs
                    .iter()
                    .filter(|&&slot| {
                        slug.source_paths
                            .get(slot as usize)
                            .is_some_and(|path| path == paths[role])
                    })
                    .count()
                    == 1
        }) {
            return Err("release_slug_source");
        }
        for (role, (producer, slot)) in proof.producers.iter().copied().enumerate() {
            let producer = *counterparts.get(producer).ok_or("release_slug_producer")?;
            let view = ConfiguredSpawnActionView::from_configured_action(
                producers[role].ok_or("release_slug_producer")?,
            )
            .map_err(|_| "release_slug_producer")?;
            let output = exact_release_output(
                view.spec().outputs(),
                slug.actions.get(producer).ok_or("release_slug_producer")?,
                row.config_id,
                slot,
                role,
            )
            .ok_or("release_slug_producer")?;
            if output.path() != paths[role + 2] {
                return Err("release_slug_input");
            }
            let packed = edges::InputRef::Produced {
                action: producer,
                output: slot,
            }
            .pack()
            .map_err(|_| "release_slug_producer")?;
            if !row
                .inputs
                .as_ref()
                .is_some_and(|inputs| inputs.binary_search(&packed).is_ok())
            {
                return Err("release_slug_input");
            }
        }
        let actual = release_fixed_projection(fixed.declared_fixed().map(Some), proof.producers)
            .ok_or("release_rustc_fixed_projection")?;
        Ok(ReleaseFixedVerdict::compare(&proof.projection, &actual))
    }

    impl BazelCapture {
        pub(super) fn record_release_fixed(
            &mut self,
            ordinal: usize,
            raw: &Value,
            producers: Result<[(usize, usize); 2], Reason>,
        ) {
            if self.2.is_some() {
                self.2 = Some(Err("release_rustc_fixed_ambiguous"));
                return;
            }
            self.2 = Some((|| {
                self.0
                    .get(ordinal)
                    .and_then(|row| row.as_ref().ok())
                    .ok_or("release_rustc_fixed_map")?;
                let producers = producers?;
                let rows = bazel::rows(raw, "environmentVariables")
                    .map_err(|_| "release_rustc_fixed_map")?;
                let projection = release_fixed_projection(
                    rows.iter().map(|row| bazel::environment_pair(row).ok()),
                    producers,
                )
                .ok_or("release_rustc_fixed_projection")?;
                Ok(ReleaseFixed {
                    ordinal,
                    producers,
                    projection,
                })
            })());
        }

        pub(super) fn record_solib_path_key(&mut self, ordinal: usize) {
            self.record_native_key(ordinal,NativeClass::SolibPathKey);
        }

        pub(super) fn record_build_info_key(&mut self, ordinal: usize,volatile:bool) {
            self.record_native_key(ordinal,if volatile {NativeClass::BuildInfoVolatileKey}
                else {NativeClass::BuildInfoStableKey});
        }

        fn record_native_key(&mut self,ordinal:usize,native:NativeClass) {
            // No reinterpretation of a nonempty or refused raw fixed map.
            if let Some(Ok(row))=self.0.get_mut(ordinal)
                && row.count==0 && row.native==NativeClass::Unproved
            {
                row.native=native;
            }
        }

        #[cfg(test)]
        pub(super) fn capture(actions: &[&Value]) -> Result<Self, Reason> {
            Self::capture_with_text(actions, None)
        }

        pub(super) fn capture_with_text(
            actions: &[&Value],
            roster: Option<Result<NativeTextRoster<'_>, Reason>>,
        ) -> Result<Self, Reason> {
            let (claims, text_report) = match roster {
                Some(Ok(roster)) => roster.finish(),
                Some(Err(reason)) => (Vec::new(), json!({"status":"open","reason":reason})),
                None => (Vec::new(), json!({"status":"not_requested"})),
            };
            let mut claims = claims.into_iter().peekable();
            if actions.is_empty() || actions.len() > inventory::MAX_ACTIONS {
                return Err("fixed_environment_action_count");
            }
            let mut output = Vec::new();
            output
                .try_reserve_exact(actions.len())
                .map_err(|_| "fixed_environment_storage")?;
            let mut allowance = Allowance::default();
            let native_keys = NativeKeys::new();
            for (ordinal, action) in actions.iter().enumerate() {
                let claim = if claims.peek().is_some_and(|(index, _)| *index == ordinal) {
                    claims.next().map(|(_, claim)| claim)
                } else {
                    None
                };
                let captured = (|| {
                    let rows = bazel::rows(action, "environmentVariables")
                        .map_err(|_| "invalid_bazel_fixed_environment")?;
                    let mut fixed = FixedMap::capture(
                        rows.iter().map(|row| {
                            let object =
                                row.as_object().ok_or("invalid_bazel_fixed_environment")?;
                            if object.len() > 2
                                || object
                                    .keys()
                                    .any(|key| !matches!(key.as_str(), "key" | "value"))
                            {
                                return Err("invalid_bazel_fixed_environment");
                            }
                            bazel::environment_pair(row)
                                .map_err(|_| "invalid_bazel_fixed_environment")
                        }),
                        &mut allowance,
                        true,
                    )?;
                    if fixed.count == 0 {
                        fixed.native = native_keys.classify(action);
                        if fixed.native == NativeClass::Unproved {
                            match claim {
                                Some(TextClaim::SourceManifest) => {
                                    fixed.native = NativeClass::SourceManifest
                                }
                                Some(TextClaim::RepoManifest) => {
                                    fixed.native = NativeClass::RepoManifest
                                }
                                Some(TextClaim::TreePair(key, value)) => {
                                    fixed = FixedMap::capture(
                                        std::iter::once(Ok((key, value))),
                                        &mut allowance,
                                        true,
                                    )?;
                                    fixed.native = NativeClass::TreeFixedMap;
                                }
                                None => {}
                            }
                        }
                    }
                    Ok(fixed)
                })();
                output.push(captured);
            }
            Ok(Self(output, text_report, None))
        }

        pub(super) fn compare(
            self,
            evaluation: &BuildCommandEvaluation,
            slug: &edges::EdgeGraph,
            counterparts: &[usize],
            report: &Value,
        ) -> Result<(Value, [usize; 3], Value, FixedRoleRoster, Value, Value, Value), Reason> {
            let count = self.0.len();
            let inverse = invert(counterparts, count, slug.actions.len())?;
            let mut allowance = Allowance::default();
            let mut totals = Totals::default();
            let mut roster = FixedRoleRoster::new();
            // The graph collector borrowed this very evaluation, in this
            // same flattened declaration order. No callback/argv replay.
            let mut actions = evaluation.analyses().flat_map(|owner| {
                let siblings = owner.actions();
                siblings.iter().enumerate().map(move |(local, action)| (siblings, local, action))
            });
            let mut tree_constructor_work = edges::MAX_ACTION_INPUT_MEMBERSHIPS;
            let release = self.2.as_ref().and_then(|row| row.as_ref().ok());
            let mut release_producers = [None; 2];
            let mut release_consumer = None;
            for (slug_action, row) in slug.actions.iter().enumerate() {
                let (siblings, local, action) = actions.next().ok_or("fixed_environment_action_count")?;
                if crate::runtime::aquery_text::text_mnemonic(action) != row.family.as_str()
                    || action.outputs().len() != row.outputs.len()
                {
                    return Err("fixed_environment_action_identity");
                }
                let bazel_action = inverse[slug_action];
                if let Some(proof) = release {
                    for (role, (producer, _)) in proof.producers.iter().copied().enumerate() {
                        if producer == bazel_action {
                            release_producers[role] = Some(action);
                        }
                    }
                }
                let coordinate = [bazel_action, slug_action];
                totals.observe_paired_family(&row.family);
                if let Err(reason) = allowance.take(0, 0) {
                    totals.refuse(coordinate, reason);
                    continue;
                }
                let left = match self.0[bazel_action] {
                    Ok(left) => left,
                    Err(reason) => {
                        totals.refuse(coordinate, reason);
                        continue;
                    }
                };
                let right = if action.spawn_spec().is_some() {
                    ConfiguredSpawnActionView::from_configured_action(action)
                        .map_err(|_| "fixed_environment_spawn_view")
                        .and_then(|view| {
                            FixedMap::capture(
                                view.spec().environment().declared_fixed().map(Ok),
                                &mut allowance,
                                true,
                            )
                        })
                } else if action.cpp_compile_spec().is_some() {
                    ConfiguredCppCompileActionView::from_configured_action(action)
                        .map_err(|_| "fixed_environment_cpp_view")
                        .and_then(|view| {
                            let fixed = view
                                .spec()
                                .effective_environment(&Default::default())
                                .map_err(|_| "fixed_environment_cpp_expansion")?;
                            capture_cpp_fixed(
                                &view.data().environment,
                                &view.data().execution_requirements,
                                &fixed,
                                &mut allowance,
                            )
                        })
                } else if matches!(
                    action.kind(),
                    ActionKind::Spawn
                        | ActionKind::Run
                        | ActionKind::RunShell { .. }
                        | ActionKind::CppCompile
                ) {
                    Err("fixed_environment_command_unavailable")
                } else {
                    if left.count == 0
                        && let Some(index) = proved_native_action_key(action, row, left.native)
                    {
                        totals.native_inapplicable += 1;
                        totals.native_key_classes[index] += 1;
                        if left.native == NativeClass::ExecutableSymlink {
                            roster.mark_executable(slug_action);
                        }
                    } else if left.count == 0 && proved_non_command(action, row, report) {
                        totals.native_inapplicable += 1;
                    } else if left.count == 0
                        && let Some(index) = proved_manifest_text(action, row, left.native)
                    {
                        totals.native_inapplicable += 1;
                        totals.manifest_text_classes[index] += 1;
                    } else {
                        totals.native_unproved += 1;
                        totals.native_unproved_mnemonics.add(&row.family);
                        if left.native == NativeClass::TreeFixedMap {
                            let result = if let Some(RunfilesSupportActionSpec::SymlinkTree {
                                environment,
                                ..
                            }) = action.runfiles_support_spec()
                            {
                                FixedMap::capture(
                                    environment.declared_fixed().map(Ok),
                                    &mut allowance,
                                    true,
                                )
                                .and_then(|right| left.compare(right))
                            } else {
                                Err("native_text_tree_type")
                            };
                            totals.tree_fixed_observed[usize::from(result.is_err())] += 1;
                            if result.is_ok() && exact_tree_field_role(action,row) {
                                totals.tree_fixed_proved+=1;
                                match self.prove_tree_constructor(
                                    slug, &inverse, siblings, local, slug_action,
                                    &mut tree_constructor_work,
                                ) {
                                    Ok(()) => totals.tree_constructor_proved += 1,
                                    Err(reason) => {
                                        totals.tree_constructor_first_open.get_or_insert((coordinate, reason));
                                    }
                                }
                            }
                        }
                        if left.native==NativeClass::SolibPathKey {
                            totals.solib_path_keys+=1;
                            if row.family=="SolibSymlink" && row.solib_portable_output.is_some()
                                && sole_produced_input(row)
                                && ConfiguredSolibActionView::from_configured_action(action).is_ok()
                            {
                                totals.solib_empty_proved+=1;
                            }
                        }
                        if matches!(left.native,NativeClass::BuildInfoStableKey|NativeClass::BuildInfoVolatileKey) {
                            totals.build_info_keys+=1;
                            let volatile=left.native==NativeClass::BuildInfoVolatileKey;
                            let status=if volatile {edges::InputRef::VolatileStatus} else {edges::InputRef::StableStatus};
                            if row.family=="TranslateBuildInfo" && build_info_owner_role(&row.owner) && row.source_inputs.len()==1
                                && row.inputs.as_deref().is_some_and(|rows|matches!(rows,[input] if input.unpack()==status))
                                && let Ok(view)=ConfiguredBuildInfoActionView::from_configured_action(action,evaluation.workspace())
                                && view.has_pinned_bazel_9_2_cc_renderer()
                                && matches!(view.execution_platform().label().to_string().as_str(),"@@platforms//host:host"|"@@platforms+//host:host")
                                && (view.spec().kind()==BuildInfoTransformKind::Version)==volatile
                                && build_info_output_role(view.output().root_relative_path(),volatile)
                            {
                                totals.build_info_empty_proved+=1;
                            }
                        }
                        totals.note(
                            coordinate,
                            if left.count == 0 {
                                "native_command_environment_unproved"
                            } else {
                                "native_command_environment_nonempty"
                            },
                        );
                    }
                    continue;
                };
                match right {
                    Ok(right) => {
                        if row.family == super::cargo_build_script_fields::FAMILY
                            && left.compare(right) == Err("fixed_environment_value_unresolved")
                        {
                            roster.mark_unresolved(slug_action);
                        }
                        if release.is_some_and(|proof| proof.ordinal == bazel_action)
                            && left.compare(right) == Err("fixed_environment_value_unresolved")
                        {
                            release_consumer = Some((coordinate, action));
                        }
                        totals.command(
                            coordinate,
                            &row.family,
                            action.cpp_compile_spec().is_some(),
                            left,
                            right,
                        );
                    }
                    Err(reason) => totals.refuse(coordinate, reason),
                }
            }
            if actions.next().is_some() || totals.covered() != count {
                return Err("fixed_environment_action_count");
            }
            let census = json!({"scope":"paired_fixed_environment_residual_v1",
                "paired_actions":count,
                "native_unproved":totals.native_unproved_mnemonics.rows,
                "value_unresolved":totals.value_unresolved_mnemonics.rows,
                "manifest_text_classes":totals.manifest_text_classes,
                "tree_fixed_observed":totals.tree_fixed_observed,
                "text":self.1,
            });
            let native_fields=json!({
                "scope":"paired_native_environment_field_roles_v1",
                "paired_actions":count,
                "baseline_native_inapplicable":totals.native_inapplicable,
                "baseline_native_unproved":totals.native_unproved,
                "symlink_tree_fixed_map":[totals.tree_raw,
                    totals.tree_fixed_observed[0],totals.tree_fixed_proved],
                "solib_empty_map":[totals.native_unproved_mnemonics.rows.get("SolibSymlink").copied().unwrap_or(0),
                    totals.solib_path_keys,totals.solib_empty_proved],
                "translate_build_info_open":totals.native_unproved_mnemonics.rows.get("TranslateBuildInfo").copied().unwrap_or(0),
                "translate_build_info_empty_map":[totals.native_unproved_mnemonics.rows.get("TranslateBuildInfo").copied().unwrap_or(0),
                    totals.build_info_keys,totals.build_info_empty_proved],
            });
            let raw_unresolved = totals.rustc_value_unresolved;
            let capture = self.2.as_ref().map(|row| row.is_ok());
            let mut refusal = self.2.as_ref().and_then(|row| row.as_ref().err().copied());
            let mut coordinate = None;
            let mut roles = 0;
            let mut verdict = ReleaseFixedVerdict::default();
            if let Some(proof) = release {
                if let Some((paired, action)) = release_consumer {
                    coordinate = Some(paired);
                    match prove_release_fixed(
                        proof,
                        paired[1],
                        action,
                        release_producers,
                        slug,
                        counterparts,
                    ) {
                        Ok(comparison) => {
                            roles = 4;
                            verdict = comparison;
                        }
                        Err(reason) => refusal = Some(reason),
                    }
                } else {
                    refusal = Some("release_not_unresolved");
                }
            }
            let producer_slots = if roles == 4 {
                release.map(|proof| {
                    proof
                        .producers
                        .map(|(producer, slot)| [producer, slot, counterparts[producer], slot])
                })
            } else {
                None
            };
            let release_report = json!({"scope":"paired_release_rustc_fixed_environment_v2", "paired_actions":count,
                "raw_unresolved":raw_unresolved,"release_capture":capture,"release_refusal":refusal,
                "release_coordinate":coordinate,"release_roles":roles,"producer_slots":producer_slots,
                "changed_generated":verdict.changed,"normalized":verdict.normalized,"ordered":verdict.ordered,
                "matched":verdict.matched(raw_unresolved)});
            let tree_constructor = totals.tree_constructor_report(count, tree_constructor_work);
            Ok((
                totals.report(count),
                totals.native_key_classes,
                census,
                roster,
                native_fields,
                release_report,
                tree_constructor,
            ))
        }

        // The four default support actions are registered as one ordered batch
        // (complete_runfiles_support -> default_actions -> register_batch).
        // Borrow those exact sibling rows from the accepted owner, rather than
        // replaying Runfiles or searching another action inventory.
        fn prove_tree_constructor(
            &self,
            graph: &edges::EdgeGraph,
            inverse: &[usize],
            siblings: &[ConfiguredAction],
            local: usize,
            ordinal: usize,
            work: &mut usize,
        ) -> Result<(), Reason> {
            let first = ordinal.checked_sub(2).ok_or("tree_constructor_batch")?;
            let start = local.checked_sub(2).ok_or("tree_constructor_batch")?;
            let actions = siblings
                .get(start..start + 4)
                .ok_or("tree_constructor_batch")?;
            let rows = graph
                .actions
                .get(first..first + 4)
                .ok_or("tree_constructor_batch")?;
            let mut classes = [NativeClass::Unproved; 4];
            for (offset, class) in classes.iter_mut().enumerate() {
                // The entire paired graph and owner/configuration bijection
                // were validated before entering the fixed-environment lane.
                let raw = self.0[inverse[first + offset]]
                    .map_err(|_| "tree_constructor_native_class")?;
                if offset != 2 && raw.count != 0 {
                    return Err("tree_constructor_native_class");
                }
                *class = raw.native;
            }
            tree_constructor_membership(rows, first, classes, work)?;
            let public = &actions[2];
            let support = public
                .runfiles_support_spec()
                .ok_or("tree_constructor_support")?
                .support();
            for action in actions {
                let spec = action
                    .runfiles_support_spec()
                    .ok_or("tree_constructor_support")?;
                if action.context().owner() != public.context().owner()
                    || !std::sync::Arc::ptr_eq(spec.support(), support)
                {
                    return Err("tree_constructor_support");
                }
            }
            if proved_manifest_text(&actions[0], &rows[0], classes[0]) != Some(1)
                || proved_manifest_text(&actions[1], &rows[1], classes[1]) != Some(0)
                || proved_native_action_key(&actions[3], &rows[3], classes[3]) != Some(2)
            {
                return Err("tree_constructor_native_class");
            }
            // The public role is already checked for this exact action by
            // exact_tree_field_role at the caller. The other certificates
            // bind the same retained support to all three sibling outputs.
            Ok(())
        }
    }

    fn invert(counterparts: &[usize], bazel: usize, slug: usize) -> Result<Vec<usize>, Reason> {
        if bazel == 0
            || bazel != slug
            || bazel != counterparts.len()
            || bazel > inventory::MAX_ACTIONS
        {
            return Err("fixed_environment_pair_count");
        }
        let mut inverse = vec![usize::MAX; slug];
        for (left, &right) in counterparts.iter().enumerate() {
            let slot = inverse
                .get_mut(right)
                .ok_or("fixed_environment_pair_identity")?;
            if *slot != usize::MAX {
                return Err("fixed_environment_pair_identity");
            }
            *slot = left;
        }
        Ok(inverse)
    }

    fn sole_produced_input(row:&edges::EdgeAction)->bool {
        row.source_inputs.is_empty() && row.inputs.as_deref().is_some_and(|inputs|
            matches!(inputs,[input] if matches!(input.unpack(),edges::InputRef::Produced { .. })))
    }

    // Graph pairing walked SymlinkTree's sole declared InputManifest role.
    // Check the exact support manifest/owner without replaying Runfiles.
    fn exact_tree_manifest_roles(
        owner:&AnalysisConfiguredTargetKey, declared:&[ActionOutput], output:&ActionOutput,
        manifest:&AnalysisArtifact, input_manifest:&AnalysisArtifact,
    )->bool {
        matches!(declared,[sole] if sole==output)
            && output.kind()==ActionOutputKind::File
            && output.metadata()==ActionOutputMetadata::Ordinary
            && output.root().configuration().canonical_bytes()==owner.configuration()
            && matches!(manifest,AnalysisArtifact::Derived {owner:retained,output:manifest}
                if retained==owner && manifest==output)
            && matches!(input_manifest,AnalysisArtifact::Derived {owner:retained,output:input}
                if retained==owner && input.kind()==ActionOutputKind::File
                    && input.metadata()==ActionOutputMetadata::Ordinary && input!=output
                    && input.root().configuration().canonical_bytes()==owner.configuration())
    }

    fn exact_tree_field_role(action:&ConfiguredAction,row:&edges::EdgeAction)->bool {
        let Some(RunfilesSupportActionSpec::SymlinkTree {support,mode,output,..})=action.runfiles_support_spec()
            else{return false;};
        let Some(manifest)=support.manifest.as_ref() else{return false;};
        row.family=="SymlinkTree" && *mode==RunfilesSymlinkMode::Create
            && sole_produced_input(row) && action.context().execution_platform().is_some()
            && exact_tree_manifest_roles(&action.context().owner().artifact_owner(),action.outputs(),
                output,manifest,&support.input_manifest)
    }

    // Bazel 9.2 RunfilesSupport.create and createRunfilesAction register
    // SOURCE_SYMLINKS SourceManifestAction at <exe>.runfiles_manifest. The
    // explicit createSymlinkTree caller uses .symlink_tree_manifest instead.
    // PyBuiltins registers SOURCES_ONLY with a different mnemonic. The normal
    // constructor always gives its returned manifest to the native RunfilesTree
    // action; when links are disabled this is the input manifest. Require the
    // paired tree to consume the public manifest and not the input manifest.
    // This disambiguates the registered SymlinkTree class by constructor and
    // exact producer coordinates. Its computeKey additionally fingerprints the
    // hidden Runfiles nested sets and absolute Bazel artifact paths. That
    // fingerprint remains unproved by this constructor certificate.
    fn tree_constructor_membership(
        rows: &[edges::EdgeAction],
        first: usize,
        classes: [NativeClass; 4],
        work: &mut usize,
    ) -> Result<(), Reason> {
        let [repo, source, public, tree] = rows else {
            return Err("tree_constructor_batch");
        };
        let inputs = tree
            .inputs
            .as_deref()
            .filter(|rows| rows.len() <= edges::MAX_ACTION_INPUT_MEMBERSHIPS)
            .ok_or("tree_constructor_membership")?;
        // EdgeGraph::validate already established strictly ordered, exact
        // member coordinates. Charge three bounded searches in that slice,
        // the fixed roster/class/owner/typed support checks, and the four
        // borrowed output names. No new backing.
        let path_work = rows
            .iter()
            .try_fold(0usize, |total, row| {
                let [inventory::OutputPath::Bin(path)] = row.outputs.as_slice() else {
                    return None;
                };
                (path.len() <= inventory::MAX_PATH_BYTES)
                    .then(|| total + 1 + path.len().div_ceil(64))
            })
            .ok_or("tree_constructor_output")?;
        let search = (usize::BITS - inputs.len().leading_zeros()) as usize + 1;
        let quote = 32 + path_work + 3 * search;
        *work = work.checked_sub(quote).ok_or("tree_constructor_work")?;
        if classes
            != [
                NativeClass::RepoManifest,
                NativeClass::SourceManifest,
                NativeClass::TreeFixedMap,
                NativeClass::RunfilesTree,
            ]
            || rows.iter().map(|row| row.family.as_str()).ne([
                "RepoMappingManifest",
                "SourceSymlinkManifest",
                "SymlinkTree",
                "RunfilesTree",
            ])
        {
            return Err("tree_constructor_native_class");
        }
        if public.owner_id == 0
            || public.config_id == 0
            || rows.iter().any(|row| {
                row.owner_id != public.owner_id
                    || row.config_id != public.config_id
                    || row.role != public.role
                    || row.repeated != 0
            })
        {
            return Err("tree_constructor_owner");
        }
        let [inventory::OutputPath::Bin(tree_path)] = tree.outputs.as_slice() else {
            return Err("tree_constructor_output");
        };
        let executable = tree_path
            .strip_suffix(".runfiles")
            .filter(|path| !path.is_empty())
            .ok_or("tree_constructor_output")?;
        for (row, suffix) in [
            (repo, ".repo_mapping"),
            (source, ".runfiles_manifest"),
            (public, ".runfiles/MANIFEST"),
        ] {
            let [inventory::OutputPath::Bin(path)] = row.outputs.as_slice() else {
                return Err("tree_constructor_output");
            };
            if path.strip_prefix(executable) != Some(suffix) {
                return Err("tree_constructor_output");
            }
        }
        let repo_ref = edges::InputRef::Produced {
            action: first,
            output: 0,
        }
        .pack()
        .map_err(|_| "tree_constructor_batch")?;
        let source_ref = edges::InputRef::Produced {
            action: first + 1,
            output: 0,
        }
        .pack()
        .map_err(|_| "tree_constructor_batch")?;
        let public_ref = edges::InputRef::Produced {
            action: first + 2,
            output: 0,
        }
        .pack()
        .map_err(|_| "tree_constructor_batch")?;
        if !public.source_inputs.is_empty()
            || public.inputs.as_deref() != Some(&[source_ref])
            || inputs.binary_search(&source_ref).is_ok()
            || inputs.binary_search(&public_ref).is_err()
            || inputs.binary_search(&repo_ref).is_err()
        {
            return Err("tree_constructor_membership");
        }
        Ok(())
    }

    fn proved_native_action_key(
        action: &ConfiguredAction,
        row: &edges::EdgeAction,
        native: NativeClass,
    ) -> Option<usize> {
        let index = native.index()?;
        if !native.matches_spec(action) {
            return None;
        }
        match native {
            NativeClass::ArtifactSymlink | NativeClass::ExecutableSymlink => {
                let view = ConfiguredSymlinkActionView::from_configured_action(action).ok()?;
                (view.mnemonic() == row.family.as_str()).then_some(index)
            }
            NativeClass::RunfilesTree => {
                // The ordinary graph collector already walked this exact
                // support action's declared inputs. A RunfilesTree carries
                // its typed support/output but no launch environment.
                let RunfilesSupportActionSpec::RunfilesTree { support, output } =
                    action.runfiles_support_spec()? else { return None };
                let AnalysisArtifact::Derived { owner, output: tree } = &support.tree else { return None };
                (row.family == "RunfilesTree"
                    && owner == &action.context().owner().artifact_owner()
                    && tree == output
                    && action.context().execution_platform().is_some()).then_some(index)
            }
            NativeClass::Unproved
            | NativeClass::SourceManifest
            | NativeClass::RepoManifest
            | NativeClass::TreeFixedMap | NativeClass::SolibPathKey
            | NativeClass::BuildInfoStableKey | NativeClass::BuildInfoVolatileKey => None,
        }
    }

    fn proved_manifest_text(
        action: &ConfiguredAction,
        row: &edges::EdgeAction,
        native: NativeClass,
    ) -> Option<usize> {
        let (index, output, artifact) = match (native, action.runfiles_support_spec()?) {
            (
                NativeClass::SourceManifest,
                RunfilesSupportActionSpec::SourceSymlinkManifest {
                    support, output, ..
                },
            ) if row.family == "SourceSymlinkManifest" => (0, output, &support.input_manifest),
            (
                NativeClass::RepoManifest,
                RunfilesSupportActionSpec::RepoMappingManifest {
                    support, output, ..
                },
            ) if row.family == "RepoMappingManifest" => {
                (1, output, support.repo_mapping_manifest.as_ref()?)
            }
            _ => return None,
        };
        let [sole] = action.outputs() else {
            return None;
        };
        let AnalysisArtifact::Derived {
            owner,
            output: artifact,
        } = artifact
        else {
            return None;
        };
        (sole == output
            && artifact == output
            && output.kind() == ActionOutputKind::File
            && owner == &action.context().owner().artifact_owner()
            && action.context().execution_platform().is_some())
        .then_some(index)
    }

    fn proved_non_command(
        action: &ConfiguredAction,
        row: &edges::EdgeAction,
        report: &Value,
    ) -> bool {
        // Existing positive body proofs distinguish native producers from
        // arbitrary Spawn mnemonics with empty/missing environment arrays.
        if let ActionKind::Write { content, .. } = action.kind() {
            let proof = &report["literal_file_write_fields"];
            return action.mnemonic() == "FileWrite"
                && proof["matched"].as_bool() == Some(true)
                && (proof["scope"].as_str() == Some("scalar content")
                    || (!content.is_empty()
                        && proof["scope"].as_str() == Some("nonempty scalar content")));
        }
        if matches!(
            action.runfiles_support_spec(),
            Some(RunfilesSupportActionSpec::RepoMappingManifest { .. })
        ) {
            return repo_mapping::selects(row)
                && report["repo_mapping_manifest"]["matched"].as_bool() == Some(true);
        }
        // SymlinkTree retains a real launch environment outside Bazel's
        // visible CommandAction map. Its absent repeated field supplies no
        // proof of the actual environment. Other unsupported classes remain open.
        false
    }

    // Retain at most 32 distinct ordinary mnemonic names in each census.
    // Refuse arbitrary path/text in the report and aggregate overflow into
    // an explicit other bucket.
    #[derive(Default)]
    struct Mnemonics {
        rows: BTreeMap<String, usize>,
    }

    impl Mnemonics {
        fn add(&mut self, mnemonic: &str) {
            const MAX_MNEMONICS: usize = 32;
            let bounded = !mnemonic.is_empty()
                && mnemonic.len() <= 64
                && mnemonic.as_bytes()[0].is_ascii_alphabetic()
                && mnemonic
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
            if bounded && let Some(count) = self.rows.get_mut(mnemonic) {
                *count += 1;
            } else {
                let key = if bounded && self.rows.len() < MAX_MNEMONICS {
                    mnemonic
                } else {
                    "other"
                };
                *self.rows.entry(key.to_owned()).or_default() += 1;
            }
        }
    }

    #[derive(Default)]
    struct Totals {
        command_exact: usize,
        command_empty: usize,
        key_differences: usize,
        value_unresolved: usize,
        rustc_value_unresolved: usize,
        cpp_roster: usize,
        cpp_maps: usize,
        cpp_ordered: usize,
        native_inapplicable: usize,
        native_key_classes: [usize; 3],
        native_unproved: usize,
        native_unproved_mnemonics: Mnemonics,
        value_unresolved_mnemonics: Mnemonics,
        manifest_text_classes: [usize; 2],
        tree_raw: usize,
        tree_fixed_observed: [usize; 2],
        tree_fixed_proved: usize,
        tree_constructor_proved: usize,
        tree_constructor_first_open: Option<([usize; 2], Reason)>,
        solib_path_keys: usize,
        solib_empty_proved: usize,
        build_info_keys: usize,
        build_info_empty_proved: usize,
        refused: usize,
        ordered_exact: usize,
        ordered_differences: usize,
        order_unavailable: usize,
        first_open: Option<([usize; 2], Reason)>,
        first_value_unresolved: Option<[usize; 2]>,
        first_order_difference: Option<[usize; 2]>,
    }

    impl Totals {
        // Count every paired declaration before a refused or absent fixed map
        // can skip it. The bounded mnemonic census can fold this family into "other".
        fn observe_paired_family(&mut self, family: &str) {
            self.tree_raw += usize::from(family == "SymlinkTree");
            self.cpp_roster += usize::from(family == "CppCompile");
        }

        fn tree_constructor_report(&self, count: usize, remaining: usize) -> Value {
            let matched = self.tree_raw != 0
                && self.tree_raw <= count
                && self.tree_fixed_observed == [self.tree_raw, 0]
                && self.tree_fixed_proved == self.tree_raw
                && self.tree_constructor_proved == self.tree_raw
                && self.tree_constructor_first_open.is_none()
                && self.refused == 0;
            json!({
                "scope": "pinned_bazel_9_2_runfiles_support_constructor_v1",
                "matched": matched,
                "paired_actions": count,
                "raw_unproved": self.tree_raw,
                "candidates": self.tree_fixed_proved,
                "proved": self.tree_constructor_proved,
                "action_key_fingerprint_open": self.tree_raw,
                "first_open": self.tree_constructor_first_open,
                "work": [edges::MAX_ACTION_INPUT_MEMBERSHIPS - remaining, edges::MAX_ACTION_INPUT_MEMBERSHIPS],
            })
        }

        fn covered(&self) -> usize {
            self.command_exact
                + self.key_differences
                + self.value_unresolved
                + self.native_inapplicable
                + self.native_unproved
                + self.refused
        }

        fn note(&mut self, coordinate: [usize; 2], reason: Reason) {
            self.first_open.get_or_insert((coordinate, reason));
        }

        fn refuse(&mut self, coordinate: [usize; 2], reason: Reason) {
            self.refused += 1;
            self.note(coordinate, reason);
        }

        fn command(
            &mut self,
            coordinate: [usize; 2],
            mnemonic: &str,
            typed_cpp: bool,
            left: FixedMap,
            right: FixedMap,
        ) {
            match left.compare(right) {
                Ok(()) => {
                    let cpp = typed_cpp && mnemonic == "CppCompile";
                    self.cpp_maps += usize::from(cpp);
                    self.command_exact += 1;
                    self.command_empty += usize::from(left.count == 0);
                    match (left.order, right.order) {
                        (Some(left), Some(right)) if left == right => {
                            self.ordered_exact += 1;
                            self.cpp_ordered += usize::from(cpp);
                        }
                        (Some(_), Some(_)) => {
                            self.ordered_differences += 1;
                            self.first_order_difference.get_or_insert(coordinate);
                        }
                        _ => self.order_unavailable += 1,
                    }
                }
                Err(reason @ "fixed_environment_keys_differ") => {
                    self.key_differences += 1;
                    self.note(coordinate, reason);
                }
                Err(reason @ "fixed_environment_value_unresolved") => {
                    self.value_unresolved += 1;
                    // The bounded mnemonic census can fold Rustc into "other".
                    self.rustc_value_unresolved += usize::from(mnemonic == "Rustc");
                    self.value_unresolved_mnemonics.add(mnemonic);
                    self.first_value_unresolved.get_or_insert(coordinate);
                    self.note(coordinate, reason);
                }
                Err(reason) => self.refuse(coordinate, reason),
            }
        }

        fn report(&self, count: usize) -> Value {
            let matched =
                self.command_exact != 0 && self.command_exact + self.native_inapplicable == count;
            json!({
                "scope": "canonical_fixed_environment_map",
                "matched": matched,
                "paired_actions": count,
                "command_exact": self.command_exact,
                "empty_map_exact": self.command_empty,
                "cpp_compile": {
                    "roster": self.cpp_roster,
                    "maps": self.cpp_maps,
                    "ordered": self.cpp_ordered,
                },
                "key_differences": self.key_differences,
                "value_unresolved": self.value_unresolved,
                "native_inapplicable": self.native_inapplicable,
                "native_unproved": self.native_unproved,
                "refused": self.refused,
                "first_open": self.first_open,
                "first_value_unresolved": self.first_value_unresolved,
                "declaration_order": {
                    "matched": matched && self.ordered_exact == self.command_exact,
                    "exact": self.ordered_exact,
                    "different": self.ordered_differences,
                    "unavailable": self.order_unavailable,
                    "first_difference": self.first_order_difference,
                },
            })
        }
    }

    fn native_environment_text_requires_unique_identity_and_positive_marker() {
        let key = "a".repeat(64);
        let row = |family: &str, body: &str| {
            format!(
                "action 'manifest'\n  Mnemonic: {family}\n  Target: @@//:bin\n  Configuration: opt\n  Execution platform: @@//:platform\n  ActionKey: {key}\n{body}\n"
            )
        };
        let source = row("SourceSymlinkManifest", "  IsExecutable: false\n");
        let repo = row("RepoMappingManifest", "  IsExecutable: false\n");
        let tree = row("SymlinkTree", "  Environment: [PATH=/usr/bin]\n");
        let raw = [source.as_str(), repo.as_str(), tree.as_str()].concat();
        let mut roster = NativeTextRoster::parse(raw.as_bytes()).unwrap();
        roster.observe(
            "SourceSymlinkManifest",
            "@@//:bin",
            "opt",
            Some("@@//:platform"),
            &key,
            1,
            true,
        );
        roster.observe(
            "RepoMappingManifest",
            "@@//:bin",
            "opt",
            Some("@@//:platform"),
            &key,
            2,
            true,
        );
        roster.observe(
            "SymlinkTree",
            "@@//:bin",
            "opt",
            Some("@@//:platform"),
            &key,
            3,
            true,
        );
        let (claims, report) = roster.finish();
        assert_eq!(
            claims,
            [
                (1, TextClaim::SourceManifest),
                (2, TextClaim::RepoManifest),
                (3, TextClaim::TreePair("PATH", "/usr/bin"))
            ]
        );
        assert_eq!(report["joined"], 3);
        let repeated = [source.as_str(), source.as_str(), repo.as_str()].concat();
        let mut roster = NativeTextRoster::parse(repeated.as_bytes()).unwrap();
        roster.observe(
            "SourceSymlinkManifest",
            "@@//:bin",
            "opt",
            Some("@@//:platform"),
            &key,
            1,
            true,
        );
        roster.observe(
            "RepoMappingManifest",
            "@@//:bin",
            "opt",
            Some("@@//:platform"),
            &key,
            2,
            true,
        );
        roster.observe(
            "RepoMappingManifest",
            "@@//:bin",
            "opt",
            Some("@@//:platform"),
            &key,
            3,
            false,
        );
        let (claims, report) = roster.finish();
        assert!(claims.is_empty());
        assert_eq!(report["ambiguous"], 2);
        let mut roster = NativeTextRoster::parse(source.as_bytes()).unwrap();
        roster.observe(
            "SourceSymlinkManifest",
            "@@//:other",
            "opt",
            Some("@@//:platform"),
            &key,
            1,
            true,
        );
        roster.observe(
            "SourceSymlinkManifest",
            "@@//:bin",
            "dbg",
            Some("@@//:platform"),
            &key,
            2,
            true,
        );
        roster.observe(
            "SourceSymlinkManifest",
            "@@//:bin",
            "opt",
            Some("@@//:other"),
            &key,
            3,
            true,
        );
        roster.observe(
            "SourceSymlinkManifest",
            "@@//:bin",
            "opt",
            Some("@@//:platform"),
            &key,
            4,
            false,
        );
        assert!(roster.finish().0.is_empty());
        let absent = row("SourceSymlinkManifest", "");
        let mut roster = NativeTextRoster::parse(absent.as_bytes()).unwrap();
        roster.observe(
            "SourceSymlinkManifest",
            "@@//:bin",
            "opt",
            Some("@@//:platform"),
            &key,
            1,
            true,
        );
        assert!(roster.finish().0.is_empty());
        let mut roster = NativeTextRoster::parse(source.as_bytes()).unwrap();
        roster.observe(
            "SourceSymlinkManifest",
            "@@//:bin",
            "opt",
            Some("@@//:platform"),
            &"b".repeat(64),
            1,
            true,
        );
        assert!(roster.finish().0.is_empty());
        assert!(text_pair("  Environment: [A=x, B=y]").is_none());
        assert!(text_pair("  Environment: [A=one\\u1234]").is_none());
        assert!(text_pair("  Environment: [A=one]two]").is_none());
    }

    #[test]
    fn tree_constructor_verdict_requires_complete_uncapped_coverage() {
        let mut totals = Totals::default();
        let report = |totals: &Totals| {
            totals.tree_constructor_report(34, edges::MAX_ACTION_INPUT_MEMBERSHIPS - 100)
        };
        for i in 0..32 {
            let family = format!("Native{i}");
            totals.observe_paired_family(&family);
            totals.native_unproved_mnemonics.add(&family);
        }
        assert_eq!(report(&totals)["matched"], false);
        for _ in 0..2 {
            totals.observe_paired_family("SymlinkTree");
            totals.native_unproved_mnemonics.add("SymlinkTree");
        }
        assert_eq!(totals.native_unproved_mnemonics.rows["other"], 2);
        totals.tree_fixed_observed = [1, 0];
        totals.tree_fixed_proved = 1;
        totals.tree_constructor_proved = 1;
        assert_eq!(report(&totals)["matched"], false);
        totals.tree_fixed_observed = [2, 0];
        totals.tree_fixed_proved = 2;
        assert_eq!(report(&totals)["matched"], false);
        totals.tree_constructor_proved = 2;
        let complete = report(&totals);
        assert_eq!(complete["matched"], true);
        for field in ["raw_unproved", "candidates", "proved", "action_key_fingerprint_open"] {
            assert_eq!(complete[field], 2);
        }
        totals.tree_fixed_observed = [1, 1];
        assert_eq!(report(&totals)["matched"], false);
        totals.tree_fixed_observed = [2, 0];
        totals.tree_fixed_proved = 1;
        assert_eq!(report(&totals)["matched"], false);
        totals.tree_fixed_proved = 2;
        totals.tree_constructor_first_open = Some(([3, 7], "tree_constructor_membership"));
        assert_eq!(report(&totals)["matched"], false);
        totals.tree_constructor_first_open = None;
        totals.refuse([9, 10], "fixed_environment_limit");
        assert_eq!(report(&totals)["matched"], false);
    }

    #[test]
    fn tree_constructor_requires_exact_manifest_chain() {
        let classes = [
            NativeClass::RepoManifest,
            NativeClass::SourceManifest,
            NativeClass::TreeFixedMap,
            NativeClass::RunfilesTree,
        ];
        let input = |action| {
            edges::InputRef::Produced { action, output: 0 }
                .pack()
                .unwrap()
        };
        let first = 5;
        let row =
            |family: &str, output: &str, inputs: Vec<edges::PackedInputRef>| edges::EdgeAction {
                owner: "@@//:bin".to_owned(),
                owner_id: 1,
                config_id: 1,
                role: inventory::ConfigurationRole::Target,
                family: family.to_owned(),
                outputs: vec![inventory::OutputPath::Bin(output.to_owned())],
                solib_portable_output: None,
                inputs: Some(inputs.into_boxed_slice()),
                source_inputs: Box::default(),
                source_symlink: None,
                repeated: 0,
            };
        let rows = || {
            [
                row("RepoMappingManifest", "pkg/bin.repo_mapping", vec![]),
                row("SourceSymlinkManifest", "pkg/bin.runfiles_manifest", vec![]),
                row(
                    "SymlinkTree",
                    "pkg/bin.runfiles/MANIFEST",
                    vec![input(first + 1)],
                ),
                row(
                    "RunfilesTree",
                    "pkg/bin.runfiles",
                    vec![input(0), input(first), input(first + 2)],
                ),
            ]
        };
        let mut remaining = edges::MAX_ACTION_INPUT_MEMBERSHIPS;
        assert_eq!(
            tree_constructor_membership(&rows(), first, classes, &mut remaining),
            Ok(())
        );
        let spent = edges::MAX_ACTION_INPUT_MEMBERSHIPS - remaining;
        assert!(spent > 0);
        let mut short = spent - 1;
        assert_eq!(
            tree_constructor_membership(&rows(), first, classes, &mut short),
            Err("tree_constructor_work")
        );
        assert_eq!(short, spent - 1);
        let mut exact = spent;
        assert_eq!(
            tree_constructor_membership(&rows(), first, classes, &mut exact),
            Ok(())
        );
        assert_eq!(exact, 0);
        let check = |rows: &[edges::EdgeAction], classes| {
            let mut work = edges::MAX_ACTION_INPUT_MEMBERSHIPS;
            tree_constructor_membership(rows, first, classes, &mut work)
        };
        let mut foreign = rows();
        foreign[1].owner_id = 2;
        assert_eq!(check(&foreign, classes), Err("tree_constructor_owner"));
        let mut foreign = rows();
        foreign[3].config_id = 2;
        assert_eq!(check(&foreign, classes), Err("tree_constructor_owner"));
        let mut explicit = rows();
        explicit[1].outputs = vec![inventory::OutputPath::Bin(
            "pkg/bin.runfiles.symlink_tree_manifest".to_owned(),
        )];
        assert_eq!(check(&explicit, classes), Err("tree_constructor_output"));
        let mut public = rows();
        public[2].outputs = vec![inventory::OutputPath::Bin(
            "pkg/other.runfiles/MANIFEST".to_owned(),
        )];
        assert_eq!(check(&public, classes), Err("tree_constructor_output"));
        let mut disabled = rows();
        disabled[3].inputs =
            Some(vec![input(0), input(first), input(first + 1)].into_boxed_slice());
        assert_eq!(
            check(&disabled, classes),
            Err("tree_constructor_membership")
        );
        let mut missing_repo = rows();
        missing_repo[3].inputs = Some(vec![input(0), input(first + 2)].into_boxed_slice());
        assert_eq!(
            check(&missing_repo, classes),
            Err("tree_constructor_membership")
        );
        let mut both = rows();
        both[3].inputs =
            Some(vec![input(first), input(first + 1), input(first + 2)].into_boxed_slice());
        assert_eq!(check(&both, classes), Err("tree_constructor_membership"));
        let mut mistaken = rows();
        mistaken[2].inputs = Some(vec![input(first)].into_boxed_slice());
        assert_eq!(
            check(&mistaken, classes),
            Err("tree_constructor_membership")
        );
        let mut foreign_class = classes;
        foreign_class[3] = NativeClass::Unproved;
        assert_eq!(
            check(&rows(), foreign_class),
            Err("tree_constructor_native_class")
        );
    }

    #[test]
    fn release_fixed_requires_singleton_outputs_in_the_two_configurations() {
        let root = crate::runtime::configured_output::test_root();
        for role in 0..2 {
            let path = RELEASE_OUTPUTS[role];
            let file = ActionOutput::new(root.clone(), path, ActionOutputKind::File);
            let mut row = edges::EdgeAction {
                owner: RELEASE_PRODUCERS[role].to_owned(),
                owner_id: role + 1,
                config_id: if role == 0 { 9 } else { 3 },
                role: inventory::ConfigurationRole::Target,
                family: "Rustc".to_owned(),
                outputs: vec![inventory::OutputPath::Bin(path.to_owned())],
                solib_portable_output: None,
                inputs: Some(Box::default()),
                source_inputs: Box::default(),
                source_symlink: None,
                repeated: 0,
            };
            let check = |outputs: &[ActionOutput], row: &edges::EdgeAction, slot| {
                exact_release_output(outputs, row, 3, slot, role).is_some()
            };
            let sole = std::slice::from_ref(&file);
            assert!(check(sole, &row, 0));
            assert!(!check(sole, &row, 1));
            assert!(!check(&[file.clone(), file.clone()], &row, 0));
            for wrong in [
                ActionOutput::new(root.clone(), "other", ActionOutputKind::File),
                ActionOutput::new(root.clone(), path, ActionOutputKind::Directory),
                ActionOutput::new_constant(root.clone(), path),
            ] {
                assert!(!check(&[wrong], &row, 0));
            }
            row.outputs
                .push(inventory::OutputPath::Bin("other".to_owned()));
            assert!(!check(sole, &row, 0));
            row.outputs.truncate(1);
            row.owner = RELEASE_PRODUCERS[1 - role].to_owned();
            assert!(!check(sole, &row, 0));
            row.owner = RELEASE_PRODUCERS[role].to_owned();
            row.role = inventory::ConfigurationRole::Exec;
            assert!(!check(sole, &row, 0));
            row.role = inventory::ConfigurationRole::Target;
            row.config_id = if role == 0 { 3 } else { 9 };
            assert!(!check(sole, &row, 0));
            row.config_id = 0;
            assert!(!check(sole, &row, 0));
        }
    }

    #[test]
    fn release_fixed_counts_unresolved_rustc_after_mnemonic_overflow() {
        let read = |value| {
            FixedMap::capture(
                [Ok(("KEY", value))].into_iter(),
                &mut Allowance::default(),
                true,
            )
            .unwrap()
        };
        let left = read("left");
        let right = read("right");
        let mut totals = Totals::default();
        for i in 0..32 {
            totals.command([i, i], &format!("Other{i}"), false, left, right);
        }
        totals.command([32, 32], "Rustc", false, left, left);
        totals.command([33, 33], "Rustc", false, left, right);
        assert_eq!(totals.rustc_value_unresolved, 1);
        totals.command([34, 34], "Rustc", false, left, right);
        assert_eq!(totals.rustc_value_unresolved, 2);
        assert_eq!(totals.value_unresolved_mnemonics.rows.get("Rustc"), None);
        assert_eq!(
            totals.value_unresolved_mnemonics.rows.get("other"),
            Some(&2)
        );
    }

    #[test]
    fn release_fixed_requires_both_changed_generated_paths_and_declaration_order() {
        let exact = [
            (
                RELEASE_RUSTC_KEYS[0],
                "${pwd}/external/platforms+/slug_bootstrap_profile/admission.tsv",
            ),
            (
                RELEASE_RUSTC_KEYS[1],
                "${pwd}/external/platforms+/slug_bootstrap_profile/worker.digest",
            ),
            (
                RELEASE_RUSTC_KEYS[2],
                "${pwd}/bazel-out/release/bin/app/slug_repository_helper_v2/repository_helper_image",
            ),
            (
                RELEASE_RUSTC_KEYS[3],
                "${pwd}/bazel-out/config/bin/app/slug_reapi_v2/worker/native_support_worker",
            ),
            ("A", "literal"),
        ];
        let project = |rows: &[(&str, &str)]| {
            release_fixed_projection(rows.iter().copied().map(Some), [(7, 0), (11, 0)])
        };
        let expected = project(&exact).unwrap();
        let mut other = exact;
        other[2].1 =
            "${pwd}/bazel-out/other/bin/app/slug_repository_helper_v2/repository_helper_image";
        let partial = ReleaseFixedVerdict::compare(&expected, &project(&other).unwrap());
        assert!(partial.normalized && partial.ordered);
        assert_eq!(partial.changed, 1);
        assert!(!partial.matched(1));
        other[3].1 = "${pwd}/bazel-out/slug/bin/app/slug_reapi_v2/worker/native_support_worker";
        let equivalent = project(&other).unwrap();
        let verdict = ReleaseFixedVerdict::compare(&expected, &equivalent);
        assert!(verdict.matched(1));
        assert!(!verdict.matched(0));
        assert!(!verdict.matched(2));
        assert_eq!(expected.map, equivalent.map);
        assert_eq!(expected.ordered, equivalent.ordered);
        assert_ne!(expected.generated, equivalent.generated);
        other.swap(1, 2);
        let reordered = project(&other).unwrap();
        assert_eq!(expected.map, reordered.map);
        assert_ne!(expected.ordered, reordered.ordered);
        let verdict = ReleaseFixedVerdict::compare(&expected, &reordered);
        assert_eq!(verdict.changed, 2);
        assert!(verdict.normalized && !verdict.ordered);
        assert!(!verdict.matched(1));
        other.swap(1, 2);
        other[4].1 = "different";
        assert!(!ReleaseFixedVerdict::compare(&expected, &project(&other).unwrap()).matched(1));
        assert_ne!(
            expected.map,
            release_fixed_projection(exact.iter().copied().map(Some), [(7, 1), (11, 0)])
                .unwrap()
                .map
        );
        for invalid in [
            "bazel-out/config/bin/file",
            "$${pwd}/bazel-out/config/bin/file",
            "${pwd}/${pwd}/file",
            "${pwd}/../file",
            "${pwd}/file/",
        ] {
            assert!(release_fixed_path(invalid).is_none());
        }
        other = exact;
        other[0].1 = "${pwd}/external/foreign/slug_bootstrap_profile/admission.tsv";
        assert!(project(&other).is_none());
        other = exact;
        other[4].1 = "different";
        assert_ne!(expected.map, project(&other).unwrap().map);
        other[4] = exact[3];
        assert!(project(&other).is_none());
    }

    #[test]
    fn native_environment_keys_require_exact_bazel_class_and_slug_action_kind() {
        native_environment_text_requires_unique_identity_and_positive_marker();
        use slug_build_api_v2::{ActionOutput, ArtifactInputs, DerivedArtifactRoot,
            RetainedCommandLine, RetainedSpawnInvocation, SpawnExecutable, SpawnSpec, SymlinkSpec};
        use slug_configuration_v2::SlugConfiguration;
        use slug_configuration_v2::native::host::{AutoCpuToken, HostConversionInputs, HostPathFlavor};
        use slug_identity_v2::CanonicalLabel;
        use std::sync::Arc;

        let keys = NativeKeys::new();
        assert_eq!(keys.symlink, "c90914cc1e7ea06f84518cf4f179e63dbd20dad9358a550644494828e4a4ed28");
        // This value occurs in the pinned rules-rust-073-toolchain-owner
        // oracle's actual RunfilesTree rows, in addition to the source codec.
        assert_eq!(keys.runfiles_tree, "64524680ae352918974e5de22f89166472d4f41ef8c12369e8c62a2141413139");
        let raw = |mnemonic: &str, key: &str| json!({
            "mnemonic": mnemonic, "actionKey": key, "outputIds": [1], "primaryOutputId": 1,
        });
        let link = raw("Symlink", &keys.symlink);
        let executable = raw("ExecutableSymlink", &keys.symlink);
        let tree = raw("RunfilesTree", &keys.runfiles_tree);
        let wrong = raw("Symlink", &keys.runfiles_tree);
        // Actual different Spawn key from the pinned oracle cannot authenticate
        // the native class even if its mnemonic is replaced.
        let spawn = raw("Symlink", "b250e7fb4b1b5dc85396ae35eff3010711737d1e0b9fbe6d6517c243bbe0a3a4");
        let symlink_tree = raw("SymlinkTree", &keys.runfiles_tree);
        let mut nonempty = link.clone();
        nonempty["environmentVariables"] = json!([{"key": "A", "value": ""}]);
        let mut command = link.clone();
        command["arguments"] = json!(["cmd"]);
        let mut absent_output = link.clone();
        absent_output.as_object_mut().unwrap().remove("primaryOutputId");
        let captured = BazelCapture::capture(&[&link, &executable, &tree, &wrong, &spawn,
            &symlink_tree, &nonempty, &command, &absent_output]).unwrap();
        assert_eq!(captured.0.iter().map(|row| row.unwrap().native).collect::<Vec<_>>(), [
            NativeClass::ArtifactSymlink, NativeClass::ExecutableSymlink, NativeClass::RunfilesTree,
            NativeClass::Unproved, NativeClass::Unproved, NativeClass::Unproved,
            NativeClass::Unproved, NativeClass::Unproved, NativeClass::Unproved,
        ]);
        assert_eq!(captured.0[6].unwrap().count, 1);

        // The matching Slug side is a nominal action spec, never just a mnemonic.
        let host = HostConversionInputs::new(Some(AutoCpuToken::K8), Some(HostPathFlavor::Unix),
            None, Arc::from([]), Arc::from([])).unwrap();
        let root = DerivedArtifactRoot::bin(SlugConfiguration::default_target(&host).unwrap()).unwrap();
        let output = ActionOutput::new(root, "link", ActionOutputKind::File);
        let input = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:input").unwrap());
        let symlink = ActionSpec::symlink(SymlinkSpec::new(output.clone(),
            SymlinkTarget::Artifact { input: input.clone(), require_executable: false, use_exec_root_for_source: false },
            None::<&str>));
        let spawn = ActionSpec::spawn(SpawnSpec::new(
            RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(input)),
            RetainedCommandLine::new(Vec::new()),
            ArtifactInputs::new(Vec::new()), ArtifactInputs::new(Vec::new()),
            vec![output], None, Default::default(), Default::default(), "Symlink", None::<&str>,
        ));
        assert!(NativeClass::ArtifactSymlink.matches_spec(&symlink));
        assert!(!NativeClass::ArtifactSymlink.matches_spec(&spawn));
        assert!(!NativeClass::ExecutableSymlink.matches_spec(&symlink));
        assert!(!NativeClass::RunfilesTree.matches_spec(&symlink));

        let output=["bazel-out","k8-opt","bin","_solib_k8","libexample.so"];
        let input=["bazel-out","k8-opt","bin","pkg","libexample.so"];
        let row=raw("SolibSymlink","ce6a17031fa8c97fb6f40d0d66d65441559ee0a5e015faa4d862c52271d3f49f");
        let quote=2+output.iter().chain(&input).map(|part|1+part.len().div_ceil(64)).sum::<usize>();
        let mut paid=quote;
        assert!(proved_solib_path_key(&row,&output,&input,&mut paid));
        assert_eq!(paid,0);
        assert!(!proved_solib_path_key(&row,&output,&input,&mut (quote-1)));
        let wrong=["bazel-out","k8-opt","bin","pkg","other.so"];
        assert!(!proved_solib_path_key(&row,&output,&wrong,&mut 256));
        let long="a".repeat(120)+".so";
        let wide=["bazel-out","k8-opt","bin","pkg",long.as_str()];
        assert_eq!(hex::encode(solib_path_key(&output,&wide).unwrap()),"0eb2e4f00fcb1ce3ef85b41b96fce06463f33aef790b3a3f74cf70672af87352");
        let mut captured=BazelCapture::capture(&[&row]).unwrap();
        captured.record_solib_path_key(0);
        assert_eq!(captured.0[0].unwrap().native,NativeClass::SolibPathKey);
        assert_eq!(build_info_template_role(&["external","bazel_tools","tools","build_defs","build_info","templates","non_volatile_file.h.template"]),Some(0));
        assert_eq!(build_info_template_role(&["external","bazel_tools","tools","build_defs","build_info","templates","volatile_file.h.template"]),Some(1));
        assert_eq!(build_info_template_role(&["external","foreign","tools","build_defs","build_info","templates","non_volatile_file.h.template"]),None);
        assert!(build_info_output_role("pkg/volatile_file.h",true));
        assert!(!build_info_output_role("pkg/volatile_file.h",false));
        assert!(!build_info_output_role("pkg/other.h",true));
        assert!(build_info_owner_role("@@bazel_tools//tools/build_defs/build_info:cc_build_info"));
        assert!(!build_info_owner_role("@@foreign//tools/build_defs/build_info:cc_build_info"));
        assert!(!build_info_owner_role("@@bazel_tools//tools/build_defs/build_info:java_build_info"));
        let mut build=raw("TranslateBuildInfo","d507386ee250e41f71680e792762dd3138b90022e87340368781bf8a892036e2");
        build["executionPlatform"]=json!("@@platforms//host:host");
        let mut paid=32;
        assert!(proved_build_info_host_key(&build,false,&mut paid));
        assert_eq!(paid,0);
        assert!(!proved_build_info_host_key(&build,false,&mut 31));
        assert!(!proved_build_info_host_key(&build,true,&mut 32));
        // The earlier key used the bundled members' content digests.
        build["actionKey"]=json!("ca8184d9b4f66b6003928ea167b2fd41dccd682cfef0d0214952ec5f4dbcc054");
        assert!(!proved_build_info_host_key(&build,false,&mut 32));
        build["actionKey"]=json!("18060b5ae768082fda1ed253555618e224ae9c4ef067d5b0872f958bca5016f6");
        assert!(!proved_build_info_host_key(&build,true,&mut 32));
        build["actionKey"]=json!("4f311d2d8c7a42e91b7ac4a7d9450076be593bdb91bb856e279f546fbfcbf358");
        assert!(proved_build_info_host_key(&build,true,&mut 32));
        build["executionPlatform"]=json!("@@platforms+//host:host");
        assert!(!proved_build_info_host_key(&build,true,&mut 32));
        build["actionKey"]=json!("4ceccabb3006348c9daf13dbb14e260fa6ec477a6fbc7b8e71b8873ca8695fcc");
        assert!(proved_build_info_host_key(&build,true,&mut 32));
        build["executionPlatform"]=json!("@@platforms//host:host");
        build["actionKey"]=json!("4f311d2d8c7a42e91b7ac4a7d9450076be593bdb91bb856e279f546fbfcbf358");
        build["arguments"]=json!(["foreign"]);
        assert!(!proved_build_info_host_key(&build,true,&mut 32));
        build.as_object_mut().unwrap().remove("arguments");
        build["executionInfo"]=json!([{"key":"foreign","value":"1"}]);
        assert!(!proved_build_info_host_key(&build,true,&mut 32));
        build.as_object_mut().unwrap().remove("executionInfo");
        build["executionPlatform"]=json!("@@//:foreign");
        assert!(!proved_build_info_host_key(&build,true,&mut 32));
        build["executionPlatform"]=json!("@@platforms//host:host");
        build.as_object_mut().unwrap().remove("primaryOutputId");
        assert!(!proved_build_info_host_key(&build,true,&mut 32));

        let root=DerivedArtifactRoot::bin(SlugConfiguration::default_target(&host).unwrap()).unwrap();
        let owner=AnalysisConfiguredTargetKey::new(CanonicalLabel::parse("@@//:bin").unwrap(),
            root.configuration().canonical_bytes_backing().clone());
        let foreign=AnalysisConfiguredTargetKey::new(CanonicalLabel::parse("@@//:other").unwrap(),
            root.configuration().canonical_bytes_backing().clone());
        let out=ActionOutput::new(root.clone(),"bin.runfiles/MANIFEST",ActionOutputKind::File);
        let donor=ActionOutput::new(root,"bin.runfiles_manifest",ActionOutputKind::File);
        let manifest=AnalysisArtifact::Derived{owner:owner.clone(),output:out.clone()};
        let input=AnalysisArtifact::Derived{owner:owner.clone(),output:donor.clone()};
        let wrong=AnalysisArtifact::Derived{owner:foreign,output:donor};
        assert!(exact_tree_manifest_roles(&owner,std::slice::from_ref(&out),&out,&manifest,&input));
        assert!(!exact_tree_manifest_roles(&owner,std::slice::from_ref(&out),&out,&manifest,&wrong));
        assert!(!exact_tree_manifest_roles(&owner,std::slice::from_ref(&out),&out,&manifest,&manifest));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cpp_fixed_order_uses_retained_path_then_pwd_and_final_values() {
        let captured = |declared: &[(&str, &str)],
                        requirements: &[(&str, &str)],
                        final_rows: &[(&str, &str)]| {
            let environment = RetainedActionEnvironment::from_channels(
                CanonicalStringMap::from_pairs(declared.iter().copied()),
                Default::default(),
            );
            capture_cpp_fixed(
                &environment,
                &CanonicalStringMap::from_pairs(requirements.iter().copied()),
                &CanonicalStringMap::from_pairs(final_rows.iter().copied()),
                &mut Allowance::default(),
            )
            .unwrap()
        };
        let path = [("PATH", "original")];
        let final_rows = [("PATH", "feature-path"), ("PWD", "feature-pwd")];
        let expected = FixedMap::capture(
            final_rows.into_iter().map(Ok),
            &mut Allowance::default(),
            true,
        )
        .unwrap();
        assert_eq!(captured(&path, &[], &final_rows), expected);

        // The same effective map could come entirely from features, a declared
        // PWD, or a feature-provided PWD when native insertion was disabled.
        for other in [
            captured(&[], &[], &final_rows),
            captured(&[("PWD", "first")], &[], &final_rows),
            captured(&final_rows, &[], &final_rows),
            captured(&path, &[("requires-darwin", "")], &final_rows),
        ] {
            assert_eq!(other.compare(expected), Ok(()));
            assert_eq!(other.order, None);
        }
        for rows in [
            &final_rows[..1],
            &[final_rows[0], ("EXTRA", "v")],
            &[final_rows[0], final_rows[1], ("EXTRA", "v")],
        ] {
            assert_eq!(captured(&path, &[], rows).order, None);
        }
    }

    #[test]
    fn cpp_fixed_roster_includes_refusals_and_separates_map_from_order() {
        let mut totals = Totals::default();
        let rows = [("PATH", "one"), ("PWD", "two")];
        let capture = |rows: [(&str, &str); 2], order| {
            FixedMap::capture(rows.into_iter().map(Ok), &mut Allowance::default(), order).unwrap()
        };
        let exact = capture(rows, true);
        let wrong = capture([rows[0], ("PWD", "wrong")], true);
        for i in 6..38 {
            let name = format!("Other{i}");
            totals.observe_paired_family(&name);
            totals.command([i, i], &name, false, exact, wrong);
        }
        for (i, (left, right, typed)) in [
            (exact, exact, true),
            (capture([rows[1], rows[0]], true), exact, true),
            (exact, capture(rows, false), true),
            (exact, wrong, true),
            (exact, exact, false),
        ]
        .into_iter()
        .enumerate()
        {
            totals.observe_paired_family("CppCompile");
            totals.command([i, i], "CppCompile", typed, left, right);
        }
        totals.observe_paired_family("CppCompile");
        totals.refuse([5, 5], "fixed_environment_limit");
        assert_eq!(totals.covered(), 38);
        assert_eq!(
            totals.value_unresolved_mnemonics.rows.get("other"),
            Some(&1)
        );
        assert_eq!(
            totals.report(38)["cpp_compile"],
            json!({"roster":6,"maps":3,"ordered":1})
        );
        assert_eq!(totals.ordered_differences, 1);
        assert_eq!(totals.order_unavailable, 1);
        assert_eq!(totals.first_order_difference, Some([1, 1]));
    }

    #[test]
    fn fixed_map_comparison_preserves_keys_values_and_independent_order() {
        fn read(raw: &[(&str, &str)]) -> FixedMap {
            FixedMap::capture(raw.iter().copied().map(Ok), &mut Allowance::default(), true).unwrap()
        }
        let left = read(&[("B", ""), ("A", "bazel-out/one/bin/x")]);
        let reordered = read(&[("A", "bazel-out/one/bin/x"), ("B", "")]);
        assert_eq!(left.compare(reordered), Ok(()));
        assert_ne!(left.order, reordered.order);
        assert_eq!(
            left.compare(read(&[("A", "bazel-out/one/bin/x")])),
            Err("fixed_environment_keys_differ")
        );
        assert_eq!(
            left.compare(read(&[("B", ""), ("A", "bazel-out/two/bin/x")])),
            Err("fixed_environment_value_unresolved")
        );
        assert_eq!(
            FixedMap::capture(
                [Ok(("A", "")), Ok(("A", ""))].into_iter(),
                &mut Allowance::default(),
                true
            ),
            Err("duplicate_fixed_environment_key")
        );
        let mut limit = Allowance {
            fields: 1,
            bytes: 1,
            exhausted: false,
        };
        assert_eq!(
            FixedMap::capture([Ok(("A", "x"))].into_iter(), &mut limit, true),
            Err("fixed_environment_limit")
        );
        assert_eq!(
            FixedMap::capture(std::iter::empty(), &mut limit, true),
            Err("fixed_environment_limit")
        );
        assert_eq!(invert(&[2, 0, 1], 3, 3), Ok(vec![1, 2, 0]));
        assert!(invert(&[0, 0], 2, 2).is_err());
        assert!(invert(&[0, 2], 2, 2).is_err());
        let raw = json!({"environmentVariables": [{"key": "B"}, {"key": "A", "value": "bazel-out/one/bin/x"}]});
        let duplicate = json!({"environmentVariables": [{"key": "A"}, {"key": "A"}]});
        let unknown = json!({"environmentVariables": [{"key": "A", "unknown": "x"}]});
        let parsed = BazelCapture::capture(&[&raw, &duplicate, &unknown]).unwrap();
        assert_eq!(parsed.0[0], Ok(left));
        assert_eq!(parsed.0[1], Err("duplicate_fixed_environment_key"));
        assert_eq!(parsed.0[2], Err("invalid_bazel_fixed_environment"));
        let mut totals = Totals::default();
        totals.command([1, 0], "Rustc", false, left, reordered);
        let report = totals.report(1);
        assert_eq!(report["matched"], true);
        assert_eq!(report["declaration_order"]["matched"], false);
        assert_eq!(
            report["declaration_order"]["first_difference"],
            json!([1, 0])
        );
    }
}


// The host decodes the original terminal lines as one independent projection.
// This private fixture neither executes the selected action nor observes CAS.
fn cache_rustc_stage1_projection_packet(stderr: &str) -> serde_json::Value {
    let mut packet = [None; 3];
    let open = |reason| serde_json::json!({"status":"open","reason":reason});
    for line in stderr.lines() {
        let (slot, max) = if line.starts_with(r#"{"slug_cache_rustc_parameter_projection":"#) {
            (2, 4096)
        } else if line.starts_with(r#"{"slug_aquery_prerequisites":"#) {
            (1, 256)
        } else if line.starts_with(r#"{"slug_graph_receipt":"#) {
            if line.len() >= 4096 {
                return open("terminal_section_invalid");
            }
            let Ok(row) = serde_json::from_str::<serde_json::Value>(line) else {
                return open("terminal_section_invalid");
            };
            if row["slug_graph_receipt"]["section"].as_str() != Some("aquery_declarations") {
                continue;
            }
            (0, 512)
        } else {
            continue;
        };
        if line.len() >= max || packet[slot].replace(line).is_some() {
            return open("terminal_packet_invalid");
        }
    }
    match packet {
        [Some(declaration), Some(prerequisites), Some(projection)] => {
            serde_json::json!({"status":"projection_only","packet":[declaration,prerequisites,projection]})
        }
        _ => open("terminal_projection_unavailable"),
    }
}

#[test]
fn cache_rustc_stage1_packet_is_bounded_and_rejects_duplicate_anchors() {
    let declaration = r#"{"slug_graph_receipt":{"section":"aquery_declarations"}}"#;
    let prerequisites = r#"{"slug_aquery_prerequisites":{}}"#;
    let projection = r#"{"slug_cache_rustc_parameter_projection":{}}"#;
    let raw = [declaration, prerequisites, projection].join("\n");
    let packet = cache_rustc_stage1_projection_packet(&raw);
    assert_eq!(packet["status"], "projection_only");
    assert_eq!(packet["packet"], serde_json::json!([declaration, prerequisites, projection]));
    assert_eq!(
        cache_rustc_stage1_projection_packet(&format!("{raw}\n{projection}"))["reason"],
        "terminal_packet_invalid",
    );
    assert_eq!(
        cache_rustc_stage1_projection_packet(declaration)["reason"],
        "terminal_projection_unavailable",
    );
    let oversized = format!("{declaration}\n{prerequisites}\n{{\"slug_cache_rustc_parameter_projection\":\"{}\"}}",
        "a".repeat(4096));
    assert_eq!(cache_rustc_stage1_projection_packet(&oversized)["reason"], "terminal_packet_invalid");
}
