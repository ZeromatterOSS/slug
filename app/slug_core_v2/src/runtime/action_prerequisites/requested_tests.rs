//! Requested forests through native analysis; no execution or source staging.

use std::fs;

use super::*;
use crate::runtime::AcceptedCommand;
use crate::runtime::BuildCommandError;
use crate::runtime::BuildCommandEvaluation;
use crate::runtime::BzlmodCommandPolicyKey;
use crate::runtime::BzlmodEnvironmentPolicyKey;
use crate::runtime::LockfileMode;
use crate::runtime::ProcessHostOwner;
use crate::runtime::TargetPattern;
use crate::runtime::WorkspaceRuntime;

struct Workspace {
    root: tempfile::TempDir,
    runtime: WorkspaceRuntime,
}

impl Workspace {
    fn new() -> Self {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        fixture::write(root.path());
        fs::write(root.path().join("BUILD.bazel"), BUILD).unwrap();
        fs::write(
            root.path().join("defs.bzl"),
            DEFS.replace("GROUP_EXTRA", "extra_a"),
        )
        .unwrap();
        let runtime = WorkspaceRuntime::new(root.path(), ProcessHostOwner::native()).unwrap();
        Self { root, runtime }
    }

    fn build(
        &self,
        targets: &[&str],
    ) -> AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>> {
        self.runtime
            .build_command_with_repository_environment(
                &targets
                    .iter()
                    .map(|target| TargetPattern::parse(target).unwrap())
                    .collect::<Vec<_>>(),
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[format!(
                    "file://{}/empty-registry",
                    self.root.path().display()
                )],
                Default::default(),
                Default::default(),
            )
            .unwrap_or_else(|error| panic!("building {targets:?}: {error}"))
    }
}

const DEFS: &str = r#"
def _forest(ctx):
    seed = ctx.actions.declare_file("seed")
    file = ctx.actions.declare_file("file")
    tree = ctx.actions.declare_directory("tree")
    left = ctx.outputs.left
    right = ctx.actions.declare_file("right")
    extra_a = ctx.actions.declare_file("extra_a")
    extra_b = ctx.actions.declare_file("extra_b")
    validation = ctx.actions.declare_file("validation")
    temporary = ctx.actions.declare_file("temporary")
    unused = ctx.actions.declare_file("unused")
    tool = ctx.attr.tool[DefaultInfo].files.to_list()[0]
    source = ctx.attr.source[DefaultInfo].files.to_list()[0]
    ctx.actions.write(seed, "seed")
    ctx.actions.run(executable = tool, inputs = [seed, source], outputs = [file, tree])
    ctx.actions.run(executable = tool, inputs = [file, tree], outputs = [left])
    ctx.actions.run(executable = tool, inputs = [seed, tree], outputs = [right])
    for output in [extra_a, extra_b, validation, temporary, unused]:
        ctx.actions.write(output, "bytes")
    return [
        DefaultInfo(files = depset([left, right]), runfiles = ctx.runfiles(files = [source])),
        OutputGroupInfo(default = depset([right, file, tree, GROUP_EXTRA]), _validation = depset([validation]), temp_files_INTERNAL_ = depset([temporary])),
    ]
forest = rule(implementation = _forest, attrs = {"left": attr.output(mandatory = True), "tool": attr.label(allow_files = True), "source": attr.label(allow_files = True)})
def _alias_forest(ctx):
    backing = ctx.actions.declare_file("alias_backing")
    middle = ctx.actions.declare_file("alias_middle")
    outer = ctx.actions.declare_file("alias_outer")
    source = ctx.actions.declare_file("alias_source")
    unused = ctx.actions.declare_file("alias_unused")
    ctx.actions.write(backing, "bytes")
    ctx.actions.symlink(output=middle, target_file=backing)
    ctx.actions.symlink(output=outer, target_file=middle)
    ctx.actions.symlink(output=source, target_file=ctx.file.src)
    ctx.actions.write(unused, "unused")
    return [DefaultInfo(files=depset([middle, outer, source]))]
alias_forest = rule(implementation=_alias_forest, attrs={"src": attr.label(allow_single_file=True)})
def _shared_prerequisite(ctx):
    output = ctx.actions.declare_file("shared_prerequisite")
    ctx.actions.symlink(output=output, target_file=ctx.file.src)
    return [DefaultInfo(files=depset([output]))]
shared_prerequisite = rule(implementation=_shared_prerequisite, attrs={"src": attr.label(allow_single_file=True)})
def _shared_consumer(ctx):
    output = ctx.actions.declare_file("shared_consumer")
    ctx.actions.run(executable=ctx.file.tool, inputs=[ctx.file.first, ctx.file.second], outputs=[output])
    return [DefaultInfo(files=depset([output]))]
shared_consumer = rule(implementation=_shared_consumer, attrs={
    "first": attr.label(allow_single_file=True),
    "second": attr.label(allow_single_file=True),
    "tool": attr.label(allow_single_file=True),
})
def _empty(ctx): return []
empty = rule(implementation = _empty)
"#;

const BUILD: &str = r#"
load(":defs.bzl", "alias_forest", "forest", "empty", "shared_consumer", "shared_prerequisite")
platform(name = "platform")
exports_files(["input", "tool"])
forest(name = "forest", left = "left", source = ":input", tool = ":tool")
alias_forest(name = "alias_forest", src = ":input")
shared_prerequisite(name = "shared_first", src = ":input")
shared_prerequisite(name = "shared_second", src = ":input")
shared_consumer(name = "shared_consumer", first = ":shared_first", second = ":shared_second", tool = ":tool")
alias(name = "forest_alias", actual = ":forest")
alias(name = "source_alias", actual = ":input")
empty(name = "empty")
"#;

fn action_outputs(plan: &RequestedActionPrerequisitePlan) -> Vec<Vec<String>> {
    plan.actions()
        .iter()
        .map(|step| {
            step.action()
                .outputs()
                .iter()
                .map(|output| output.root_relative_path().to_owned())
                .collect()
        })
        .collect()
}

fn group_snapshot(
    target: &crate::runtime::RequestedTargetArtifacts,
) -> Vec<(&'static str, bool, Vec<usize>)> {
    target
        .groups()
        .iter()
        .map(|group| {
            (
                group.name(),
                group.is_important(),
                group.artifact_indices().to_vec(),
            )
        })
        .collect()
}

#[test]
fn native_requested_forest_preserves_membership_and_shares_diamond_and_cooutputs() {
    let workspace = Workspace::new();
    let requested = [
        "//:forest",
        "//:forest_alias",
        "//:left",
        "//:input",
        "//:empty",
        "//:forest",
    ];
    let accepted = workspace.build(&requested);
    let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
    let plan = evaluation.requested_action_prerequisites().unwrap();
    let selection = plan.selection();
    assert_eq!(
        selection
            .targets()
            .iter()
            .map(|target| target.pattern())
            .collect::<Vec<_>>(),
        requested
    );
    assert_eq!(
        selection
            .artifacts()
            .iter()
            .map(|artifact| crate::runtime::configured_output::test_artifact_coordinate(artifact))
            .collect::<Vec<_>>(),
        [
            "input",
            "validation",
            "left",
            "right",
            "file",
            "tree",
            "extra_a",
            "temporary"
        ]
    );
    assert_eq!(
        plan.artifact_producers(),
        &[
            None,
            Some(0),
            Some(3),
            Some(4),
            Some(2),
            Some(2),
            Some(5),
            Some(6)
        ]
    );
    assert_eq!(
        action_outputs(&plan),
        [
            vec!["validation"],
            vec!["seed"],
            vec!["file", "tree"],
            vec!["left"],
            vec!["right"],
            vec!["extra_a"],
            vec!["temporary"]
        ]
    );
    assert_eq!(evaluation.declared_action_count(), 9);
    let groups = group_snapshot(&selection.targets()[0]);
    assert_eq!(
        groups,
        vec![
            ("_hidden_top_level_INTERNAL_", false, vec![0]),
            ("_validation", false, vec![1]),
            ("default", true, vec![2, 3, 4, 5, 6]),
            ("temp_files_INTERNAL_", true, vec![7]),
        ]
    );
    for index in [1, 5] {
        assert_eq!(group_snapshot(&selection.targets()[index]), groups);
        assert_eq!(
            selection.targets()[index].actual_target(),
            selection.targets()[0].actual_target()
        );
    }
    assert_eq!(
        selection.targets()[1]
            .requested_target()
            .label()
            .target()
            .as_str(),
        "forest_alias"
    );
    assert_eq!(
        group_snapshot(&selection.targets()[2]),
        vec![("_validation", false, vec![1]), ("default", true, vec![2])]
    );
    assert_eq!(
        group_snapshot(&selection.targets()[3]),
        vec![("default", true, vec![0])]
    );
    assert!(selection.targets()[4].groups().is_empty());

    // Each generated input keeps its exact artifact and its shared action index.
    let edges = plan
        .actions()
        .iter()
        .map(|step| {
            step.inputs()
                .iter()
                .filter_map(|input| {
                    input.producer().map(|producer| {
                        (
                            crate::runtime::configured_output::test_artifact_coordinate(
                                input.artifact(),
                            ),
                            producer,
                        )
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        edges,
        vec![
            vec![],
            vec![],
            vec![("seed".to_owned(), 1)],
            vec![("file".to_owned(), 2), ("tree".to_owned(), 2)],
            vec![("seed".to_owned(), 1), ("tree".to_owned(), 2)],
            vec![],
            vec![]
        ]
    );
    for (artifact, producer) in selection.artifacts().iter().zip(plan.artifact_producers()) {
        match artifact {
            AnalysisArtifact::WorkspaceStatus(_) => panic!("fixture has no status artifacts"),
            AnalysisArtifact::Source(_) => assert_eq!(*producer, None),
            AnalysisArtifact::Derived { owner, output } => {
                let action = plan.actions()[producer.unwrap()].action();
                assert_eq!(owner, &action.context().owner().artifact_owner());
                assert!(action.outputs().contains(output));
            }
        }
    }
    assert!(!workspace.root.path().join("left").exists());
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn aquery_requested_roots_include_exact_derived_alias_backing() {
    use crate::runtime::aquery_receipt::declarations;
    use crate::runtime::aquery_receipt::requested_publication_coordinate_for_test;

    let workspace = Workspace::new();
    let accepted = workspace.build(&["//:alias_forest"]);
    let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
    let receipt = declarations(evaluation).unwrap();
    let mut budget = (200_000, 64 << 20);
    let roots = receipt
        .requested_roots_for_test(evaluation, &mut budget)
        .unwrap();
    let plan = evaluation.requested_action_prerequisites().unwrap();
    assert_eq!(plan.selection().artifacts().len(), 3);
    let mut paths = Vec::new();
    for planned in plan.actions() {
        let [output] = planned.action().outputs() else {
            panic!("alias fixture requires one exact output per action");
        };
        paths.push(output.root_relative_path());
        let producer = planned.bootstrap_producer_sha256().unwrap();
        assert!(
            roots.contains(
                &requested_publication_coordinate_for_test(
                    &producer,
                    output.kind(),
                    output.path().as_bytes(),
                )
                .unwrap()
            )
        );
    }
    paths.sort_unstable();
    assert_eq!(
        paths,
        [
            "alias_backing",
            "alias_middle",
            "alias_outer",
            "alias_source"
        ]
    );
    assert_eq!(roots.len(), paths.len());
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn aquery_prerequisite_commitment_uses_exact_execution_representative() {
    use crate::runtime::aquery_receipt::declarations_with_prerequisites;
    use crate::runtime::aquery_receipt::prerequisite_commitment_for_test;

    let workspace = Workspace::new();
    let accepted = workspace.build(&["//:shared_consumer"]);
    let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
    assert_eq!(evaluation.declared_action_count(), 3);
    let plan = evaluation.requested_action_prerequisites().unwrap();
    let [link, consumer] = plan.actions() else {
        panic!("equivalent declared aliases must share one executed producer");
    };
    assert_eq!(
        consumer
            .inputs()
            .iter()
            .filter_map(|input| input.producer())
            .collect::<Vec<_>>(),
        [0, 0],
    );
    let mut expected = [
        link.bootstrap_producer_sha256().unwrap(),
        consumer.bootstrap_producer_sha256().unwrap(),
    ];
    let receipt = declarations_with_prerequisites(evaluation).unwrap();
    assert_eq!(
        receipt
            .requested_prerequisites_for_test(evaluation, &mut (200_000, 64 << 20))
            .unwrap(),
        prerequisite_commitment_for_test(&mut expected).unwrap(),
    );
}

#[test]
fn aquery_requested_roots_require_validation_and_exclude_unrequested_actions() {
    use crate::runtime::aquery_receipt::declarations_with_prerequisites;
    use crate::runtime::aquery_receipt::requested_publication_coordinate_for_test;

    let workspace = Workspace::new();
    let accepted = workspace.build(&["//:forest"]);
    let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
    let receipt = declarations_with_prerequisites(evaluation).unwrap();
    receipt.check_refused_prerequisite_capture_for_test(evaluation);
    let mut residual = (200_000, 64 << 20);
    let admitted = residual;
    let roots = receipt
        .requested_roots_for_test(evaluation, &mut residual)
        .unwrap();
    let exact = (admitted.0 - residual.0, admitted.1 - residual.1);
    let mut retry = exact;
    assert_eq!(
        receipt
            .requested_roots_for_test(evaluation, &mut retry)
            .unwrap(),
        roots
    );
    let mut short = (exact.0, exact.1 - 1);
    assert!(
        receipt
            .requested_roots_for_test(evaluation, &mut short)
            .is_err()
    );
    let plan = evaluation.requested_action_prerequisites().unwrap();
    let mut published = Vec::new();
    let mut without_validation = Vec::new();
    let mut memberships = Vec::new();
    let mut paths = Vec::new();
    for (artifact, producer) in plan
        .selection()
        .artifacts()
        .iter()
        .zip(plan.artifact_producers())
    {
        let AnalysisArtifact::Derived { output, .. } = artifact else {
            continue;
        };
        let producer_index = producer.unwrap();
        let producer = plan.actions()[producer_index]
            .bootstrap_producer_sha256()
            .unwrap();
        let digest = requested_publication_coordinate_for_test(
            &producer,
            output.kind(),
            output.path().as_bytes(),
        )
        .unwrap();
        paths.push(output.root_relative_path());
        published.push(digest);
        memberships.push((producer_index, digest));
        if output.root_relative_path() != "validation" {
            without_validation.push(digest);
        }
    }
    assert_eq!(
        paths,
        [
            "validation",
            "left",
            "right",
            "file",
            "tree",
            "extra_a",
            "temporary"
        ]
    );
    assert_eq!(roots.len(), paths.len());
    assert!(roots.iter().all(|row| published.contains(row)));
    assert_eq!(
        roots
            .iter()
            .filter(|row| !without_validation.contains(row))
            .count(),
        1
    );
    // The intermediate really is bound into a consumer, but none of the
    // publication rows attest its execution. Consistently omitting it from
    // the reported plan therefore leaves the publication relation intact.
    let seed = plan
        .actions()
        .iter()
        .position(|step| {
            step.action()
                .outputs()
                .iter()
                .any(|output| output.root_relative_path() == "seed")
        })
        .unwrap();
    assert!(
        plan.actions()
            .iter()
            .flat_map(|step| step.inputs())
            .any(|input| input.producer() == Some(seed))
    );
    let mut complete = plan
        .actions()
        .iter()
        .map(|step| step.bootstrap_producer_sha256().unwrap())
        .collect::<Vec<_>>();
    let mut incomplete = complete.clone();
    let missing = incomplete.remove(seed);
    assert!(!incomplete.contains(&missing));
    let joined_publications = |reported: &[[u8; 32]]| {
        memberships
            .iter()
            .filter_map(|&(index, digest)| reported.contains(&complete[index]).then_some(digest))
            .collect::<Vec<_>>()
    };
    assert_eq!(joined_publications(&incomplete), published);

    // A same-count replacement is also invisible to the publication join.
    let (owner, ordinal, action) = evaluation
        .analyses()
        .find_map(|owner| {
            owner
                .actions()
                .iter()
                .enumerate()
                .find(|(_, action)| {
                    action
                        .outputs()
                        .iter()
                        .any(|output| output.root_relative_path() == "unused")
                })
                .map(|(ordinal, action)| (owner.configured_target_key().unwrap(), ordinal, action))
        })
        .unwrap();
    let (unrelated, _) = PlannedAction::bootstrap_producer_digest(owner, ordinal, action, 512 * 1024)
        .unwrap();
    assert!(!complete.contains(&unrelated));
    incomplete.insert(seed, unrelated);
    assert_eq!(incomplete.len(), complete.len());
    assert_ne!(incomplete, complete);
    assert_eq!(joined_publications(&incomplete), published);

    let prerequisites = receipt
        .requested_prerequisites_for_test(evaluation, &mut (200_000, 64 << 20))
        .unwrap();
    use crate::runtime::aquery_receipt::prerequisite_commitment_for_test;
    let mut without_seed = complete
        .iter()
        .copied()
        .filter(|producer| *producer != missing)
        .collect::<Vec<_>>();
    assert_eq!(
        prerequisites,
        prerequisite_commitment_for_test(&mut complete).unwrap()
    );
    assert_ne!(
        prerequisites,
        prerequisite_commitment_for_test(&mut without_seed).unwrap()
    );
    assert_ne!(
        prerequisites,
        prerequisite_commitment_for_test(&mut incomplete).unwrap()
    );

    // Both consumed seed and two unrequested declarations remain in Aquery.
    let declarations = evaluation
        .analyses()
        .flat_map(|node| node.actions())
        .flat_map(|action| action.outputs())
        .map(|output| output.root_relative_path())
        .collect::<Vec<_>>();
    for path in ["seed", "extra_b", "unused"] {
        assert!(declarations.contains(&path));
        assert!(!paths.contains(&path));
    }
}

#[test]
fn native_requested_forest_retains_empty_source_and_source_alias_roots() {
    let workspace = Workspace::new();
    for requested in [
        vec![],
        vec!["//:empty"],
        vec!["//:input"],
        vec!["//:source_alias"],
        vec!["//:empty", "//:input", "//:source_alias", "//:empty"],
    ] {
        let accepted = workspace.build(&requested);
        let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
        let plan = evaluation.requested_action_prerequisites().unwrap();
        assert!(plan.actions().is_empty());
        assert_eq!(evaluation.declared_action_count(), 0);
        assert_eq!(
            plan.selection()
                .targets()
                .iter()
                .map(|target| target.pattern())
                .collect::<Vec<_>>(),
            requested
        );
        let has_source = requested.iter().any(|target| *target != "//:empty");
        if has_source {
            assert_eq!(
                plan.selection().artifacts(),
                &[AnalysisArtifact::Source(
                    CanonicalLabel::parse("@@//:input").unwrap()
                )]
            );
            assert_eq!(plan.artifact_producers(), &[None]);
        } else {
            assert!(plan.selection().artifacts().is_empty());
            assert!(plan.artifact_producers().is_empty());
        }
        for target in plan.selection().targets() {
            if target.pattern() == "//:empty" {
                assert!(target.groups().is_empty());
            } else {
                assert_eq!(group_snapshot(target), vec![("default", true, vec![0])]);
                assert_eq!(
                    target.actual_target(),
                    &slug_analysis_v2::ConfiguredNodeKey::null(
                        CanonicalLabel::parse("@@//:input").unwrap()
                    )
                );
            }
        }
    }

    let mut contents = Vec::new();
    for bytes in [Some(b"aaa"), Some(b"bbb"), Some(b"aaa"), None, Some(b"aaa")] {
        if let Some(bytes) = bytes {
            fs::write(workspace.root.path().join("input"), bytes).unwrap();
        } else {
            fs::remove_file(workspace.root.path().join("input")).unwrap();
        }
        eprintln!("standalone source mutation phase: {bytes:?}");
        let accepted = workspace.build(&["//:input"]);
        let terminal = accepted.terminal_for_test();
        let Some(bytes) = bytes else {
            let error = terminal.as_ref().as_ref().unwrap_err();
            assert!(error.to_string().contains("Missing"), "{error}");
            continue;
        };
        let evaluation = terminal.as_ref().as_ref().unwrap();
        let plan = evaluation.requested_action_prerequisites().unwrap();
        assert!(plan.actions().is_empty());
        assert_eq!(evaluation.declared_action_count(), 0);
        assert_eq!(plan.artifact_producers(), &[None]);
        assert_eq!(
            plan.selection().artifacts(),
            &[AnalysisArtifact::Source(
                CanonicalLabel::parse("@@//:input").unwrap()
            )]
        );
        assert_eq!(plan.selection().targets()[0].pattern(), "//:input");
        let source_key =
            slug_analysis_v2::ConfiguredNodeKey::null(CanonicalLabel::parse("@@//:input").unwrap());
        assert_eq!(
            plan.selection().targets()[0].requested_target(),
            &source_key
        );
        assert_eq!(plan.selection().targets()[0].actual_target(), &source_key);
        let observed = evaluation
            .source_observations_for_test()
            .unwrap()
            .observations()
            .iter()
            .find_map(|(demand, result)| {
                if demand.path().as_path() != workspace.root.path().join("input") {
                    return None;
                }
                match result.as_ref() {
                    slug_workspace_v2::PathObservationResult::FileBytes(
                        slug_workspace_v2::PathOperationResult::Present(bytes),
                    ) => Some(bytes.clone()),
                    _ => None,
                }
            })
            .expect("standalone source certificate retains observed bytes");
        assert_eq!(observed.as_ref(), bytes);
        contents.push(observed);
    }
    assert_ne!(contents[0], contents[1]);
    assert_eq!(contents[0], contents[2]);
    assert_eq!(
        contents[0], contents[3],
        "source recreation restores observed content"
    );
}

#[test]
fn native_requested_forest_group_mutation_restores_selected_actions_on_one_runtime() {
    let workspace = Workspace::new();
    let mut snapshots = Vec::new();
    let mut closures = Vec::new();
    for selected in ["extra_a", "extra_b", "extra_a"] {
        fs::write(
            workspace.root.path().join("defs.bzl"),
            DEFS.replace("GROUP_EXTRA", selected),
        )
        .unwrap();
        let accepted = workspace.build(&["//:forest_alias"]);
        let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
        let plan = evaluation.requested_action_prerequisites().unwrap();
        let outputs = action_outputs(&plan);
        assert_eq!(outputs.len(), 7);
        assert_eq!(outputs[5], [selected]);
        assert!(!outputs.iter().flatten().any(|path| path == "unused"));
        closures.push(
            evaluation
                .analyses()
                .flat_map(|node| node.actions().iter().cloned())
                .collect::<Vec<_>>(),
        );
        snapshots.push((
            plan.selection().artifacts().to_vec(),
            plan.artifact_producers().to_vec(),
            group_snapshot(&plan.selection().targets()[0]),
            plan.actions()
                .iter()
                .map(|step| {
                    (
                        step.action().clone(),
                        step.inputs()
                            .iter()
                            .map(|input| (input.artifact().clone(), input.producer()))
                            .collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>(),
        ));
    }
    assert_ne!(snapshots[0], snapshots[1]);
    assert_eq!(snapshots[0], snapshots[2]);
    assert_eq!(closures[0], closures[1], "only group membership changed");
    assert_eq!(closures[0], closures[2]);
}
