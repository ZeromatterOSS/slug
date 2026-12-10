use slug_analysis_v2::ConfiguredSpawnActionView;
use slug_identity_v2::CanonicalLabel;

use super::BuildCommandEvaluation;

#[path = "aquery_bazel_edge_tests.rs"]
mod bazel;
#[path = "aquery_declared_args_tests.rs"]
mod declared_args;
#[cfg(feature = "installed-cquery-diagnostic")]
#[path = "aquery_edge_fixture.rs"]
mod fixture;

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
