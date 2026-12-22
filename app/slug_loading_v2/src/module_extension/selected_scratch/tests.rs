// Included in the existing selected owner tests: reuse its genuine definition/usage fixture.
use super::selected_scratch::SelectedExtensionProcessInput;
use super::selected_scratch::SelectedExtensionProcessInputKey;

struct ScratchTestProcess {
    tracked: Option<SelectedExtensionProcessInput>,
    authority: Option<SelectedExtensionProcessInput>,
}

async fn scratch_test_inputs(
    transaction: dice::DiceTransaction,
    tracker: Arc<RepositoryRuleActivationTracker>,
    resources: &slug_bzlmod_v2::SelectedScratchResources,
    snapshot: RepositoryEnvironmentSnapshot,
    deadline: Option<std::time::Instant>,
) -> dice::DiceTransaction {
    scratch_test_transaction(
        transaction,
        tracker,
        resources,
        snapshot,
        deadline,
        None,
        |_, _| {},
    )
    .await
}

async fn scratch_test_transaction(
    transaction: dice::DiceTransaction,
    tracker: Arc<RepositoryRuleActivationTracker>,
    resources: &slug_bzlmod_v2::SelectedScratchResources,
    snapshot: RepositoryEnvironmentSnapshot,
    deadline: Option<std::time::Instant>,
    process: Option<ScratchTestProcess>,
    configure: impl FnOnce(&mut dice::DiceTransactionUpdater, &mut dice::UserComputationData),
) -> dice::DiceTransaction {
    let workspace = NormalizedAbsolutePath::new(REPO_RULE_WORKSPACE).unwrap();
    let mut data = dice::UserComputationData {
        cycle_detector: Some(crate::cycle_detector::bzl_load_cycle_detector()),
        activation_tracker: Some(tracker),
        ..Default::default()
    };
    data.data.set(CaptureEvaluationEvents);
    data.data.set(resources.descriptor_budget().clone());
    data.data.set(resources.clone());
    data.data.set(RepositoryHostInputTransaction::new(
        snapshot.clone(),
        RepositoryEnvironmentNameFrontier::from_unsorted([
            CompactString::new("FACTOR"),
            CompactString::new("MISSING"),
        ]),
    ));
    data.data.set(SelectedExtensionDownloadTransaction::empty(
        workspace.clone(),
    ));
    if let Some(deadline) = deadline {
        data.data
            .set(super::selected_scratch::SelectedScratchPreparationDeadline::new(deadline));
    }
    let mut updater = transaction.into_updater();
    if let Some(process) = process {
        if let Some(authority) = process.authority {
            data.data.set(authority);
        }
        updater
            .changed_to([(
                SelectedExtensionProcessInputKey::new(workspace.dupe()),
                process.tracked,
            )])
            .unwrap();
    }
    updater
        .changed_to(["FACTOR", "MISSING"].map(|name| {
            (
                RepositoryEnvironmentCellKey::new(workspace.clone(), name),
                slug_bzlmod_v2::RepositoryEnvironmentCell::observed(snapshot.get(name).cloned()),
            )
        }))
        .unwrap();
    updater
        .changed_to([(
            RepositoryPlatformKey::new(workspace.clone()),
            RepositoryPlatform::new("linux", "x86_64"),
        )])
        .unwrap();
    updater
        .changed_to([(
            slug_bzlmod_v2::RepositoryEnvironmentSnapshotKey::new(workspace),
            snapshot,
        )])
        .unwrap();
    configure(&mut updater, &mut data);
    updater.commit_with_data(data).await
}
fn scratch_test_resources() -> slug_bzlmod_v2::SelectedScratchResources {
    slug_bzlmod_v2::SelectedScratchResources::new(
        slug_bzlmod_v2::SelectedScratchPayloadBudget::new(256 << 20),
        slug_workspace_v2::ImageDescriptorBudget::new(64 << 20),
    )
}
const SCRATCH_TEST_MODULE: &str = "module(name='consumer')\nbazel_dep(name='dep', version='1', repo_name='dep_alias')\ne=use_extension('@dep_alias//:ext.bzl','ext')\ne.from_cargo(value='final')\nuse_repo(e, proof='proof')\n";
const SCRATCH_TEST_EXTENSION: &str = r#"
from_cargo = tag_class(attrs={'value':attr.string()})
def impl(ctx):
    print('private attempt must not publish')
    p = ctx.path('crate').get_child('config.json')
    ctx.file(p, 'earlier', executable=False)
    ctx.file(p, ctx.modules[0].tags.from_cargo[0].value, executable=True)
    ctx.execute(['generator', 'query', p], environment={'EMPTY':'', 'REMOVE':None})
    fail('post-process statement must not execute')
ext = module_extension(implementation=impl, tag_classes={'from_cargo':from_cargo}, environ=['FACTOR','MISSING','FACTOR'])
"#;
fn scratch_test_value(
    outcome: &<super::selected_scratch::HostSelectedExtensionScratchPrefixKey as Key>::Value,
) -> &super::selected_scratch::ObservedSelectedExtensionScratchPrefix {
    let SourcePreparationOutcome::Complete(Ok(value)) = outcome else {
        panic!("normal checkpoint did not complete: {outcome:?}")
    };
    value
}
#[tokio::test]
async fn selected_scratch_normal_first_boundary_order_modes_and_raw_environment_a_b_a() {
    use super::selected_scratch::HostSelectedExtensionScratchPrefixKey;
    let mut builder = Dice::builder();
    install_registry_io(&mut builder, Arc::new(SelectedFactorRegistryIo));
    let dice = Arc::new(builder.build(DetectCycles::Enabled));
    let tracker = Arc::new(RepositoryRuleActivationTracker::default());
    let (base, owner) = selected_factor_transaction(
        &dice,
        SCRATCH_TEST_MODULE,
        SCRATCH_TEST_EXTENSION,
        tracker.clone(),
        true,
    )
    .await;
    let resources = scratch_test_resources();
    let key = HostSelectedExtensionScratchPrefixKey::new(
        NormalizedAbsolutePath::new(REPO_RULE_WORKSPACE).unwrap(),
        owner,
        slug_bzlmod_v2::SelectedScratchPolicy::plain(),
    );
    let mut tx = scratch_test_inputs(
        base,
        tracker.clone(),
        &resources,
        RepositoryEnvironmentSnapshot::empty(),
        None,
    )
    .await;
    let a = crate::compute_selected_scratch_prefix(&mut tx, &key)
        .await
        .unwrap();
    let value = scratch_test_value(&a);
    assert!(value.execute_site().is_none());
    assert_eq!(
        value.prefix().process().arguments()[2].spelling(),
        "/__slug_module/crate/config.json"
    );
    let file = value
        .prefix()
        .entries()
        .iter()
        .find(|entry| entry.path().relative() == "crate/config.json")
        .unwrap();
    assert_eq!(file.blob().unwrap().bytes(), b"final");
    assert_eq!(file.mode(), 0o755);
    assert_eq!(
        value.prefix().occurrence_bytes(),
        b"earlier".len() + b"final".len()
    );
    assert!(value.matches_key(&key));
    assert!(value.same_resources(&resources));
    let changed = RepositoryEnvironmentSnapshot::from_canonical(Arc::from([
        RepositoryEnvironmentEntry::new("UNRELATED", "secret-pin"),
    ]))
    .unwrap();
    tx = scratch_test_inputs(tx, tracker.clone(), &resources, changed, None).await;
    let b = crate::compute_selected_scratch_prefix(&mut tx, &key)
        .await
        .unwrap();
    assert!(!HostSelectedExtensionScratchPrefixKey::equality(&a, &b));
    assert!(!format!("{:?}", scratch_test_value(&b)).contains("secret-pin"));
    tx = scratch_test_inputs(
        tx,
        tracker.clone(),
        &resources,
        RepositoryEnvironmentSnapshot::empty(),
        None,
    )
    .await;
    let restored = crate::compute_selected_scratch_prefix(&mut tx, &key)
        .await
        .unwrap();
    assert!(HostSelectedExtensionScratchPrefixKey::equality(
        &a, &restored
    ));
    // No extension-implementation print batch or repository receipt is stored.
    assert!(!tracker.take().iter().any(|activation| matches!(&activation.batch, Some(batch) if batch.events().iter().any(|event| matches!(event, EvaluationEvent::StarlarkPrint {text,..} if text.as_str().contains("private attempt"))))));
}
#[tokio::test]
async fn selected_scratch_private_methods_preserve_ordinary_absence_and_sticky_refusal() {
    use super::selected_scratch::HostSelectedExtensionScratchPrefixKey;
    for extension in [
        "def impl(ctx):\n    if hasattr(ctx,'file'):\n        if ctx.report_progress() != None or ctx.report_progress('working') != None:\n            fail('progress changes Starlark state')\n        ctx.execute(['generator'])\n    return ctx.extension_metadata(reproducible=True)\next=module_extension(implementation=impl,environ=['FACTOR','MISSING','FACTOR'])\n",
        "def impl(ctx):\n    ctx.report_progress(status='working')\n    ctx.execute(['generator'])\next=module_extension(implementation=impl,environ=['FACTOR','MISSING','FACTOR'])\n",
        "def impl(ctx):\n    p=ctx.path('one')\n    getattr(p,'unknown','fallback')\n    ctx.execute(['generator'])\next=module_extension(implementation=impl,environ=['FACTOR','MISSING','FACTOR'])\n",
        "def impl(ctx):\n    p=ctx.path('one')\n    ctx.file(p,'private bytes')\n    ctx.read(p)\n    ctx.execute(['generator'])\next=module_extension(implementation=impl,environ=['FACTOR','MISSING','FACTOR'])\n",
    ] {
        let mut builder = Dice::builder();
        install_registry_io(&mut builder, Arc::new(SelectedFactorRegistryIo));
        let dice = Arc::new(builder.build(DetectCycles::Enabled));
        let tracker = Arc::new(RepositoryRuleActivationTracker::default());
        let module = SCRATCH_TEST_MODULE.replace("e.from_cargo(value='final')\n", "");
        let (base, owner) =
            selected_factor_transaction(&dice, &module, extension, tracker.clone(), true).await;
        let resources = scratch_test_resources();
        let mut tx = scratch_test_inputs(
            base,
            tracker,
            &resources,
            RepositoryEnvironmentSnapshot::empty(),
            None,
        )
        .await;
        let key = HostSelectedExtensionScratchPrefixKey::new(
            NormalizedAbsolutePath::new(REPO_RULE_WORKSPACE).unwrap(),
            owner.clone(),
            slug_bzlmod_v2::SelectedScratchPolicy::plain(),
        );
        let outcome = crate::compute_selected_scratch_prefix(&mut tx, &key)
            .await
            .unwrap();
        if extension.contains("hasattr") {
            scratch_test_value(&outcome);
            let pure = tx
                .compute(&HostSelectedExtensionOwnerPureObservationKey::new(
                    key.workspace().clone(),
                    owner,
                ))
                .await
                .unwrap();
            let SourcePreparationOutcome::Complete(Ok(pure)) = pure else {
                panic!("ordinary owner failed")
            };
            assert!(
                pure.result().as_ref().is_ok(),
                "ordinary methods widened: {pure:?}"
            );
        } else {
            assert!(
                matches!(outcome, SourcePreparationOutcome::Complete(Err(ref e)) if !e.is_transient())
            );
        }
    }
}
#[tokio::test]
async fn selected_scratch_warm_foreign_resources_and_expired_prepare_are_operational() {
    use super::selected_scratch::HostSelectedExtensionScratchPrefixKey;
    let mut builder = Dice::builder();
    install_registry_io(&mut builder, Arc::new(SelectedFactorRegistryIo));
    let dice = Arc::new(builder.build(DetectCycles::Enabled));
    let tracker = Arc::new(RepositoryRuleActivationTracker::default());
    let (base, owner) = selected_factor_transaction(
        &dice,
        SCRATCH_TEST_MODULE,
        SCRATCH_TEST_EXTENSION,
        tracker.clone(),
        true,
    )
    .await;
    let resources = scratch_test_resources();
    let key = HostSelectedExtensionScratchPrefixKey::new(
        NormalizedAbsolutePath::new(REPO_RULE_WORKSPACE).unwrap(),
        owner,
        slug_bzlmod_v2::SelectedScratchPolicy::plain(),
    );
    let mut tx = scratch_test_inputs(
        base,
        tracker.clone(),
        &resources,
        RepositoryEnvironmentSnapshot::empty(),
        Some(std::time::Instant::now() - std::time::Duration::from_secs(1)),
    )
    .await;
    let expired = tx.compute(&key).await.unwrap();
    assert!(!HostSelectedExtensionScratchPrefixKey::validity(&expired));
    tx = scratch_test_inputs(
        tx,
        tracker.clone(),
        &resources,
        RepositoryEnvironmentSnapshot::empty(),
        None,
    )
    .await;
    scratch_test_value(
        &crate::compute_selected_scratch_prefix(&mut tx, &key)
            .await
            .unwrap(),
    );
    let foreign = scratch_test_resources();
    tx = scratch_test_inputs(
        tx,
        tracker.clone(),
        &foreign,
        RepositoryEnvironmentSnapshot::empty(),
        None,
    )
    .await;
    assert!(
        crate::compute_selected_scratch_prefix(&mut tx, &key)
            .await
            .unwrap_err()
            .is_transient()
    );
}

fn ordinary_checkpoint_prints(tracker: &RepositoryRuleActivationTracker, expected: &str) -> usize {
    tracker
        .take()
        .iter()
        .filter_map(|activation| activation.batch.as_ref())
        .flat_map(|batch| batch.events().iter())
        .filter(|event| matches!(event, EvaluationEvent::StarlarkPrint { text, .. } if text.as_str() == expected))
        .count()
}

async fn ordinary_checkpoint_test(
    module: &str,
    extension: &str,
) -> (
    dice::DiceTransaction,
    HostSelectedExtensionOwnerPureObservationKey,
    Arc<RepositoryRuleActivationTracker>,
    slug_bzlmod_v2::SelectedScratchResources,
) {
    let mut builder = Dice::builder();
    install_registry_io(&mut builder, Arc::new(SelectedFactorRegistryIo));
    let dice = Arc::new(builder.build(DetectCycles::Enabled));
    let tracker = Arc::new(RepositoryRuleActivationTracker::default());
    let (base, owner) =
        selected_factor_transaction(&dice, module, extension, tracker.clone(), true).await;
    let resources = scratch_test_resources();
    let transaction = scratch_test_inputs(
        base,
        tracker.clone(),
        &resources,
        RepositoryEnvironmentSnapshot::empty(),
        None,
    )
    .await;
    let workspace = NormalizedAbsolutePath::new(REPO_RULE_WORKSPACE).unwrap();
    let key = HostSelectedExtensionOwnerPureObservationKey::new(workspace, owner);
    (transaction, key, tracker, resources)
}

async fn set_scratch_test_process(
    transaction: dice::DiceTransaction,
    tracker: &Arc<RepositoryRuleActivationTracker>,
    resources: &slug_bzlmod_v2::SelectedScratchResources,
    tracked: Option<&SelectedExtensionProcessInput>,
    authority: Option<SelectedExtensionProcessInput>,
    deadline: Option<std::time::Instant>,
) -> dice::DiceTransaction {
    scratch_test_transaction(
        transaction,
        tracker.clone(),
        resources,
        RepositoryEnvironmentSnapshot::empty(),
        deadline,
        Some(ScratchTestProcess {
            tracked: tracked.cloned(),
            authority,
        }),
        |_, _| {},
    )
    .await
}

#[tokio::test]
async fn ordinary_owner_discovers_only_with_the_live_tracked_checkpoint_mode() {
    use sha2::Digest;
    use sha2::Sha256;
    use slug_bzlmod_v2::SelectedScratchOperation;
    use slug_bzlmod_v2::SelectedScratchPolicy;
    use slug_bzlmod_v2::SelectedToolOperand;
    use slug_bzlmod_v2::SelectedToolRole;
    use slug_bzlmod_v2::SelectedToolSourcesPolicy;

    let extension = format!(
        "repo = repository_rule(lambda ctx: None)\n{}",
        SCRATCH_TEST_EXTENSION.replace(
            "    ctx.execute(['generator'",
            "    if type(ctx) != 'module_ctx' or getattr(ctx, 'absent', 'fallback') != 'fallback':\n        fail('the checkpoint must use the ordinary module receiver')\n    repo(name='proof')\n    ctx.execute([p",
        )
    );
    let (mut tx, key, tracker, resources) =
        ordinary_checkpoint_test(SCRATCH_TEST_MODULE, &extension).await;
    let workspace = &key.0.workspace;
    let disabled = tx.compute(&key).await.unwrap();
    assert!(
        matches!(&disabled, SourcePreparationOutcome::Complete(Ok(owner)) if owner.result().as_ref().is_err())
    );
    tracker.take();

    let discover =
        SelectedExtensionProcessInput::discover(workspace.dupe(), SelectedScratchPolicy::plain());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    tx = set_scratch_test_process(
        tx,
        &tracker,
        &resources,
        Some(&discover),
        Some(discover.dupe()),
        Some(deadline),
    )
    .await;
    let outcome = tx.compute(&key).await.unwrap();
    let SourcePreparationOutcome::Need(needs) = &outcome else {
        panic!("ordinary observed owner must request a checkpoint: {outcome:?}");
    };
    let prefix = needs
        .selected_extension_process_request()
        .expect("ordinal-zero process Need");
    let claimed = crate::claim_discovered_extension_checkpoint(&mut tx, &discover, prefix)
        .await
        .unwrap();
    assert!(claimed.prefix().same_instance(prefix));
    let site = claimed
        .execute_site()
        .expect("ordinary Execute source proof");
    assert_eq!(
        site.label(),
        &CanonicalLabel::parse("@@dep+//:ext.bzl").unwrap()
    );
    assert_eq!(
        *site.source_digest(),
        <[u8; 32]>::from(Sha256::digest(extension.as_bytes()))
    );
    let start = extension.find("ctx.execute(").unwrap() + "ctx.execute".len();
    assert_eq!(
        (site.start() as usize, site.end() as usize),
        (start, start + 1)
    );
    let checkpoint = claimed.checkpoint_key();
    let reobserved = crate::compute_selected_scratch_prefix(&mut tx, &checkpoint)
        .await
        .unwrap();
    let reobserved = scratch_test_value(&reobserved);
    assert!(reobserved.prefix().same_instance(prefix));
    assert_eq!(reobserved, &claimed);
    assert!(reobserved.matches_key(&checkpoint));
    let tools_key = crate::SelectedExtensionToolSourceRequestsKey::new(
        checkpoint.clone(),
        SelectedToolSourcesPolicy::new(
            &[SelectedToolOperand {
                role: SelectedToolRole::Generator,
                argument_index: 0,
            }],
            slug_workspace_v2::ElfMetadataPolicy::default(),
        )
        .unwrap(),
    );
    let tools = crate::compute_selected_tool_source_requests(&mut tx, &tools_key)
        .await
        .unwrap();
    let SourcePreparationOutcome::Complete(Ok(tools)) = tools else {
        panic!("ordinary tool requests must complete: {tools:?}");
    };
    assert_eq!(tools.prefix(), &claimed);
    assert!(tools.prefix().prefix().same_instance(prefix));
    assert!(checkpoint.after_process().is_none());
    let private = super::selected_scratch::HostSelectedExtensionScratchPrefixKey::new(
        checkpoint.workspace().dupe(),
        checkpoint.owner().dupe(),
        *checkpoint.policy(),
    );
    assert_ne!(checkpoint, private);
    assert!(!claimed.matches_key(&private));
    assert!(matches!(
        crate::compute_selected_scratch_prefix(&mut tx, &private)
            .await
            .unwrap(),
        SourcePreparationOutcome::Complete(Err(_))
    ));
    assert!(!HostSelectedExtensionOwnerPureObservationKey::validity(
        &outcome
    ));
    assert_eq!(prefix.workspace().normalized_ref(), workspace);
    assert_eq!(prefix.owner(), &key.0.owner);
    assert_eq!(prefix.process_index(), 0);
    assert!(prefix.predecessor().is_none());
    let operations = prefix.operations().collect::<Vec<_>>();
    let [
        SelectedScratchOperation::Path {
            literal,
            result: directory,
        },
        SelectedScratchOperation::Child {
            from,
            literal: child,
            result: path,
        },
        SelectedScratchOperation::File {
            path: first,
            blob: earlier,
            executable: false,
        },
        SelectedScratchOperation::File {
            path: last,
            blob: final_contents,
            executable: true,
        },
    ] = operations.as_slice()
    else {
        panic!("unexpected checkpoint operations: {operations:?}")
    };
    assert_eq!(literal.as_str(), "crate");
    assert_eq!(child.as_str(), "config.json");
    assert_eq!(from, directory);
    assert_eq!(first, path);
    assert_eq!(last, path);
    assert_eq!(earlier.bytes(), b"earlier");
    assert_eq!(final_contents.bytes(), b"final");
    assert_eq!(
        prefix
            .process()
            .arguments()
            .iter()
            .map(|arg| arg.spelling())
            .collect::<Vec<_>>(),
        [
            "/__slug_module/crate/config.json",
            "query",
            "/__slug_module/crate/config.json"
        ]
    );
    assert_eq!(
        prefix
            .process()
            .environment()
            .iter()
            .map(|change| (change.name(), change.value()))
            .collect::<Vec<_>>(),
        [("EMPTY", Some("")), ("REMOVE", None)]
    );
    assert_eq!(
        ordinary_checkpoint_prints(&tracker, "private attempt must not publish"),
        0
    );

    let discover = SelectedExtensionProcessInput::discover(workspace.dupe(), *prefix.policy());
    tx = set_scratch_test_process(
        tx,
        &tracker,
        &resources,
        Some(&discover),
        Some(discover.dupe()),
        Some(deadline),
    )
    .await;
    let next = tx.compute(&key).await.unwrap();
    let SourcePreparationOutcome::Need(needs) = &next else {
        panic!("the fresh discovery also requests a checkpoint: {next:?}");
    };
    let equal_prefix = needs.selected_extension_process_request().unwrap();
    assert_eq!(equal_prefix, prefix);
    assert!(!equal_prefix.same_instance(prefix));
    assert!(
        crate::claim_discovered_extension_checkpoint(&mut tx, &discover, prefix)
            .await
            .is_err()
    );
    let reobserved = crate::compute_selected_scratch_prefix(&mut tx, &checkpoint)
        .await
        .unwrap();
    let reobserved = scratch_test_value(&reobserved);
    assert!(reobserved.prefix().same_instance(equal_prefix));
    assert_ne!(reobserved, &claimed);
    let next_tools = crate::compute_selected_tool_source_requests(&mut tx, &tools_key)
        .await
        .unwrap();
    let SourcePreparationOutcome::Complete(Ok(next_tools)) = next_tools else {
        panic!("fresh command tool requests must complete: {next_tools:?}");
    };
    assert_eq!(next_tools.prefix(), reobserved);
    assert!(next_tools.prefix().prefix().same_instance(equal_prefix));
    assert_ne!(tools, next_tools);

    let foreign =
        SelectedExtensionProcessInput::discover(workspace.dupe(), SelectedScratchPolicy::plain());
    let SelectedExtensionProcessInput::Discover(stage) = &discover else {
        unreachable!();
    };
    let same_origin_wrong_stage =
        SelectedExtensionProcessInput::Discover(Arc::new(stage.as_ref().clone()));
    let expired = std::time::Instant::now() - std::time::Duration::from_secs(1);
    for (authority, deadline) in [
        (None, Some(deadline)),
        (Some(foreign), Some(deadline)),
        (Some(same_origin_wrong_stage), Some(deadline)),
        (Some(discover.dupe()), None),
        (Some(discover.dupe()), Some(expired)),
    ] {
        tx = set_scratch_test_process(
            tx,
            &tracker,
            &resources,
            Some(&discover),
            authority,
            deadline,
        )
        .await;
        let refused = tx.compute(&key).await.unwrap();
        assert!(
            matches!(&refused, SourcePreparationOutcome::Complete(Ok(owner)) if owner.result().as_ref().is_err())
        );
        assert!(!HostSelectedExtensionOwnerPureObservationKey::validity(
            &refused
        ));
        assert!(
            crate::compute_selected_scratch_prefix(&mut tx, &checkpoint)
                .await
                .is_err()
        );
        assert_eq!(
            ordinary_checkpoint_prints(&tracker, "private attempt must not publish"),
            0
        );
    }

    tx = set_scratch_test_process(tx, &tracker, &resources, None, None, None).await;
    let restored = tx.compute(&key).await.unwrap();
    assert!(HostSelectedExtensionOwnerPureObservationKey::equality(
        &disabled, &restored
    ));
}

#[tokio::test]
async fn ordinary_checkpoint_discovery_preserves_real_no_process_terminals() {
    use slug_bzlmod_v2::SelectedScratchPolicy;

    const PURE: &str = r#"
repo = repository_rule(lambda ctx: None)
def impl(ctx):
    if type(ctx) != 'module_ctx' or getattr(ctx, 'absent', 'fallback') != 'fallback':
        fail('the recording receiver changed module_ctx reflection')
    if hasattr(ctx, 'report_progress'):
        ctx.report_progress('testing')
    print('ordinary terminal')
    repo(name='proof')
    return ctx.extension_metadata(reproducible=True)
ext = module_extension(implementation=impl, environ=['FACTOR', 'MISSING', 'FACTOR'])
"#;
    const FAILED: &str = r#"
def impl(ctx):
    print('ordinary terminal')
    fail('private process checkpoint boundary')
ext = module_extension(implementation=impl, environ=['FACTOR', 'MISSING', 'FACTOR'])
"#;
    let module = SCRATCH_TEST_MODULE.replace("e.from_cargo(value='final')\n", "");
    for (extension, completes) in [(PURE, true), (FAILED, false)] {
        let (mut tx, key, tracker, resources) = ordinary_checkpoint_test(&module, extension).await;
        let ordinary = tx.compute(&key).await.unwrap();
        let SourcePreparationOutcome::Complete(Ok(ordinary)) = ordinary else {
            panic!("ordinary owner must complete without a process: {ordinary:?}");
        };
        assert_eq!(ordinary_checkpoint_prints(&tracker, "ordinary terminal"), 1);

        let discover = SelectedExtensionProcessInput::discover(
            key.0.workspace.dupe(),
            SelectedScratchPolicy::plain(),
        );
        tx = set_scratch_test_process(
            tx,
            &tracker,
            &resources,
            Some(&discover),
            Some(discover.dupe()),
            Some(std::time::Instant::now() + std::time::Duration::from_secs(60)),
        )
        .await;
        let discovery = tx.compute(&key).await.unwrap();
        let SourcePreparationOutcome::Complete(Ok(owner)) = &discovery else {
            panic!("no-process evaluation must return its original terminal: {discovery:?}");
        };
        let result = owner.result().as_ref();
        assert_eq!(result.is_ok(), completes);
        if let Ok(result) = result {
            assert_eq!(result.receipt.repository_rule_calls.len(), 1);
        }
        assert_eq!(owner.result(), ordinary.result());
        assert_eq!(owner.observations(), ordinary.observations());
        assert!(!HostSelectedExtensionOwnerPureObservationKey::validity(
            &discovery
        ));
        assert!(
            HostSelectedExtensionOwnerPureObservationKey::retain_transient_activation(&discovery)
        );
        assert_eq!(ordinary_checkpoint_prints(&tracker, "ordinary terminal"), 1);

        tx = set_scratch_test_process(tx, &tracker, &resources, Some(&discover), None, None).await;
        let refused = tx.compute(&key).await.unwrap();
        assert!(
            matches!(&refused, SourcePreparationOutcome::Complete(Ok(owner))
            if owner.result().as_ref().is_err() && owner.result() != ordinary.result())
        );
        assert!(
            !HostSelectedExtensionOwnerPureObservationKey::retain_transient_activation(&refused)
        );
        assert_eq!(ordinary_checkpoint_prints(&tracker, "ordinary terminal"), 0);
    }
}

fn scratch_child_inputs(
    key: &HostSelectedExtensionOwnerPureObservationKey,
) -> [SelectedExtensionProcessInput; 3] {
    [
        SelectedExtensionProcessInput::probe_scratch_child(key.0.workspace.dupe()),
        SelectedExtensionProcessInput::prepare_scratch_child(key.0.workspace.dupe()),
        SelectedExtensionProcessInput::scratch_child_pair(
            key.0.workspace.dupe(),
            key.0.owner.unique_name().clone(),
        ),
    ]
}

async fn enable_scratch_child(
    tx: dice::DiceTransaction,
    input: &SelectedExtensionProcessInput,
    tracker: &Arc<RepositoryRuleActivationTracker>,
    resources: &slug_bzlmod_v2::SelectedScratchResources,
) -> dice::DiceTransaction {
    set_scratch_test_process(
        tx,
        tracker,
        resources,
        Some(input),
        Some(input.dupe()),
        Some(std::time::Instant::now() + std::time::Duration::from_secs(60)),
    )
    .await
}

fn scratch_child_tool_requests(
    checkpoint: super::selected_scratch::HostSelectedExtensionScratchPrefixKey,
) -> crate::SelectedExtensionToolSourceRequestsKey {
    crate::SelectedExtensionToolSourceRequestsKey::new(
        checkpoint,
        slug_bzlmod_v2::SelectedToolSourcesPolicy::new(
            &[slug_bzlmod_v2::SelectedToolOperand {
                role: slug_bzlmod_v2::SelectedToolRole::Generator,
                argument_index: 0,
            }],
            slug_workspace_v2::ElfMetadataPolicy::default(),
        )
        .unwrap(),
    )
}

#[tokio::test]
async fn scratch_child_probe_claims_only_the_current_first_execute_without_replay_authority() {
    use slug_bzlmod_v2::SelectedScratchOperation;

    let extension = SCRATCH_TEST_EXTENSION.replace("    p =", "    ctx.getenv('MISSING')\n    p =");
    let (mut tx, key, tracker, resources) =
        ordinary_checkpoint_test(SCRATCH_TEST_MODULE, &extension).await;
    let original = tx.compute(&key).await.unwrap();
    assert!(
        matches!(&original, SourcePreparationOutcome::Complete(Ok(owner))
        if owner.result().as_ref().is_err())
    );
    tracker.take();
    let probe = SelectedExtensionProcessInput::probe_scratch_child(key.0.workspace.dupe());
    tx = enable_scratch_child(tx, &probe, &tracker, &resources).await;
    let SourcePreparationOutcome::Need(needs) = tx.compute(&key).await.unwrap() else {
        panic!("expected the first Execute after the scratch child");
    };
    let prefix = needs.only_selected_extension_process_request().unwrap();
    let claimed = crate::claim_discovered_extension_checkpoint(&mut tx, &probe, prefix)
        .await
        .unwrap();
    assert!(claimed.prefix().same_instance(prefix));
    assert_eq!(prefix.owner(), &key.0.owner);
    assert_eq!(prefix.process_index(), 0);
    assert!(prefix.predecessor().is_none());
    assert_eq!(
        claimed.execute_site().unwrap().label(),
        &CanonicalLabel::parse("@@dep+//:ext.bzl").unwrap()
    );
    let operations = prefix.operations().collect::<Vec<_>>();
    assert!(matches!(operations.as_slice(), [
        SelectedScratchOperation::Path { .. },
        SelectedScratchOperation::Child { result, .. },
        SelectedScratchOperation::File { path: first, blob: before, executable: false },
        SelectedScratchOperation::File { path: last, blob: after, executable: true },
    ] if result == first && first == last && result.relative() == "crate/config.json"
        && before.bytes() == b"earlier" && after.bytes() == b"final"));
    assert_eq!(
        prefix.process().arguments()[2].spelling(),
        "/__slug_module/crate/config.json"
    );
    assert!(probe.ordinary_predecessor(&claimed, &resources).is_err());
    let checkpoint = claimed.checkpoint_key();
    assert!(
        crate::compute_selected_scratch_prefix(&mut tx, &checkpoint)
            .await
            .is_err()
    );
    let tools = scratch_child_tool_requests(checkpoint);
    assert!(
        crate::compute_selected_tool_source_requests(&mut tx, &tools)
            .await
            .is_err()
    );
    let fresh = SelectedExtensionProcessInput::probe_scratch_child(key.0.workspace.dupe());
    assert!(
        crate::claim_discovered_extension_checkpoint(&mut tx, &fresh, prefix)
            .await
            .is_err()
    );
    assert_eq!(
        ordinary_checkpoint_prints(&tracker, "private attempt must not publish"),
        0
    );
    tx = set_scratch_test_process(tx, &tracker, &resources, None, None, None).await;
    let restored = tx.compute(&key).await.unwrap();
    assert!(HostSelectedExtensionOwnerPureObservationKey::equality(
        &original, &restored
    ));
}

#[tokio::test]
async fn scratch_child_preparation_rechecks_only_the_live_first_claim() {
    let extension = SCRATCH_TEST_EXTENSION.replace("ctx.execute(['generator'", "ctx.execute([p");
    let (tx, key, tracker, resources) =
        ordinary_checkpoint_test(SCRATCH_TEST_MODULE, &extension).await;
    let [probe, prepare, _] = scratch_child_inputs(&key);
    assert!(probe.probes_scratch_child() && !probe.prepares_scratch_child());
    assert!(prepare.prepares_scratch_child() && !prepare.probes_scratch_child());
    let mut tx = enable_scratch_child(tx, &probe, &tracker, &resources).await;
    let SourcePreparationOutcome::Need(blocked) = tx.compute(&key).await.unwrap() else {
        panic!("expected a probe checkpoint");
    };
    let prior = blocked.only_selected_extension_process_request().unwrap();
    let refused = crate::claim_discovered_extension_checkpoint(&mut tx, &probe, prior)
        .await
        .unwrap();
    tx = enable_scratch_child(tx, &prepare, &tracker, &resources).await;
    let SourcePreparationOutcome::Need(needs) = tx.compute(&key).await.unwrap() else {
        panic!("expected a fresh preparation checkpoint");
    };
    let prefix = needs.only_selected_extension_process_request().unwrap();
    assert_eq!(prefix, prior);
    assert!(!prefix.same_instance(prior));
    assert!(
        crate::claim_discovered_extension_checkpoint(&mut tx, &prepare, prior)
            .await
            .is_err()
    );
    assert!(prepare.ordinary_predecessor(&refused, &resources).is_err());
    let claimed = crate::claim_discovered_extension_checkpoint(&mut tx, &prepare, prefix)
        .await
        .unwrap();
    assert!(claimed.prefix().same_instance(prefix));
    assert_eq!(claimed.execute_site(), refused.execute_site());
    assert!(
        prepare
            .ordinary_predecessor(&claimed, &resources)
            .unwrap()
            .is_none()
    );
    assert!(!prepare.has_ordinary_replay());
    let fresh = SelectedExtensionProcessInput::prepare_scratch_child(key.0.workspace.dupe());
    assert!(fresh.ordinary_predecessor(&claimed, &resources).is_err());
    assert!(
        prepare
            .ordinary_predecessor(&claimed, &scratch_test_resources())
            .is_err()
    );
    let tools = scratch_child_tool_requests(claimed.checkpoint_key());
    let SourcePreparationOutcome::Complete(Ok(requests)) =
        crate::compute_selected_tool_source_requests(&mut tx, &tools)
            .await
            .unwrap()
    else {
        panic!("expected preparation of the first scratch executable");
    };
    assert!(requests.prefix().prefix().same_instance(prefix));
    // A warm result still needs the exact live tracked command.
    for authority in [probe, fresh] {
        tx = set_scratch_test_process(
            tx,
            &tracker,
            &resources,
            Some(&prepare),
            Some(authority),
            Some(std::time::Instant::now() + std::time::Duration::from_secs(60)),
        )
        .await;
        assert!(
            crate::compute_selected_tool_source_requests(&mut tx, &tools)
                .await
                .is_err()
        );
    }
    assert_eq!(
        ordinary_checkpoint_prints(&tracker, "private attempt must not publish"),
        0
    );
}

include!("pair_tests.rs");

#[tokio::test]
async fn scratch_child_probe_preserves_pure_paths_reflection_errors_and_prints() {
    for (body, success) in [
        (
            "if str(p) != 'crate' or hasattr(p, 'get_child') or hasattr(ctx, 'file'):\n        fail('changed pure receiver')",
            true,
        ),
        (
            "fail('Object of type `module_extension_scratch_path` has no attribute `get_child`')",
            false,
        ),
        ("p.other_child('x')", false),
        ("str(p).get_child('x')", false),
    ] {
        let extension = format!(
            "def impl(ctx):\n    print('pure')\n    p = ctx.path('crate')\n    {body}\next = module_extension(implementation=impl, environ=['FACTOR','MISSING','FACTOR'])\n"
        );
        let (mut tx, key, tracker, resources) =
            ordinary_checkpoint_test(SCRATCH_PROVENANCE_DOWNLOAD_MODULE, &extension).await;
        let original = tx.compute(&key).await.unwrap();
        assert!(
            matches!(&original, SourcePreparationOutcome::Complete(Ok(owner))
            if owner.result().is_ok() == success),
            "{body}: {original:?}"
        );
        assert_eq!(ordinary_checkpoint_prints(&tracker, "pure"), 1);
        for input in scratch_child_inputs(&key) {
            tx = enable_scratch_child(tx, &input, &tracker, &resources).await;
            let observed = tx.compute(&key).await.unwrap();
            assert!(
                HostSelectedExtensionOwnerPureObservationKey::equality(&original, &observed),
                "{body}: {observed:?}"
            );
            assert_eq!(ordinary_checkpoint_prints(&tracker, "pure"), 1);
        }
    }
}

#[tokio::test]
async fn scratch_child_probe_refuses_new_needs_early_execute_and_scratch_only_completion() {
    const DOWNLOAD: &str =
        "ctx.download(url='file:///generator', output=ctx.path('tool'), sha256='00' * 32)";
    for (before, after, ordinary_download) in [
        (DOWNLOAD, "ctx.execute(['generator'])", true),
        ("", DOWNLOAD, false),
        ("", "ctx.getenv('UNOBSERVED')", false),
        (
            "if hasattr(ctx, 'execute'):\n        ctx.execute(['generator'])",
            "pass",
            false,
        ),
        ("", "ctx.file(p, 'scratch only')", false),
        (
            "if hasattr(ctx, 'file'):\n        return None",
            "pass",
            false,
        ),
    ] {
        let extension = format!(
            "def impl(ctx):\n    print('speculative')\n    {before}\n    p = ctx.path('crate').get_child('config.json')\n    {after}\next = module_extension(implementation=impl, environ=['FACTOR','MISSING','FACTOR'])\n"
        );
        let (mut tx, key, tracker, resources) =
            ordinary_checkpoint_test(SCRATCH_PROVENANCE_DOWNLOAD_MODULE, &extension).await;
        for input in scratch_child_inputs(&key)
            .into_iter()
            .chain([scratch_owner_input(&key)])
        {
            tx = enable_scratch_child(tx, &input, &tracker, &resources).await;
            let outcome = tx.compute(&key).await.unwrap();
            if ordinary_download {
                assert!(matches!(&outcome, SourcePreparationOutcome::Need(needs)
                    if needs.selected_extension_downloads().len() == 1
                        && needs.selected_extension_process_request().is_none()));
            } else {
                assert!(
                    matches!(&outcome, SourcePreparationOutcome::Complete(Ok(owner))
                    if owner.result().as_ref().is_err()),
                    "{extension}: {outcome:?}"
                );
            }
            assert_eq!(ordinary_checkpoint_prints(&tracker, "speculative"), 0);
        }
    }
}
