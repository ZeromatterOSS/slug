use slug_analysis_v2::ConfigurationKey;
use slug_analysis_v2::ConfiguredActionOwnerContext;
use slug_analysis_v2::ConfiguredNodeResult;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionSpec;
use slug_build_api_v2::ArtifactInputSource;
use slug_build_api_v2::ArtifactInputs;
use slug_build_api_v2::FilesToRunProvider;
use slug_build_api_v2::ProviderCollection;
use slug_build_api_v2::RetainedCommandLine;
use slug_build_api_v2::RetainedSpawnInvocation;
use slug_build_api_v2::RunfilesPackageDepset;
use slug_build_api_v2::SpawnExecutable;
use slug_build_api_v2::SpawnSpec;
use slug_configuration_v2::SlugConfiguration;
use slug_configuration_v2::native::host::AutoCpuToken;
use slug_configuration_v2::native::host::HostConversionInputs;
use slug_configuration_v2::native::host::HostPathFlavor;
use slug_identity_v2::CanonicalLabel;

use super::*;

mod cpp_compile_tests;

#[test]
fn resource_metadata_refuses_before_source_and_generated_prerequisites() {
    let owner = key("consumer", false);
    let (resource, calls) = resource_support::descriptor("unrelated.prerequisites");
    let missing = artifact(&key("missing", false), "missing", ActionOutputKind::File);
    let ordinary = spawn(vec![missing], vec![output("done")]);
    let retained = ActionSpec::spawn(
        ordinary
            .spawn_spec()
            .unwrap()
            .clone()
            .with_resource_set(resource),
    );
    let closure =
        ValidatedActionClosure::new(Arc::from([node(owner.clone(), vec![retained])])).unwrap();
    let action = &closure.owners()[0].actions()[0];
    assert!(crate::runtime::dice::source_staging::source_spawn(action).is_ok());
    assert!(
        ActionPrerequisitePlan::new(&closure, &owner, 0)
            .unwrap_err()
            .contains("producer")
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    let ordinary =
        ValidatedActionClosure::new(Arc::from([node(owner.clone(), vec![ordinary])])).unwrap();
    assert!(
        crate::runtime::dice::source_staging::source_spawn(&ordinary.owners()[0].actions()[0])
            .is_ok()
    );
    assert!(
        ActionPrerequisitePlan::new(&ordinary, &owner, 0)
            .unwrap_err()
            .contains("producer")
    );
}

#[test]
fn build_info_transforms_and_constant_outputs_refuse_before_prerequisite_traversal() {
    use slug_build_api_v2::BuildInfoTransformHeader;
    use slug_build_api_v2::BuildInfoTransformKind;
    use slug_build_api_v2::BuildInfoTransformSpec;
    use slug_build_api_v2::RetainedBuildInfoTransform;
    use slug_build_api_v2::WorkspaceStatusArtifacts;
    let statuses = WorkspaceStatusArtifacts::new(
        slug_workspace_v2::NormalizedAbsolutePath::new("/workspace").unwrap(),
    );
    let owner = key("translator", false);
    for (kind, status, output) in [
        (
            BuildInfoTransformKind::Info,
            statuses.stable(),
            output("stable.h"),
        ),
        (
            BuildInfoTransformKind::Version,
            statuses.volatile(),
            ActionOutput::new_constant(
                crate::runtime::configured_output::test_root(),
                "volatile.h",
            ),
        ),
    ] {
        #[derive(Debug)]
        struct NoRender;
        impl slug_build_api_v2::BuildInfoTransformRuntime for NoRender {
            fn render(
                &self,
                _: &[u8],
                _: &[u8],
                _: &dyn slug_build_api_v2::BuildInfoEvaluationContext,
            ) -> Result<Vec<u8>, slug_build_api_v2::BuildInfoTransformError> {
                panic!("prerequisite metadata must not invoke")
            }
        }
        let (published, calls) = resource_support::descriptor("unrelated.build_info.prerequisite");
        let spec = BuildInfoTransformSpec::new(
            BuildInfoTransformHeader::new(
                kind,
                status.clone(),
                AnalysisArtifact::Source(
                    CanonicalLabel::parse("@@//:unobserved.template").unwrap(),
                ),
                output.clone(),
            )
            .unwrap(),
            RetainedBuildInfoTransform::from_published(
                published.published_callable().clone(),
                Arc::new(NoRender),
            )
            .unwrap(),
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        let closure = ValidatedActionClosure::new(Arc::from([node(
            owner.clone(),
            vec![ActionSpec::build_info_transform(spec)],
        )]))
        .unwrap();
        assert_eq!(
            ActionPrerequisitePlan::new(&closure, &owner, 0)
                .unwrap_err()
                .as_ref(),
            "BuildInfoTransform execution is not admitted"
        );
    }
    let forged = ActionSpec::new(
        ActionKind::Write {
            content: "forged".into(),
            is_executable: false,
        },
        "FileWrite",
        vec![ActionOutput::new_constant(
            crate::runtime::configured_output::test_root(),
            "forged",
        )],
    );
    let closure =
        ValidatedActionClosure::new(Arc::from([node(owner.clone(), vec![forged])])).unwrap();
    assert!(
        !crate::runtime::configured_action_closure::scalar_file_write(
            &closure.owners()[0].actions()[0]
        )
    );
    assert!(
        ActionPrerequisitePlan::new(&closure, &owner, 0)
            .unwrap_err()
            .contains("constant-metadata")
    );
}

#[test]
fn workspace_status_requires_a_real_producer_before_execution_planning() {
    let pair = slug_build_api_v2::WorkspaceStatusArtifacts::new(
        slug_workspace_v2::NormalizedAbsolutePath::new("/workspace").unwrap(),
    );
    for status in [pair.stable(), pair.volatile()] {
        let status = AnalysisArtifact::WorkspaceStatus(status.clone());
        let owner = key("owner", false);
        let closure = ValidatedActionClosure::new(Arc::from([node(
            owner.clone(),
            vec![spawn(vec![status.clone()], vec![output("done")])],
        )]))
        .unwrap();
        assert_eq!(
            ActionPrerequisitePlan::new(&closure, &owner, 0)
                .unwrap_err()
                .as_ref(),
            "workspace-status execution is unsupported",
        );
        assert_eq!(
            plan_roots(&closure, PlanRoots::Artifacts(&[status]))
                .unwrap_err()
                .as_ref(),
            "workspace-status execution is unsupported",
        );
    }
}

fn key(name: &str, exec: bool) -> ConfiguredTargetKey {
    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    ConfiguredTargetKey::new(
        CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
        ConfigurationKey::from_slug(if exec {
            SlugConfiguration::default_exec(&host).unwrap()
        } else {
            SlugConfiguration::default_target(&host).unwrap()
        }),
    )
}
fn artifact(owner: &ConfiguredTargetKey, path: &str, kind: ActionOutputKind) -> AnalysisArtifact {
    AnalysisArtifact::Derived {
        owner: owner.artifact_owner(),
        output: ActionOutput::new(
            slug_build_api_v2::DerivedArtifactRoot::bin(
                owner.configuration().slug_configuration().unwrap().clone(),
            )
            .unwrap(),
            path,
            kind,
        ),
    }
}
fn spawn(inputs: Vec<AnalysisArtifact>, outputs: Vec<ActionOutput>) -> ActionSpec {
    spawn_with_mnemonic(inputs, outputs, "Spawn")
}

fn spawn_with_mnemonic(
    inputs: Vec<AnalysisArtifact>,
    outputs: Vec<ActionOutput>,
    mnemonic: &str,
) -> ActionSpec {
    ActionSpec::spawn(SpawnSpec::new(
        RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse("@@//:tool").unwrap(),
        ))),
        RetainedCommandLine::new(Vec::new()),
        ArtifactInputs::new(
            inputs
                .into_iter()
                .map(ArtifactInputSource::Direct)
                .collect::<Vec<_>>(),
        ),
        ArtifactInputs::new(Vec::new()),
        outputs,
        None,
        Default::default(),
        Default::default(),
        mnemonic,
        None::<String>,
    ))
}
fn node(owner: ConfiguredTargetKey, actions: Vec<ActionSpec>) -> Arc<ConfiguredNodeResult> {
    let context =
        Arc::new(ConfiguredActionOwnerContext::unresolved_default(owner.clone()).unwrap());
    Arc::new(
        ConfiguredNodeResult::new_rule(
            owner,
            ProviderCollection::from_values(Vec::new(), false).unwrap(),
            None,
            RunfilesPackageDepset::empty(),
        )
        .with_action_specs(actions, vec![context])
        .unwrap(),
    )
}
fn write(path: &str) -> ActionSpec {
    write_for(&key("unused", false), path)
}
fn write_for(owner: &ConfiguredTargetKey, path: &str) -> ActionSpec {
    ActionSpec::new(
        ActionKind::Write {
            content: "same".into(),
            is_executable: false,
        },
        "FileWrite",
        vec![ActionOutput::new(
            slug_build_api_v2::DerivedArtifactRoot::bin(
                owner.configuration().slug_configuration().unwrap().clone(),
            )
            .unwrap(),
            path,
            ActionOutputKind::File,
        )],
    )
}
fn output(path: &str) -> ActionOutput {
    ActionOutput::new(
        crate::runtime::configured_output::test_root(),
        path,
        ActionOutputKind::File,
    )
}

#[cfg(all(
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[test]
fn bootstrap_exec_rustc_selector_refuses_wrong_coordinates_and_ambiguity() {
    let path = "pkg/library.rlib";
    let owner = key("library", true);
    let actions = |owner: &ConfiguredTargetKey, path: &str, mnemonic: &str, ordinal| {
        let AnalysisArtifact::Derived { output, .. } =
            artifact(owner, path, ActionOutputKind::File)
        else {
            unreachable!();
        };
        let mut specs = Vec::new();
        if ordinal != 0 {
            specs.push(write_for(owner, "other"));
        }
        specs.push(spawn_with_mnemonic(Vec::new(), vec![output], mnemonic));
        let closure = ValidatedActionClosure::new(Arc::from([node(owner.clone(), specs)])).unwrap();
        ActionPrerequisitePlan::new(&closure, owner, ordinal)
            .unwrap()
            .actions
    };
    let selector = BootstrapProducerSelection::ExecRustc {
        owner: owner.label().clone(),
        ordinal: 0,
        output: Arc::from(path),
    };
    let wrong_owner = key("other", true);
    let target = key("library", false);
    let mut expected = actions(&owner, path, "Rustc", 0);
    let digest = expected[0].bootstrap_producer_sha256().unwrap();
    for alternatives in [
        actions(&wrong_owner, path, "Rustc", 0),
        actions(&target, path, "Rustc", 0),
        actions(&owner, "other.rlib", "Rustc", 0),
        actions(&owner, path, "Other", 0),
        actions(&owner, path, "Rustc", 1),
    ] {
        assert!(selector.resolve(&alternatives).is_err());
        expected.extend(alternatives);
    }
    assert_eq!(
        selector.resolve(&expected).unwrap(),
        (owner.clone(), 0, digest, false)
    );
    expected.extend(actions(&owner, path, "Rustc", 0));
    assert_eq!(
        selector.resolve(&expected).unwrap_err().as_ref(),
        "bootstrap exec Rustc declaration is ambiguous",
    );
}

#[test]
fn diamond_orders_file_and_tree_producers_once_and_keeps_artifact_bindings() {
    let owner = key("owner", false);
    let file = artifact(&owner, "file", ActionOutputKind::File);
    let tree = artifact(&owner, "tree", ActionOutputKind::Directory);
    let closure = ValidatedActionClosure::new(Arc::from([node(
        owner.clone(),
        vec![
            spawn(
                vec![],
                vec![
                    output("file"),
                    ActionOutput::new(
                        crate::runtime::configured_output::test_root(),
                        "tree",
                        ActionOutputKind::Directory,
                    ),
                ],
            ),
            spawn(vec![file.clone(), tree.clone()], vec![output("left")]),
            spawn(vec![tree.clone()], vec![output("right")]),
            spawn(
                vec![
                    artifact(&owner, "left", ActionOutputKind::File),
                    artifact(&owner, "right", ActionOutputKind::File),
                ],
                vec![output("done")],
            ),
        ],
    )]))
    .unwrap();
    let plan = ActionPrerequisitePlan::new(&closure, &owner, 3).unwrap();
    assert_eq!(
        plan.actions()
            .iter()
            .map(|step| step.action().outputs()[0].root_relative_path())
            .collect::<Vec<_>>(),
        ["file", "left", "right", "done"]
    );
    assert_eq!(
        plan.actions()[1]
            .inputs()
            .iter()
            .filter_map(|input| input.producer())
            .collect::<Vec<_>>(),
        [0, 0]
    );
    assert_eq!(plan.actions()[1].inputs()[0].artifact(), &file);
    assert_eq!(plan.actions()[1].inputs()[1].artifact(), &tree);
    assert_eq!(
        plan.actions()[3]
            .inputs()
            .iter()
            .filter_map(|input| input.producer())
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(
        plan.actions()[0]
            .inputs()
            .iter()
            .all(|input| input.producer().is_none())
    );
}

#[test]
fn generated_executable_and_tools_resolve_and_deduplicate_their_producers() {
    let owner = key("owner", false);
    let executable = artifact(&owner, "executable", ActionOutputKind::File);
    let direct_tool = artifact(&owner, "direct_tool", ActionOutputKind::File);
    let provider_tool = artifact(&owner, "provider_tool", ActionOutputKind::File);
    for executable in [
        SpawnExecutable::Artifact(executable.clone()),
        SpawnExecutable::FilesToRun(FilesToRunProvider::single_executable_without_support(
            executable.clone(),
        )),
    ] {
        let consumer = ActionSpec::spawn(SpawnSpec::new(
            RetainedSpawnInvocation::Executable(executable),
            RetainedCommandLine::new(Vec::new()),
            ArtifactInputs::new(Vec::new()),
            ArtifactInputs::new(vec![
                ArtifactInputSource::Direct(direct_tool.clone()),
                ArtifactInputSource::FilesToRun(
                    FilesToRunProvider::single_executable_without_support(provider_tool.clone()),
                ),
                ArtifactInputSource::FilesToRun(
                    FilesToRunProvider::single_executable_without_support(direct_tool.clone()),
                ),
            ]),
            vec![output("done")],
            None,
            Default::default(),
            Default::default(),
            "Spawn",
            None::<String>,
        ));
        let closure = ValidatedActionClosure::new(Arc::from([node(
            owner.clone(),
            vec![
                spawn(vec![], vec![output("direct_tool"), output("provider_tool")]),
                write("executable"),
                consumer,
            ],
        )]))
        .unwrap();
        let plan = ActionPrerequisitePlan::new(&closure, &owner, 2).unwrap();
        assert_eq!(plan.actions().len(), 3);
        assert_eq!(
            plan.actions()[0].action().outputs()[0].root_relative_path(),
            "direct_tool"
        );
        assert_eq!(
            plan.actions()[1].action().outputs()[0].root_relative_path(),
            "executable"
        );
        let inputs = plan.actions()[2].inputs();
        assert_eq!(inputs.len(), 3);
        for (expected, producer) in [
            (direct_tool.clone(), 0),
            (provider_tool.clone(), 0),
            (artifact(&owner, "executable", ActionOutputKind::File), 1),
        ] {
            let input = inputs
                .iter()
                .find(|input| input.artifact() == &expected)
                .unwrap();
            assert_eq!(input.producer(), Some(producer));
        }
    }
}

#[test]
fn producer_lookup_preserves_configuration_preference_and_declared_owner() {
    let target = key("producer", false);
    let exec = key("producer", true);
    let consumer = key("consumer", false);
    let closure = ValidatedActionClosure::new(Arc::from([
        node(target.clone(), vec![write("shared")]),
        node(exec.clone(), vec![write_for(&exec, "shared")]),
        node(
            consumer.clone(),
            vec![spawn(
                vec![
                    artifact(&exec, "shared", ActionOutputKind::File),
                    artifact(&target, "shared", ActionOutputKind::File),
                ],
                vec![output("done")],
            )],
        ),
    ]))
    .unwrap();
    let plan = ActionPrerequisitePlan::new(&closure, &consumer, 0).unwrap();
    assert_eq!(plan.actions().len(), 3);
    assert_eq!(plan.actions()[0].action().context().owner(), &exec);
    assert_eq!(plan.actions()[1].action().context().owner(), &target);
    let preferred = target.clone().with_toolchain_execution_platform(Arc::new(
        CanonicalLabel::parse("@@//:platform").unwrap(),
    ));
    assert_ne!(target.artifact_owner(), preferred.artifact_owner());
    // Equal path/configuration and even a shared physical FileWrite cannot
    // fabricate an absent preference-specific declared owner.
    let absent = ValidatedActionClosure::new(Arc::from([
        node(target.clone(), vec![write("shared")]),
        node(
            consumer.clone(),
            vec![spawn(
                vec![artifact(&preferred, "shared", ActionOutputKind::File)],
                vec![output("done")],
            )],
        ),
    ]))
    .unwrap();
    assert!(
        ActionPrerequisitePlan::new(&absent, &consumer, 0)
            .unwrap_err()
            .contains("missing generated producer")
    );
    let shared = ValidatedActionClosure::new(Arc::from([
        node(target.clone(), vec![write("shared")]),
        node(preferred.clone(), vec![write("shared")]),
        node(
            consumer.clone(),
            vec![spawn(
                vec![artifact(&preferred, "shared", ActionOutputKind::File)],
                vec![output("done")],
            )],
        ),
    ]))
    .unwrap();
    let plan = ActionPrerequisitePlan::new(&shared, &consumer, 0).unwrap();
    assert_eq!(plan.actions().len(), 2);
    assert_eq!(plan.actions()[0].action().context().owner(), &target);
    assert_eq!(
        plan.actions()[1].inputs()[0].artifact(),
        &artifact(&preferred, "shared", ActionOutputKind::File)
    );
    let ambiguous = ValidatedActionClosure::new(Arc::from([
        node(target.clone(), vec![write("a")]),
        node(target.clone(), vec![write("b")]),
    ]))
    .unwrap();
    assert!(
        ActionPrerequisitePlan::new(&ambiguous, &target, 0)
            .unwrap_err()
            .contains("ambiguous retained artifact owner")
    );
}

#[test]
fn missing_wrong_kind_cycles_and_unsupported_actions_reject_the_entire_plan() {
    let owner = key("owner", false);
    for (input, expected) in [
        (
            artifact(&key("absent", false), "first", ActionOutputKind::File),
            "missing generated producer",
        ),
        (
            artifact(&owner, "absent", ActionOutputKind::File),
            "missing generated producer",
        ),
        (
            artifact(&owner, "first", ActionOutputKind::Directory),
            "missing generated producer",
        ),
        (
            artifact(&owner, "first/child", ActionOutputKind::File),
            "missing generated producer",
        ),
        (
            artifact(&owner, "first", ActionOutputKind::Symlink),
            "unsupported generated prerequisite artifact kind",
        ),
        (artifact(&owner, "done", ActionOutputKind::File), "cycle"),
    ] {
        let closure = ValidatedActionClosure::new(Arc::from([node(
            owner.clone(),
            vec![write("first"), spawn(vec![input], vec![output("done")])],
        )]))
        .unwrap();
        assert!(
            ActionPrerequisitePlan::new(&closure, &owner, 1)
                .unwrap_err()
                .contains(expected)
        );
    }
    let cycle = ValidatedActionClosure::new(Arc::from([node(
        owner.clone(),
        vec![
            spawn(
                vec![artifact(&owner, "b", ActionOutputKind::File)],
                vec![output("a")],
            ),
            spawn(
                vec![artifact(&owner, "a", ActionOutputKind::File)],
                vec![output("b")],
            ),
        ],
    )]))
    .unwrap();
    assert!(
        ActionPrerequisitePlan::new(&cycle, &owner, 0)
            .unwrap_err()
            .contains("cycle")
    );
    let unsupported = ValidatedActionClosure::new(Arc::from([node(
        owner.clone(),
        vec![
            ActionSpec::new(ActionKind::Run, "legacy", vec![output("first")]),
            spawn(
                vec![artifact(&owner, "first", ActionOutputKind::File)],
                vec![output("done")],
            ),
        ],
    )]))
    .unwrap();
    assert!(
        ActionPrerequisitePlan::new(&unsupported, &owner, 1)
            .unwrap_err()
            .contains("unsupported action family")
    );
    assert!(
        ActionPrerequisitePlan::new(&unsupported, &owner, 20)
            .unwrap_err()
            .contains("ordinal")
    );
}

#[path = "../source_staging/test_workspace.rs"]
mod fixture;

#[test]
fn native_generated_prerequisites_restore_and_source_staging_stays_closed() {
    use crate::runtime::BzlmodCommandPolicyKey;
    use crate::runtime::BzlmodEnvironmentPolicyKey;
    use crate::runtime::LockfileMode;
    use crate::runtime::ProcessHostOwner;
    use crate::runtime::TargetPattern;
    use crate::runtime::WorkspaceRuntime;
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    fixture::write(root.path());
    let defs = r#"def _impl(ctx):
    seed = ctx.actions.declare_file('seed')
    tree = ctx.actions.declare_directory('tree')
    file = ctx.actions.declare_file('file')
    done = ctx.actions.declare_file('done')
    ctx.actions.write(seed, 'A')
    ctx.actions.run(executable=ctx.attr.tool[DefaultInfo].files.to_list()[0], inputs=[seed, ctx.attr.input[DefaultInfo].files.to_list()[0]], outputs=[tree, file])
    ctx.actions.run(executable=ctx.attr.tool[DefaultInfo].files.to_list()[0], inputs=[tree, file], outputs=[done])
    return [DefaultInfo(files=depset([done]))]
stage = rule(implementation=_impl, attrs={'input':attr.label(allow_single_file=True), 'tool':attr.label(allow_single_file=True)})
"#;
    let runtime = WorkspaceRuntime::new(root.path(), ProcessHostOwner::native()).unwrap();
    let registry = [format!("file://{}/empty-registry", root.path().display())];
    type Snapshot = Vec<(ConfiguredAction, Vec<(AnalysisArtifact, Option<usize>)>)>;
    let mut original: Option<Snapshot> = None;
    let mut selected = None;
    for text in [
        defs.to_owned(),
        defs.replace("'A'", "'B'")
            .replace("inputs=[tree, file]", "inputs=depset([file])"),
        defs.replace("inputs=[tree, file]", "inputs=depset([tree, file])"),
        defs.to_owned(),
    ] {
        std::fs::write(root.path().join("defs.bzl"), &text).unwrap();
        let accepted = runtime
            .build_command_with_repository_environment(
                &[TargetPattern::parse("//:one").unwrap()],
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &registry,
                Default::default(),
                Default::default(),
            )
            .unwrap();
        let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
        let owner = evaluation
            .analyses()
            .find_map(|node| {
                node.configured_target_key()
                    .filter(|key| key.label().target().as_str() == "one")
            })
            .unwrap();
        let plan = evaluation.action_prerequisites(owner, 2).unwrap();
        assert_eq!(plan.actions().len(), 3);
        assert_eq!(plan.actions()[1].inputs()[0].producer(), Some(0));
        assert_eq!(plan.actions()[2].inputs()[0].producer(), Some(1));
        let snapshot = plan
            .actions()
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
            .collect::<Vec<_>>();
        if let Some(original) = &original {
            if text == defs {
                assert_eq!(&snapshot, original);
            } else if text.contains("'B'") {
                assert_ne!(&snapshot, original);
                assert_eq!(plan.actions()[2].inputs().len(), 2);
            } else {
                // A top-level depset retains a different input representation,
                // but resolves the same declared artifact edges as the list.
                assert_eq!(
                    snapshot
                        .iter()
                        .map(|(_, inputs)| inputs)
                        .collect::<Vec<_>>(),
                    original
                        .iter()
                        .map(|(_, inputs)| inputs)
                        .collect::<Vec<_>>()
                );
            }
        } else {
            original = Some(snapshot);
        }
        selected = Some(owner.clone());
    }
    let selected = selected.unwrap();
    let error = runtime
        .prepare_source_action_inputs_with_repository_environment(
            &[TargetPattern::parse("//:one").unwrap()],
            selected.clone(),
            2,
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &registry,
            Default::default(),
            Default::default(),
        )
        .unwrap_err();
    assert!(error.to_string().contains("generated file/tree"), "{error}");
    for (replacement, expected) in [
        (
            "executable=tree, inputs=[tree, file]",
            "ctx.actions.run executable must contain only regular Files",
        ),
        (
            "executable=ctx.attr.tool[DefaultInfo].files.to_list()[0], tools=[tree], inputs=[tree, file]",
            "ctx.actions.run tools must contain only regular Files",
        ),
    ] {
        std::fs::write(
            root.path().join("defs.bzl"),
            defs.replace(
                "executable=ctx.attr.tool[DefaultInfo].files.to_list()[0], inputs=[tree, file]",
                replacement,
            ),
        )
        .unwrap();
        let error = runtime
            .prepare_source_action_inputs_with_repository_environment(
                &[TargetPattern::parse("//:one").unwrap()],
                selected.clone(),
                2,
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &registry,
                Default::default(),
                Default::default(),
            )
            .unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }
    assert!(!root.path().join("done").exists());
}

#[path = "requested_tests.rs"]
mod requested_tests;

#[path = "engine_tests.rs"]
mod engine_tests;

#[path = "runfiles_tests.rs"]
mod runfiles_tests;

#[path = "solib_tests.rs"]
mod solib_tests;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[path = "symlink_tests.rs"]
mod symlink_tests;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[path = "symlink_equivalence_tests.rs"]
mod symlink_equivalence_tests;

#[path = "../source_staging/resource_set_test_support.rs"]
mod resource_support;
