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
    let mut dep_files = dep_rows.as_ref().map(dep_info::SelectedRows::bazel_files);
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
    let mut bazel_tokens = edges::ConfigurationTokens::default();
    let file_write_bytes = fixture::bazel_file_write_text(&fixture);
    let file_write_text = file_write_bytes
        .as_ref()
        .map(|bytes| bytes.as_ref().map(Vec::as_slice).map_err(String::as_str));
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
    )
    .unwrap();
    assert!(
        bazel_graph.has_owner(ROOT_OWNER),
        "Bazel graph omits the production root"
    );
    let shared_fixture = (dep_info.is_some() || check_retained_cargo_normalized)
        .then(|| fixture::bootstrap_inputs(&fixture));
    let receipt_requested = check_retained_cargo_normalized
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
        .map(|capture| rustc_crate_root::pinned_cache_wrapper_request(evaluation, capture.wants_path_roles()));
    let path_roles_requested = bazel_wrapper.as_ref().and_then(|result| result.as_ref().ok())
        .is_some_and(rustc_wrapper_pair::BazelCapture::wants_path_roles);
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
            drop(accepted.terminal().render_terminal_inner(None, Some((request, &mut slug)), wrapper)
                .map_err(|_| "rustc_dirname_render_unavailable")?);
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
        && accepted
            .terminal()
            .render_terminal_inner(None, None, Some((*wrapper, &mut wrapper_observed)))
            .is_err()
    {
        wrapper_observed = Err("rustc_wrapper_render_unavailable");
    }
    if let Some(capture) = bazel_wrapper {
        let proof = (|| {
            let capture = capture?;
            if report["configuration_pairs"].as_array().is_none()
                || report["edges_equal"].as_bool() != Some(true)
                || report["source_exec_paths"]["edges_equal"].as_bool() != Some(true)
            {
                return Err("rustc_wrapper_edge_pairing");
            }
            wrapper_request.ok_or("rustc_wrapper_selected_action")??;
            capture.compare(&bazel_graph, &slug_graph, &counterparts, wrapper_observed?)
        })();
        let mut proof = proof.unwrap_or_else(|reason|
            serde_json::json!({"matched": false, "reason": reason}));
        if let Some(paths) = proof.as_object_mut().and_then(|row| row.remove("path_roles")) {
            report["cache_rustc_path_roles"] = paths;
        } else if path_roles_requested {
            report["cache_rustc_path_roles"] = serde_json::json!({
                "matched": false, "reason": proof["reason"].as_str().unwrap_or("rustc_wrapper_path_roles_unavailable"),
            });
        }
        report["cache_rustc_wrapper_arg_files"] = proof;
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

    if check_retained_cargo_normalized || dep_info.is_some() {
        let paired = dep_info.as_ref().map(|dep_info| {
            dep_info.pair(
                dep_rows.as_ref().unwrap(),
                dep_info::PairedAquery {
                    evaluation,
                    bazel: &bazel_graph,
                    slug: &slug_graph,
                    bazel_tokens: &bazel_tokens,
                    counterparts: &counterparts,
                    proof: &report,
                    bazel_files: dep_files.as_ref().unwrap(),
                },
            )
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
        if let Some((dep_info, paired)) = dep_info.as_ref().zip(paired)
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
