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
    const TARGET: &str = "//app/slug_cli_v2:slug";
    const ROOT_OWNER: &str = "@@//app/slug_cli_v2:slug";
    let fixture = fixture::manifest();
    let bootstrap = fixture::is_installed_bootstrap(&fixture);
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
    let dep_info = fixture.get("dep_info_observable").map(|_| dep_info::DepInfoInputs::read(&fixture));
    let dep_rows = dep_info.as_ref().map(dep_info::DepInfoInputs::rows);
    let crate_info = fixture.get("crate_info_observable").map(|_| crate_info::CrateInfoInputs::read(&fixture));
    let crate_rows = crate_info.as_ref().map(crate_info::CrateInfoInputs::rows);
    let cc_info = fixture
        .get("cc_info_observable")
        .map(|_| cc_info::CcInfoInputs::read(&fixture));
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
    let dirname_stream = fixture::bazel_rustc_dirname_stream(&fixture);
    let mut bazel_dirnames = match &dirname_stream {
        Ok(Some((primary, bytes))) => Some(rustc_dirname_pair::BazelCapture::new(primary, bytes)),
        Ok(None) => None,
        Err(reason) => Some(Err(*reason)),
    };
    let mut bazel_wrapper = fixture::bazel_rustc_wrapper(&fixture).map(|bytes| {
        rustc_wrapper_pair::BazelCapture::read(&bytes?, fixture["bazel_graph_sha256"].as_str())
    });
    let logical_words = fixture::bazel_rustc_logical_words(&fixture);
    let logical_words_requested = logical_words.is_some();
    let logical_words_status = logical_words.map(|words| {
        let capture = bazel_wrapper.as_mut().and_then(|row| row.as_mut().ok()).ok_or("rustc_logical_word_wrapper_scope")?;
        capture.with_logical_words(&words?)
    });
    let mut bazel_tokens = edges::ConfigurationTokens::default();
    let file_write_bytes = fixture::bazel_file_write_text(&fixture);
    let file_write_text = file_write_bytes
        .as_ref()
        .map(|bytes| bytes.as_ref().map(Vec::as_slice).map_err(String::as_str));
    let mut fixed_environment = None;
    let contributor_capture = fixture::bazel_rustc_contributors(&fixture);
    let contributors_requested = contributor_capture.is_some();
    let contributor_status = contributor_capture.map(|bytes| {
        let capture = bazel_wrapper.as_mut().and_then(|row| row.as_mut().ok()).ok_or("rustc_cache_contributor_wrapper")?;
        capture.with_contributors(&bytes?)
    });
    let inspect_family_commands = fixture.get("inspect_family_commands").is_some_and(|value|
        value.as_bool().expect("inspect_family_commands must be a boolean"));
    let mut family_capture = fixture::bazel_family_commands(&fixture).map(|bytes| {
        cargo_build_script_fields::BazelFamilyCommands::read(&bytes?, fixture["bazel_graph_sha256"].as_str().ok_or("family_command_graph_digest")?)
    });
    let (bazel_graph, manifest, file_writes) = bazel::collect_bazel_file_fields_with_dirnames(
        &fixture::bazel_graph(&fixture),
        bootstrap.then_some(&mut bazel_tokens),
        compare_manifest,
        compare_file_write,
        bazel_crate_root.as_mut(),
        file_write_text,
        bazel_dirnames.as_mut().and_then(|capture| capture.as_mut().ok()),
        dep_files.as_mut(),
        bazel_wrapper.as_mut().and_then(|capture| capture.as_mut().ok()),
        inspect_fixed_environment.then_some(&mut fixed_environment),
        family_capture.as_mut().and_then(|row| row.as_mut().ok()),
    )
    .unwrap();
    assert!(
        bazel_graph.has_owner(ROOT_OWNER),
        "Bazel graph omits the production root"
    );
    let shared_fixture = (dep_info.is_some() || crate_info.is_some() || cc_info.is_some()
        || check_retained_cargo_normalized)
        .then(|| fixture::bootstrap_inputs(&fixture));
    let receipt_requested = inspect_family_commands || check_retained_cargo_normalized
        || bazel_dirnames.as_ref().is_some_and(Result::is_ok)
        || (bazel_dirnames.is_none() && bazel_wrapper.as_ref().is_some_and(Result::is_ok));
    let accepted = if let Some(inputs) = &shared_fixture {
        inputs.prepare_bootstrap_aquery(receipt_requested)
    } else if bootstrap {
        fixture::prepared_bootstrap_aquery_with_terminal_receipt(&fixture, receipt_requested)
    } else {
        fixture::prepared_aquery_from_manifest(&fixture, TARGET)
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
        request.as_ref().ok().map(|request| (request.ordinal, &mut rustc_inputs)),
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
        report["canonical_fixed_environment"] = result.unwrap_or_else(|reason| {
            serde_json::json!({"matched": false, "reason": reason})
        });
    }
    if let Some((fixture, capture)) = crate_root.as_ref().zip(bazel_crate_root) {
        report["rustc_crate_root"] = if report["configuration_pairs"].is_array()
            && report["edges_equal"].as_bool() == Some(true)
            && report["source_exec_paths"]["edges_equal"].as_bool() == Some(true)
        {
            fixture
                .compare(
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
    let wrapper_request = bazel_wrapper.as_ref().and_then(|result| result.as_ref().ok())
        .map(|capture| rustc_crate_root::pinned_cache_wrapper_request(evaluation, capture.wants_path_roles())
            .map(|request| request.with_logical_words(capture.wants_logical_words())));
    let path_roles_requested = bazel_wrapper.as_ref().and_then(|result| result.as_ref().ok())
        .is_some_and(rustc_wrapper_pair::BazelCapture::wants_path_roles);
    let mut family_comparison = family_capture.map(|capture| {
        let capture=capture?;
        if error.is_some() || report["configuration_pairs"].as_array().is_none()
            || report["edges_equal"]!=true || report["source_exec_paths"]["edges_equal"]!=true {return Err("family_command_edge_pairing");}
        cargo_build_script_fields::FamilyComparison::new(capture,&bazel_graph,&slug_graph,&counterparts)
            .map(|comparison| std::rc::Rc::new(std::cell::RefCell::new(comparison)))
    });
    let mut family_rendered = false;
    let mut wrapper_observed = Err("rustc_wrapper_existing_terminal_unavailable");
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
            let mut slug = Err("rustc_dirname_render_unavailable");
            let wrapper = wrapper_request.as_ref().and_then(|request| request.as_ref().ok().copied())
                .map(|request| (request, &mut wrapper_observed));
            let family=family_comparison.as_ref().and_then(|value|value.as_ref().ok())
                .map(|observer| -> std::rc::Rc<std::cell::RefCell<dyn crate::runtime::aquery_receipt::FamilyCommandObserver + '_>> { observer.clone() });
            family_rendered=family.is_some();
            let rendered=accepted.terminal().render_terminal_with_family(None,Some((request,&mut slug)),wrapper,family);
            if rendered.is_err() && family_rendered {family_comparison=Some(Err("family_command_render_unavailable"));}
            drop(rendered.map_err(|_| "rustc_dirname_render_unavailable")?);
            let slug = slug?;
            report["rustc_dirname_slug_local"] = slug.report;
            rustc_dirname_pair::compare(
                evaluation, &bazel_graph, &slug_graph, &counterparts,
                &bazel, request.ordinal, input_roles, &slug.contributors?,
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
        if accepted.terminal().render_terminal_with_family(None,None,Some((*wrapper,&mut wrapper_observed)),family).is_err() {
            wrapper_observed=Err("rustc_wrapper_render_unavailable");
            if family_rendered {family_comparison=Some(Err("family_command_render_unavailable"));}
        }
    }
    if inspect_family_commands {
        if !family_rendered && let Some(Ok(observer))=family_comparison.as_ref() {
            let observer: std::rc::Rc<std::cell::RefCell<dyn crate::runtime::aquery_receipt::FamilyCommandObserver + '_>> = observer.clone();
            if accepted.terminal().render_terminal_with_family(None,None,None,Some(observer)).is_err(){family_comparison=Some(Err("family_command_render_unavailable"));}
        }
        report["family_command_argv"] = match family_comparison.take() {
            Some(Ok(comparison))=>std::rc::Rc::try_unwrap(comparison).map(|comparison|comparison.into_inner().finish())
                .unwrap_or_else(|_|serde_json::json!({"matched":false,"reason":"family_command_observer_held"})),
            Some(Err(reason))=>serde_json::json!({"matched":false,"reason":reason}),
            None=>serde_json::json!({"matched":false,"reason":"family_command_capture_unavailable"}),
        };
    }
    drop(family_comparison);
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
                    drop(accepted.terminal().render_terminal_inner(None, Some((request, &mut observed)), None)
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
    if inspect_parameter_execution_link && report.get("cache_rustc_parameter_execution_link").is_none() {
        report["cache_rustc_parameter_execution_link"] = serde_json::json!({
            "matched": false, "reason": "rustc_parameter_execution_link_unavailable"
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
    if dep_info.is_some() || crate_info.is_some() || cc_info.is_some() {
        report["bazel_graph_sha256"] = fixture["bazel_graph_sha256"].clone();
    }
    println!("\nSLUG_GENERATED_EDGE_REPORT {report}");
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
            cargo_build_script_qualification::check_bootstrap_aquery(&fixture, |_| accepted);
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
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use slug_analysis_v2::{
        ConfiguredAction, ConfiguredCppCompileActionView, ConfiguredSpawnActionView,
    };
    use slug_build_api_v2::{ActionKind, RunfilesSupportActionSpec};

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

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct FixedMap {
        count: usize,
        keys: [u8; 32],
        values: [u8; 32],
        order: Option<[u8; 32]>,
    }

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

    pub(super) struct BazelCapture(Vec<Result<FixedMap, Reason>>);

    impl BazelCapture {
        pub(super) fn capture(actions: &[&Value]) -> Result<Self, Reason> {
            if actions.is_empty() || actions.len() > inventory::MAX_ACTIONS {
                return Err("fixed_environment_action_count");
            }
            let mut output = Vec::new();
            output
                .try_reserve_exact(actions.len())
                .map_err(|_| "fixed_environment_storage")?;
            let mut allowance = Allowance::default();
            for action in actions {
                let captured = (|| {
                    let rows = bazel::rows(action, "environmentVariables")
                        .map_err(|_| "invalid_bazel_fixed_environment")?;
                    FixedMap::capture(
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
                    )
                })();
                output.push(captured);
            }
            Ok(Self(output))
        }

        pub(super) fn compare(
            self,
            evaluation: &BuildCommandEvaluation,
            slug: &edges::EdgeGraph,
            counterparts: &[usize],
            report: &Value,
        ) -> Result<Value, Reason> {
            let count = self.0.len();
            let inverse = invert(counterparts, count, slug.actions.len())?;
            let mut allowance = Allowance::default();
            let mut totals = Totals::default();
            // The graph collector borrowed this very evaluation, in this
            // same flattened declaration order. No callback/argv replay.
            let mut actions = evaluation.analyses().flat_map(|owner| owner.actions());
            for (slug_action, row) in slug.actions.iter().enumerate() {
                let action = actions.next().ok_or("fixed_environment_action_count")?;
                if crate::runtime::aquery_text::text_mnemonic(action) != row.family.as_str()
                    || action.outputs().len() != row.outputs.len()
                {
                    return Err("fixed_environment_action_identity");
                }
                let bazel_action = inverse[slug_action];
                let coordinate = [bazel_action, slug_action];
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
                            // The shared effective map includes the original
                            // Variables cache, PWD and feature overrides. Its
                            // canonical order is not a declaration-order proof.
                            FixedMap::capture(fixed.iter().map(Ok), &mut allowance, false)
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
                    if left.count == 0 && proved_non_command(action, row, report) {
                        totals.native_inapplicable += 1;
                    } else {
                        totals.native_unproved += 1;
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
                    Ok(right) => totals.command(coordinate, left, right),
                    Err(reason) => totals.refuse(coordinate, reason),
                }
            }
            if actions.next().is_some() || totals.covered() != count {
                return Err("fixed_environment_action_count");
            }
            Ok(totals.report(count))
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
        // The graph has no positive CommandAction class discriminant for
        // other families. In particular SymlinkTree and RunfilesTree retain
        // launch environments outside the visible command field.
        false
    }

    #[derive(Default)]
    struct Totals {
        command_exact: usize,
        command_empty: usize,
        key_differences: usize,
        value_unresolved: usize,
        native_inapplicable: usize,
        native_unproved: usize,
        refused: usize,
        ordered_exact: usize,
        ordered_differences: usize,
        order_unavailable: usize,
        first_open: Option<([usize; 2], Reason)>,
        first_value_unresolved: Option<[usize; 2]>,
        first_order_difference: Option<[usize; 2]>,
    }

    impl Totals {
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

        fn command(&mut self, coordinate: [usize; 2], left: FixedMap, right: FixedMap) {
            match left.compare(right) {
                Ok(()) => {
                    self.command_exact += 1;
                    self.command_empty += usize::from(left.count == 0);
                    match (left.order, right.order) {
                        (Some(left), Some(right)) if left == right => self.ordered_exact += 1,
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
        totals.command([1, 0], left, reordered);
        let report = totals.report(1);
        assert_eq!(report["matched"], true);
        assert_eq!(report["declaration_order"]["matched"], false);
        assert_eq!(
            report["declaration_order"]["first_difference"],
            json!([1, 0])
        );
    }
}
