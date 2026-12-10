use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

use slug_analysis_v2::ConfigurationKind;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::RetainedSpawnInvocation;
use slug_build_api_v2::SpawnExecutable;
use slug_bzlmod_v2::BzlmodCommandPolicyKey;
use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
use slug_bzlmod_v2::LockfileMode;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::TargetPattern;
use slug_query_v2::AqueryScope;

use super::bazel::read_bazel_declared_args;
use super::bazel::with_another_bazel_input_id;
use super::selected_spawn;
use crate::runtime::ProcessHostOwner;
use crate::runtime::WorkspaceRuntime;
use crate::runtime::spawn_query_inputs::visit_declared_artifacts;

const PATH_LITERAL: &str = "literal=bazel-out/k8-fastbuild/bin/value.txt";

pub(super) struct DeclaredArgsObservation {
    pub(super) runner: String,
    pub(super) value: String,
    pub(super) params: String,
    pub(super) argv: Vec<String>,
    pub(super) fixed: Vec<(String, String)>,
    pub(super) param_path: String,
    pub(super) param_argv: Vec<String>,
}

fn check_words(observed: &DeclaredArgsObservation) -> Result<(), &'static str> {
    let param_flag = format!("@{}", observed.params);
    if observed.argv
        != [
            observed.runner.as_str(),
            "fixed",
            observed.value.as_str(),
            &param_flag,
            PATH_LITERAL,
            "done",
        ]
    {
        return Err("declared argv slots or literals differ");
    }
    if !observed
        .fixed
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .eq([
            ("GENERATED", observed.value.as_str()),
            ("LITERAL", "keep=this"),
        ])
    {
        return Err("fixed environment slots or literals differ");
    }
    if observed.param_path != observed.params
        || observed.param_argv != ["before", observed.value.as_str(), "after"]
    {
        return Err("declared parameter file path or words differ");
    }
    Ok(())
}

#[test]
#[ignore = "requires the ordinary declaration fixture and pinned Bazel action graph"]
fn declared_args_paths_match_bazel() {
    let root = PathBuf::from(std::env::var_os("SLUG_DECLARED_ARGS_WORKSPACE").unwrap());
    let registry = std::env::var("SLUG_DECLARED_ARGS_REGISTRY").unwrap();
    assert!(root.is_absolute() && registry.starts_with("file:///"));
    let graph_path = std::env::var_os("SLUG_DECLARED_ARGS_BAZEL_GRAPH").unwrap();
    let mut graph = Vec::new();
    File::open(graph_path)
        .unwrap()
        .take((1 << 20) + 1)
        .read_to_end(&mut graph)
        .unwrap();
    assert!(graph.len() <= (1 << 20));
    let mut bazel = read_bazel_declared_args(&graph).unwrap();
    check_words(&bazel).unwrap();
    let alternate = with_another_bazel_input_id(&graph, "recipe.params");
    assert_eq!(
        read_bazel_declared_args(&alternate).err().as_deref(),
        Some("Bazel Spawn does not consume the declared recipe.params artifact ID")
    );
    let old_literal = std::mem::replace(&mut bazel.argv[4], format!("{PATH_LITERAL}.other"));
    assert_eq!(
        check_words(&bazel),
        Err("declared argv slots or literals differ")
    );
    bazel.argv[4] = old_literal;
    let old_param_path = std::mem::replace(&mut bazel.param_path, bazel.value.clone());
    assert_eq!(
        check_words(&bazel),
        Err("declared parameter file path or words differ")
    );
    bazel.param_path = old_param_path;
    bazel.param_argv.swap(0, 1);
    assert_eq!(
        check_words(&bazel),
        Err("declared parameter file path or words differ")
    );

    let runtime = WorkspaceRuntime::new(root, ProcessHostOwner::native()).unwrap();
    let accepted = runtime
        .prepare_aquery_text_with_repository_environment_and_distdirs(
            &TargetPattern::parse("//:subject").unwrap(),
            AqueryScope::Literal,
            Default::default(),
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Off,
            &[registry],
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .unwrap();
    let evaluation = accepted.terminal().evaluation.as_ref().as_ref().unwrap();
    let subject = CanonicalLabel::parse("@@//:subject").unwrap();
    let spawn = selected_spawn(evaluation, &subject, "SlugCompareSpawn");
    let owner = spawn.owner();
    let configuration = owner.configuration();
    assert_eq!(configuration.kind(), ConfigurationKind::Target);
    let declared_file = |relative, expected_kind: fn(&ActionKind) -> bool| {
        let mut matches = evaluation
            .analyses()
            .flat_map(|configured| configured.actions())
            .filter_map(|action| {
                let [output] = action.outputs() else {
                    return None;
                };
                (action.context().owner() == owner && output.root_relative_path() == relative)
                    .then_some((action, output))
            });
        let (action, output) = matches
            .next()
            .unwrap_or_else(|| panic!("missing declaration of {relative}"));
        assert!(
            matches.next().is_none(),
            "ambiguous declaration of {relative}"
        );
        assert!(expected_kind(action.kind()));
        assert_eq!(output.kind(), ActionOutputKind::File);
        assert_eq!(
            configuration.slug_configuration(),
            Some(output.root().configuration())
        );
        (
            action,
            AnalysisArtifact::Derived {
                owner: owner.artifact_owner(),
                output: output.clone(),
            },
        )
    };
    let (_, runner) = declared_file("runner", |kind| {
        matches!(
            kind,
            ActionKind::Write {
                is_executable: true,
                ..
            }
        )
    });
    let (_, value) = declared_file("value.txt", |kind| {
        matches!(
            kind,
            ActionKind::Write {
                is_executable: false,
                ..
            }
        )
    });
    let (param_writer, params) = declared_file("recipe.params", |kind| {
        matches!(kind, ActionKind::ArgsWrite)
    });
    let spec = spawn.spec();
    assert!(
        matches!(spec.invocation(), RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(artifact)) if artifact == &runner)
    );
    let mut present = [false; 3];
    visit_declared_artifacts(spec, |artifact| {
        for (found, expected) in present.iter_mut().zip([&runner, &value, &params]) {
            *found |= artifact == expected;
        }
    })
    .unwrap();
    assert_eq!(present, [true; 3]);

    let recipe = param_writer.args_write_spec().unwrap();
    assert_eq!(recipe.output().path(), params.path());
    assert_eq!(spec.environment().inherited().iter().len(), 0);
    let observation = DeclaredArgsObservation {
        runner: runner.path().into_owned(),
        value: value.path().into_owned(),
        params: params.path().into_owned(),
        argv: spec.render_argv().unwrap(),
        fixed: spec
            .environment()
            .fixed()
            .iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect(),
        param_path: recipe.output().path().to_owned(),
        param_argv: recipe.recipe().render().unwrap(),
    };
    check_words(&observation).unwrap();
    assert_eq!(
        recipe.render_content().unwrap(),
        format!("before\n{}\nafter\n", observation.value)
    );
}
