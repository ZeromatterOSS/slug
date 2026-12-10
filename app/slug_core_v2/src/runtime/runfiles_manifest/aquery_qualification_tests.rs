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
#[path = "aquery_edges.rs"]
mod edges;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_edge_fixture.rs"]
mod fixture;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_inventory.rs"]
mod inventory;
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
    let mut bazel_graph = None;
    let accepted = fixture::prepared_aquery(TARGET, |bytes| {
        let graph = bazel::collect_bazel_edges(bytes).unwrap();
        assert!(
            graph.has_owner(ROOT_OWNER),
            "Bazel graph omits the production root"
        );
        bazel_graph = Some(graph);
    });
    let evaluation = accepted.terminal().evaluation.as_ref().as_ref().unwrap();
    let slug_graph = slug_edges::collect_slug_edges(evaluation).unwrap();
    assert!(
        slug_graph.has_owner(ROOT_OWNER),
        "Slug graph omits the production root"
    );
    println!(
        "\nSLUG_GENERATED_EDGE_REPORT {}",
        edges::compare_generated_edges(&bazel_graph.unwrap(), &slug_graph).unwrap()
    );
}
