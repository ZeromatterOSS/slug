//! Native preflight and physical publication projections of ordinary binary roots.
use super::*;
use crate::runtime::NativeActionChainInputs;
use crate::runtime::PreparedRunfilesAction;

fn check_coupled_support_precheck(support: &slug_build_api_v2::RunfilesSupport) {
    use crate::runtime::action_prerequisites::runfiles::precheck_coupled_support;

    let check = |support: &slug_build_api_v2::RunfilesSupport, expected| {
        assert_eq!(
            precheck_coupled_support(support, |visits, bytes| {
                assert_eq!((visits, bytes), (13, 0));
                Ok(())
            }),
            Ok(expected),
        );
    };
    check(support, true);
    let mut changed = support.clone();
    let Some(AnalysisArtifact::Derived { output, .. }) = support.manifest.as_ref() else {
        panic!("fixture has a derived public manifest");
    };
    for (path, kind, expected) in [
        (output.root_relative_path(), ActionOutputKind::Directory, false),
        ("binary.bin.runfiles/manifest", ActionOutputKind::File, false),
        ("Binary.bin.runfiles/MANIFEST", ActionOutputKind::File, true),
    ] {
        let Some(AnalysisArtifact::Derived { output: manifest, .. }) = changed.manifest.as_mut() else {
            unreachable!();
        };
        *manifest = slug_build_api_v2::ActionOutput::new(output.root().clone(), path, kind);
        check(&changed, expected);
    }
}

fn check_registered_support(
    actions: &[slug_analysis_v2::ConfiguredAction],
    tree: &slug_analysis_v2::ConfiguredAction,
    public: &slug_analysis_v2::ConfiguredAction,
) {
    use crate::runtime::action_prerequisites::runfiles;
    use slug_analysis_v2::ConfiguredAction;
    use slug_query_v2::receipt::{GraphReceiptError, GraphReceiptLimit};

    fn check<'a>(
        action: &ConfiguredAction,
        actions: &'a [ConfiguredAction],
        local: usize,
        visits: &mut usize,
    ) -> Result<Option<runfiles::ValidatedSupportProducers<'a>>, GraphReceiptError> {
        runfiles::validate_registered_support(action, actions, local, |work, bytes| {
            assert_eq!(bytes, 0);
            *visits = visits
                .checked_sub(work)
                .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
            Ok(())
        })
    }

    let local = actions.iter().position(|action| std::ptr::eq(action, tree)).unwrap();
    let exact = 18 + tree.outputs()[0].root_relative_path().len() + "/MANIFEST".len();
    let mut visits = exact;
    let support = check(tree, actions, local, &mut visits).unwrap().unwrap();
    assert_eq!(visits, 0);
    assert!(std::ptr::eq(support.coupled_peer(tree).unwrap(), public));
    assert!(matches!(
        check(tree, actions, local, &mut (exact - 1)),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)),
    ));
    let mut visits = exact;
    assert!(check(&tree.clone(), actions, local, &mut visits).unwrap().is_none());

    let mut reordered = actions.to_vec();
    reordered.swap(local - 1, local - 2);
    let mut visits = exact;
    assert!(check(&reordered[local], &reordered, local, &mut visits).unwrap().is_none());
}

fn prepare(
    workspace: &Workspace,
    target: &str,
) -> Result<AcceptedCommand<NativeActionChainInputs>, BuildCommandError> {
    workspace
        .runtime
        .prepare_native_requested_action_inputs_with_repository_environment(
            &[TargetPattern::parse(target).unwrap()],
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[format!(
                "file://{}/empty-registry",
                workspace.root.path().display()
            )],
            Default::default(),
            Default::default(),
        )
}

#[test]
fn native_binary_preflight_observes_hidden_sources_and_couples_manifest_publication() {
    let workspace = Workspace::new();
    super::runfiles_manifest_tests::write_binary(&workspace, "hidden", ":input");
    let accepted = prepare(&workspace, "//:binary").unwrap();
    let inputs = accepted.terminal_for_test();
    let plan = inputs.plan().unwrap();
    let evaluation = inputs.evaluation().unwrap();
    let declarations =
        crate::runtime::aquery_receipt::declarations_with_prerequisites(evaluation).unwrap();
    let admitted = (200_000, 64 << 20);
    let mut budget = admitted;
    let roots = declarations
        .requested_roots_for_test(evaluation, &mut budget)
        .unwrap();
    let exact = (admitted.0 - budget.0, admitted.1 - budget.1);
    let mut retry = exact;
    assert_eq!(
        declarations
            .requested_roots_for_test(evaluation, &mut retry)
            .unwrap(),
        roots,
    );
    assert_eq!(
        declarations.requested_roots_for_test(evaluation, &mut (exact.0 - 1, exact.1)),
        Err(slug_query_v2::receipt::GraphReceiptError::Limit(
            slug_query_v2::receipt::GraphReceiptLimit::Visits,
        )),
    );
    let mut paths = Vec::new();
    for step in plan.actions() {
        let [output] = step.action().outputs() else {
            panic!("binary fixture has one output per producer");
        };
        let coordinate = crate::runtime::aquery_receipt::requested_publication_coordinate_for_test(
            &step.bootstrap_producer_sha256().unwrap(),
            output.kind(),
            output.path().as_bytes(),
        )
        .unwrap();
        assert!(roots.contains(&coordinate));
        paths.push(output.root_relative_path());
    }
    paths.sort_unstable();
    assert_eq!(
        paths,
        [
            "binary.bin",
            "binary.bin.repo_mapping",
            "binary.bin.runfiles",
            "binary.bin.runfiles/MANIFEST",
            "binary.bin.runfiles_manifest",
            "hidden",
        ],
    );
    assert_eq!(roots.len(), paths.len());
    let mut expected = plan
        .actions()
        .iter()
        .map(|step| step.bootstrap_producer_sha256().unwrap())
        .collect::<Vec<_>>();
    let mut budget = admitted;
    let members = declarations
        .requested_prerequisites_for_test(evaluation, &mut budget)
        .unwrap();
    let exact = (admitted.0 - budget.0, admitted.1 - budget.1);
    let mut retry = exact;
    assert_eq!(
        declarations.requested_prerequisites_for_test(evaluation, &mut retry),
        Ok(members),
    );
    assert_eq!(retry, (0, 0));
    assert_eq!(
        declarations.requested_prerequisites_for_test(evaluation, &mut (exact.0 - 1, exact.1)),
        Err(slug_query_v2::receipt::GraphReceiptError::Limit(
            slug_query_v2::receipt::GraphReceiptLimit::Visits,
        )),
    );
    let expected =
        crate::runtime::aquery_receipt::prerequisite_commitment_for_test(&mut expected).unwrap();
    assert_eq!(members, expected);
    assert_eq!(inputs.sources().len(), 1);
    let mut local = Vec::new();
    for (index, step) in plan.actions().iter().enumerate() {
        if let Some(result) = inputs.prepare_runfiles_action(step.action()).unwrap() {
            local.push((index, result));
        }
    }
    assert_eq!(local.len(), 4);
    let tree_index = local
        .iter()
        .find_map(|(index, result)| {
            matches!(result, PreparedRunfilesAction::RunfilesTree { .. }).then_some(*index)
        })
        .unwrap();
    let coupled = plan
        .actions()
        .iter()
        .map(|step| step.action())
        .find(|action| {
            matches!(
                action.runfiles_support_spec(),
                Some(slug_build_api_v2::RunfilesSupportActionSpec::SymlinkTree { .. })
            )
        })
        .unwrap();
    declarations.check_prerequisite_family_peer_for_test(
        coupled,
        plan.actions()[tree_index].action(),
    );
    let (manifest_index, manifest) = local
        .iter()
        .find(|(index, _)| {
            matches!(
                plan.actions()[*index].action().runfiles_support_spec(),
                Some(slug_build_api_v2::RunfilesSupportActionSpec::SourceSymlinkManifest { .. })
            )
        })
        .unwrap();
    let PreparedRunfilesAction::Manifest { output, bytes } = manifest else {
        panic!("source symlink manifest must produce manifest bytes");
    };
    let mut visited = Vec::new();
    let mut source = None;
    let visited_output = inputs
        .visit_source_symlink_manifest_rows(*manifest_index, |logical, target| {
            if logical == "_main/input" {
                source = target.map(str::to_owned);
            }
            visited.extend_from_slice(logical.as_bytes());
            visited.push(b' ');
            visited.extend_from_slice(target.unwrap_or_default().as_bytes());
            visited.push(b'\n');
            Ok(())
        })
        .unwrap();
    assert_eq!(visited_output, output);
    assert_eq!(visited.as_slice(), bytes.as_ref());
    assert_eq!(
        source.as_deref(),
        workspace.root.path().join("input").to_str()
    );
    assert!(
        inputs
            .visit_source_symlink_manifest_rows(tree_index, |_, _| panic!("wrong action family"))
            .unwrap_err()
            .contains("not a source symlink manifest")
    );
    let tree_action = plan.actions()[tree_index].action();
    let original = tree_action.runfiles_support_spec().unwrap();
    let owner = evaluation
        .analyses()
        .find(|node| node.configured_target_key() == Some(tree_action.context().owner()))
        .unwrap();
    check_registered_support(owner.actions(), tree_action, coupled);
    check_coupled_support_precheck(original.support());
    for change_output in [true, false] {
        let mut support = original.support().clone();
        let output = if change_output {
            slug_build_api_v2::ActionOutput::new(
                original.output().root().clone(),
                "forged.runfiles",
                ActionOutputKind::RunfilesTree,
            )
        } else {
            Arc::make_mut(&mut support).runfiles.repository_prefix = "different_workspace".into();
            original.output().clone()
        };
        let node = slug_analysis_v2::ConfiguredNodeResult::new_rule(
            tree_action.context().owner().clone(),
            slug_build_api_v2::ProviderCollection::from_values(Vec::new(), false).unwrap(),
            None,
            slug_build_api_v2::RunfilesPackageDepset::empty(),
        )
        .with_action_specs(
            vec![slug_build_api_v2::ActionSpec::runfiles_support(
                slug_build_api_v2::RunfilesSupportActionSpec::RunfilesTree { support, output },
            )],
            vec![tree_action.context().clone()],
        )
        .unwrap();
        let forged = &node.actions()[0];
        if !change_output {
            use crate::runtime::action_prerequisites::runfiles;
            let support = runfiles::coupled_publication_support(forged)
                .unwrap()
                .unwrap();
            let error = runfiles::validate_support(
                forged,
                support,
                |artifact| {
                    let AnalysisArtifact::Derived { output, .. } = artifact else {
                        panic!("support must use a generated artifact");
                    };
                    plan.actions()
                        .iter()
                        .map(|step| step.action())
                        .find(|action| action.outputs().contains(output))
                        .ok_or_else(|| "fixture support producer is absent".into())
                },
                Arc::ptr_eq,
            )
            .unwrap_err();
            assert!(error.contains("exact retained support"));
        }
        let error = inputs
            .prepare_runfiles_action(forged)
            .unwrap_err();
        assert!(
            error.contains(if change_output {
                "exact support artifact"
            } else {
                "exact retained support"
            }),
            "{error}"
        );
    }
    let links = inputs.runfiles_links(tree_index).unwrap();
    assert!(
        links
            .entries
            .iter()
            .any(|(path, target)| path == "_main/hidden"
                && target.as_ref().unwrap().ends_with("/hidden"))
    );
    let owner = crate::runtime::configured_output::ConfiguredOutputOwner::new(
        workspace.root.path().to_owned(),
    );
    let stages = owner.stage_prepared_outputs(inputs).unwrap();
    let tree_stage = stages.last().unwrap();
    assert_eq!(tree_stage.action_index(), tree_index);
    let [covered] = tree_stage.covered_for_test() else {
        panic!("tree replacement must cover exactly its public MANIFEST");
    };
    let [manifest] = covered.outputs().outputs() else {
        panic!("covered producer must declare exactly its public MANIFEST");
    };
    let covered_producer = &plan.actions()[covered.action_index()];
    assert!(matches!(
        covered_producer.action().runfiles_support_spec(),
        Some(slug_build_api_v2::RunfilesSupportActionSpec::SymlinkTree { .. }),
    ));
    assert_eq!(
        manifest.root_relative_path(),
        "binary.bin.runfiles/MANIFEST"
    );
    assert!(
        stages
            .iter()
            .all(|stage| stage.action_index() != covered.action_index())
    );
    let outputs = stages
        .iter()
        .flat_map(|stage| stage.staging().outputs())
        .map(|out| out.root_relative_path())
        .collect::<Vec<_>>();
    assert!(outputs.contains(&"hidden"));
    assert!(outputs.contains(&"binary.bin.runfiles_manifest"));
    assert!(outputs.contains(&"binary.bin.repo_mapping"));
    assert!(!outputs.contains(&"binary.bin.runfiles/MANIFEST"));
    assert!(
        stages
            .last()
            .unwrap()
            .staging()
            .create_file(0, "forged")
            .is_err()
    );
    // Preparation/staging has not installed any declared artifact.
    for node in inputs
        .evaluation()
        .unwrap()
        .analyses()
        .filter(|node| !node.actions().is_empty())
    {
        let root = crate::runtime::configured_output_root(
            workspace.root.path(),
            &slug_build_api_v2::DerivedArtifactRoot::bin(
                (node
                    .configured_target_key()
                    .unwrap()
                    .configuration()
                    .slug_configuration()
                    .unwrap())
                .clone(),
            )
            .unwrap(),
        );
        for action in node.actions() {
            for out in action.outputs() {
                assert!(fs::symlink_metadata(root.join(out.root_relative_path())).is_err());
            }
        }
    }
}

#[test]
fn native_runfiles_manifest_overlay_preserves_authored_bytes_and_rejects_late_prefix_conflicts() {
    let workspace = Workspace::new();
    let source = "ctx.runfiles(files = ctx.attr.source[DefaultInfo].files.to_list())";
    let defs = DEFS.replace("GROUP_VARIANT", "group_a");
    fs::write(workspace.root.path().join("defs.bzl"),defs.replace(source,"ctx.runfiles(files = ctx.attr.source[DefaultInfo].files.to_list(), root_symlinks = {'MANIFEST': out})")).unwrap();
    let accepted = prepare(&workspace, "//:binary").unwrap();
    let inputs = accepted.terminal_for_test();
    let plan = inputs.plan().unwrap();
    let index = plan
        .actions()
        .iter()
        .position(|step| {
            matches!(
                step.action().runfiles_support_spec(),
                Some(slug_build_api_v2::RunfilesSupportActionSpec::RunfilesTree { .. })
            )
        })
        .unwrap();
    let links = inputs.runfiles_links(index).unwrap();
    let manifest = links
        .entries
        .iter()
        .find(|(path, _)| path == "MANIFEST")
        .unwrap();
    assert!(
        manifest
            .1
            .as_ref()
            .unwrap()
            .ends_with("/binary.bin.runfiles_manifest")
    );
    let source_bytes = plan
        .actions()
        .iter()
        .find_map(|step| {
            if matches!(
                step.action().runfiles_support_spec(),
                Some(slug_build_api_v2::RunfilesSupportActionSpec::SourceSymlinkManifest { .. })
            ) {
                match inputs
                    .prepare_runfiles_action(step.action())
                    .unwrap()
                    .unwrap()
                {
                    PreparedRunfilesAction::Manifest { bytes, .. } => Some(bytes),
                    _ => unreachable!(),
                }
            } else {
                None
            }
        })
        .unwrap();
    let source_text = std::str::from_utf8(&source_bytes).unwrap();
    assert!(
        source_text
            .lines()
            .any(|line| line.starts_with("MANIFEST ") && line.ends_with("/binary.bin"))
    );
    drop(accepted);
    for roots in [
        "{'MANIFEST/child': out}",
        "{'under': out, 'under/child': out}",
        "{'_main': out}",
    ] {
        fs::write(workspace.root.path().join("defs.bzl"),defs.replace(source,&format!("ctx.runfiles(files = ctx.attr.source[DefaultInfo].files.to_list(), root_symlinks = {roots})"))).unwrap();
        let error = prepare(&workspace, "//:binary").unwrap_err().to_string();
        assert!(
            error.contains("conflicts with a required directory"),
            "{error}"
        );
    }
}

#[test]
fn native_runfiles_warnings_are_selected_once_and_restore_after_removal() {
    let workspace = Workspace::new();
    fs::create_dir(workspace.root.path().join("under")).unwrap();
    fs::write(workspace.root.path().join("under/input"), "source").unwrap();
    fs::write(workspace.root.path().join("BUILD.bazel"),"load(':defs.bzl','binary')\nplatform(name='platform')\nexports_files(['under/input'])\nbinary(name='binary',source='under/input')\n").unwrap();
    let source = "ctx.runfiles(files = ctx.attr.source[DefaultInfo].files.to_list())";
    let defs = DEFS.replace("GROUP_VARIANT","group_a").replace("    out = ctx.actions.declare_file(\"binary.bin\")", "    under = ctx.actions.declare_file('under')\n    ctx.actions.write(under, 'backing')\n    out = ctx.actions.declare_file(\"binary.bin\")");
    let changed = defs.replace(
        source,
        "ctx.runfiles(files = [under] + ctx.attr.source[DefaultInfo].files.to_list())",
    );
    for (index, warning) in [true, true, false, true].into_iter().enumerate() {
        if index != 1 {
            fs::write(
                workspace.root.path().join("defs.bzl"),
                if warning { &changed } else { &defs },
            )
            .unwrap();
        }
        let accepted = prepare(&workspace, "//:binary").unwrap();
        let expected = if warning {
            let inputs = accepted.terminal_for_test();
            let output = inputs
                .plan()
                .unwrap()
                .actions()
                .iter()
                .flat_map(|step| step.action().outputs())
                .find(|output| output.root_relative_path() == "under")
                .unwrap();
            format!(
                "WARNING: runfiles symlink under/input -> under/input obscured by under -> {}\n",
                output.path()
            )
        } else {
            String::new()
        };
        let (_, status, stdout, stderr) = accepted
            .project(|_| crate::runtime::TerminalOutput::new(0, String::new(), String::new()))
            .publish()
            .into_parts();
        assert_eq!(status, 0);
        assert!(stdout.is_empty());
        assert_eq!(
            stderr,
            if warning && index != 1 {
                expected.as_bytes()
            } else {
                b"".as_slice()
            }
        );
    }
}
