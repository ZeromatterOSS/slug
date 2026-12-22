#[tokio::test]
async fn scratch_child_pair_preserves_foreign_pure_owner_and_rejects_stale_claims() {
    let (mut tx, key, tracker, resources) =
        ordinary_checkpoint_test(SCRATCH_TEST_MODULE, SCRATCH_TEST_EXTENSION).await;
    let pure = tx.compute(&key).await.unwrap();
    let foreign = SelectedExtensionProcessInput::scratch_child_pair(
        key.0.workspace.dupe(),
        CanonicalRepoName::new("other+extension").unwrap(),
    );
    let foreign_owner = SelectedExtensionProcessInput::scratch_child_owner(
        key.0.workspace.dupe(),
        CanonicalRepoName::new("other+extension").unwrap(),
    );
    for input in [&foreign, &foreign_owner] {
        tx = enable_scratch_child(tx, input, &tracker, &resources).await;
        assert!(HostSelectedExtensionOwnerPureObservationKey::equality(
            &pure,
            &tx.compute(&key).await.unwrap()
        ));
    }
    let [probe, prepare, pair] = scratch_child_inputs(&key);
    assert!(pair.is_scratch_child_pair());
    assert!(!pair.probes_scratch_child() && !pair.prepares_scratch_child());
    tx = enable_scratch_child(tx, &pair, &tracker, &resources).await;
    let SourcePreparationOutcome::Need(need) = tx.compute(&key).await.unwrap() else {
        panic!("expected a child checkpoint");
    };
    let prefix = need.only_selected_extension_process_request().unwrap();
    let claim = crate::claim_discovered_extension_checkpoint(&mut tx, &pair, prefix)
        .await
        .unwrap();
    assert!(
        pair.ordinary_predecessor(&claim, &resources)
            .unwrap()
            .is_none()
    );
    let [_, _, fresh] = scratch_child_inputs(&key);
    for other in [
        probe,
        prepare,
        fresh,
        foreign,
        foreign_owner,
        scratch_owner_input(&key),
    ] {
        assert!(other.ordinary_predecessor(&claim, &resources).is_err());
        tx = enable_scratch_child(tx, &other, &tracker, &resources).await;
        assert!(
            crate::claim_discovered_extension_checkpoint(&mut tx, &other, prefix)
                .await
                .is_err()
        );
    }
}

fn scratch_owner_input(
    key: &HostSelectedExtensionOwnerPureObservationKey,
) -> SelectedExtensionProcessInput {
    SelectedExtensionProcessInput::scratch_child_owner(
        key.0.workspace.dupe(),
        key.0.owner.unique_name().clone(),
    )
}

// Keep the same tracked discovery while installing the normal raw guest and
// runtime inputs. No completed tool, profile or namespace result is injected.
async fn scratch_pair_guest_inputs(
    tx: dice::DiceTransaction,
    tracker: &Arc<RepositoryRuleActivationTracker>,
    resources: &slug_bzlmod_v2::SelectedScratchResources,
    pair: &SelectedExtensionProcessInput,
    plan: Option<&runtime_test_api::ObservedRuntimeSourceRequests>,
) -> dice::DiceTransaction {
    scratch_test_transaction(
        tx,
        tracker.clone(),
        resources,
        RepositoryEnvironmentSnapshot::empty(),
        Some(std::time::Instant::now() + std::time::Duration::from_secs(60)),
        Some(ScratchTestProcess {
            tracked: Some(pair.dupe()),
            authority: Some(pair.dupe()),
        }),
        |updater, data| {
            let workspace = NormalizedAbsolutePath::new(REPO_RULE_WORKSPACE).unwrap();
            let runtime = runtime_test_policy(resources, &[], Default::default());
            let guest = guest_test_policy();
            data.data
                .set(runtime_test_authorization(&runtime, resources));
            data.data.set(guest_test_tx(guest, resources));
            updater
                .changed_to([(
                    runtime_test_bzl::RuntimeSourceDeclarationPolicyKey::new(workspace.dupe()),
                    Some(runtime),
                )])
                .unwrap();
            updater
                .changed_to([(
                    runtime_test_bzl::RawGuestNamespacePolicyKey::new(workspace),
                    Some(guest),
                )])
                .unwrap();
            if let Some(plan) = plan {
                let (scratch, raw) = runtime_test_ready_scratch(plan, resources);
                data.data.set(scratch);
                updater.changed_to([raw.unwrap()]).unwrap();
            }
        },
    )
    .await
}

fn scratch_pair_extension(tail: &str) -> String {
    let source = tool_test_source(true, true, "")
        .replace(
            "ctx.path('generator')",
            "ctx.path('crate').get_child('generator')",
        )
        .replace(
            "fail('must not execute after checkpoint')",
            &format!(
                "print('no speculative output')\n    ctx.execute([p, 'generate'])\n    {tail}"
            ),
        );
    format!("repo = repository_rule(lambda ctx: None)\n{source}")
}

// Use the real request/profile/namespace chain at both ordinals. Only the
// raw ELF metadata and the native process result are test observations.
async fn scratch_pair_step(
    tx: dice::DiceTransaction,
    key: &HostSelectedExtensionOwnerPureObservationKey,
    tracker: &Arc<RepositoryRuleActivationTracker>,
    r: &slug_bzlmod_v2::SelectedScratchResources,
    input: &SelectedExtensionProcessInput,
    previous: Option<(
        &SelectedExtensionProcessInput,
        &crate::SelectedExtensionReplay,
    )>,
) -> (
    dice::DiceTransaction,
    Result<crate::SelectedExtensionReplay, crate::SelectedScratchPrefixError>,
) {
    use slug_bzlmod_v2::SelectedScratchCapturedBytes;
    use slug_bzlmod_v2::SelectedScratchCapturedEntry;
    use slug_bzlmod_v2::SelectedScratchProcessResult;

    use super::selected_scratch::SelectedExtensionReplay;

    let mut tx = scratch_pair_guest_inputs(tx, tracker, r, input, None).await;
    let SourcePreparationOutcome::Need(need) = tx.compute(key).await.unwrap() else {
        panic!("expected a child checkpoint");
    };
    let requested = need.only_selected_extension_process_request().unwrap();
    let claim = crate::claim_discovered_extension_checkpoint(&mut tx, input, requested)
        .await
        .unwrap();
    let prior = input.ordinary_predecessor(&claim, r).unwrap();
    assert_eq!(requested.process_index(), usize::from(previous.is_some()));
    if let Some((first, query)) = previous {
        assert!(first.ordinary_predecessor(&claim, r).is_err());
        assert_eq!(requested.process().arguments()[1].spelling(), "generate");
        assert!(
            requested
                .predecessor()
                .unwrap()
                .same_instance(query.result())
        );
        assert!(prior.unwrap().result().same_instance(query.result()));
    } else {
        assert!(prior.is_none());
    }
    let guest = guest_test_api::SelectedGuestNamespaceFactsKey::new(
        runtime_test_api::RuntimeSourceProfileKey::new(scratch_child_tool_requests(
            claim.checkpoint_key(),
        )),
    );
    let plan = runtime_test_requests(
        crate::compute_runtime_source_requests(&mut tx, guest.profile_key().requests_key())
            .await
            .unwrap(),
    );
    tx = scratch_pair_guest_inputs(tx, tracker, r, input, Some(&plan)).await;
    let facts = guest_test_facts(
        crate::compute_selected_guest_namespace_facts(&mut tx, &guest)
            .await
            .unwrap(),
    );
    let prefix = facts.profile().tool_sources().prefix().prefix();
    assert_eq!(prefix, claim.prefix());
    let append = |code, stdout: &[u8], stderr: &[u8]| {
        let mut entries = prefix
            .entries()
            .iter()
            .map(|entry| SelectedScratchCapturedEntry {
                path: entry.path().relative().into(),
                mode: entry.mode(),
                bytes: entry
                    .blob()
                    .map(|blob| SelectedScratchCapturedBytes::Sealed(blob.dupe())),
            })
            .collect::<Vec<_>>();
        if previous.is_some() {
            entries.push(SelectedScratchCapturedEntry {
                path: "result".into(),
                mode: 0o644,
                bytes: Some(SelectedScratchCapturedBytes::Owned(b"generated".to_vec())),
            });
        }
        let result = SelectedScratchProcessResult::capture(
            prefix.dupe(),
            code,
            stdout,
            stderr,
            entries.into_iter(),
        )
        .unwrap();
        SelectedExtensionReplay::append(previous.map(|(_, query)| query), facts.dupe(), result, r)
    };
    assert!(append(1, b"", b"").is_err());
    assert!(append(0, b"x", b"").is_err());
    assert!(append(0, b"", b"x").is_err());
    (tx, append(0, b"", b""))
}

#[tokio::test]
async fn scratch_child_pair_replays_only_one_silent_result_to_the_same_owner() {
    let extension = scratch_pair_extension("pass");
    let (tx, key, tracker, r) = ordinary_checkpoint_test(SCRATCH_TEST_MODULE, &extension).await;
    let [_, _, pair] = scratch_child_inputs(&key);
    let (tx, query) = scratch_pair_step(tx, &key, &tracker, &r, &pair, None).await;
    let replay = query.unwrap();
    let [probe, prepare, fresh] = scratch_child_inputs(&key);
    for other in [probe, prepare, fresh, scratch_owner_input(&key)] {
        assert!(other.advance_ordinary(&replay, &r).is_err());
    }
    let next = pair.advance_ordinary(&replay, &r).unwrap();
    assert!(next.is_scratch_child_pair() && next.has_ordinary_replay());
    assert!(next.advance_ordinary(&replay, &r).is_err());
    let (_, generate) =
        scratch_pair_step(tx, &key, &tracker, &r, &next, Some((&pair, &replay))).await;
    assert!(generate.is_err());
    assert_eq!(
        ordinary_checkpoint_prints(&tracker, "no speculative output"),
        0
    );
}

#[tokio::test]
async fn scratch_child_owner_requires_both_calls_before_the_terminal() {
    for extension in [
        "def impl(ctx):\n    print('early')\n    repo(name='proof')\n",
        "def impl(ctx):\n    p=ctx.path('crate').get_child('p')\n    print('early')\n    repo(name='proof')\n",
    ] {
        let source = format!(
            "repo=repository_rule(lambda ctx: None)\n{extension}ext=module_extension(implementation=impl, environ=['FACTOR','MISSING','FACTOR'])\n"
        );
        let (tx, key, tracker, r) =
            ordinary_checkpoint_test(SCRATCH_PROVENANCE_DOWNLOAD_MODULE, &source).await;
        let mut tx = enable_scratch_child(tx, &scratch_owner_input(&key), &tracker, &r).await;
        let outcome = tx.compute(&key).await.unwrap();
        assert!(
            matches!(outcome, SourcePreparationOutcome::Complete(Ok(owner))
            if owner.result().is_err())
        );
        assert_eq!(ordinary_checkpoint_prints(&tracker, "early"), 0);
    }
    let extension = scratch_pair_extension("repo(name='proof')")
        .replace("ctx.execute([p, 'generate'])", "pass");
    let (tx, key, tracker, r) = ordinary_checkpoint_test(SCRATCH_TEST_MODULE, &extension).await;
    let first = scratch_owner_input(&key);
    let (tx, query) = scratch_pair_step(tx, &key, &tracker, &r, &first, None).await;
    let second = first.advance_ordinary(&query.unwrap(), &r).unwrap();
    let mut tx = enable_scratch_child(tx, &second, &tracker, &r).await;
    assert!(
        matches!(tx.compute(&key).await.unwrap(), SourcePreparationOutcome::Complete(Ok(owner))
        if owner.result().is_err())
    );
    assert_eq!(
        ordinary_checkpoint_prints(&tracker, "no speculative output"),
        0
    );
}

#[tokio::test]
async fn scratch_child_owner_certifies_generated_bytes_once_and_refuses_extra_work() {
    let module = SCRATCH_TEST_MODULE.replace("value='final'", "value='final', file='//:watch.txt'");
    for (tail, success, watch) in [
        ("repo(name='proof')", true, true),
        ("repo(name='proof')", true, false),
        ("ctx.execute([p, 'third'])", false, false),
        (
            "ctx.download(url='file:///new', output=ctx.path('new'), sha256='00' * 32)",
            false,
            false,
        ),
        ("fail('invalid terminal')", false, false),
    ] {
        let observe = if watch {
            "for mod in ctx.modules:\n        for tag in mod.tags.from_cargo:\n            ctx.watch(tag.file)"
        } else {
            "pass"
        };
        let extension = scratch_pair_extension(&format!(
            "if ctx.read('result') != 'generated':\n        fail('missing Generate bytes')\n    {observe}\n    {tail}"
        )).replace("'value':attr.string()", "'value':attr.string(),'file':attr.label()");
        let (tx, key, tracker, r) = ordinary_checkpoint_test(&module, &extension).await;
        let first = scratch_owner_input(&key);
        assert!(first.is_scratch_child_pair() && first.is_scratch_child_owner());
        let (tx, query) = scratch_pair_step(tx, &key, &tracker, &r, &first, None).await;
        let query = query.unwrap();
        let second = first.advance_ordinary(&query, &r).unwrap();
        let (tx, generate) =
            scratch_pair_step(tx, &key, &tracker, &r, &second, Some((&first, &query))).await;
        let generate = generate.unwrap();
        assert_eq!(generate.completed(), 2);
        assert!(first.advance_ordinary(&generate, &r).is_err());
        let terminal = second.advance_ordinary(&generate, &r).unwrap();
        assert!(terminal.is_scratch_child_pair() && terminal.is_scratch_child_owner());
        assert!(terminal.advance_ordinary(&generate, &r).is_err());
        assert!(terminal.advance_ordinary(&query, &r).is_err());
        assert_eq!(
            ordinary_checkpoint_prints(&tracker, "no speculative output"),
            0
        );
        let mut tx = enable_scratch_child(tx, &terminal, &tracker, &r).await;
        let certificate = crate::HostSelectedExtensionOwnerCertificateObservationKey::new(
            key.0.workspace.dupe(),
            key.0.owner.clone(),
        );
        if watch {
            let SourcePreparationOutcome::Need(need) = tx.compute(&certificate).await.unwrap()
            else {
                panic!("expected a terminal watch request");
            };
            assert!(
                need.only_path_observations()
                    .unwrap()
                    .demands()
                    .iter()
                    .any(|demand| demand.path().as_path().ends_with("watch.txt"))
            );
            assert_eq!(
                ordinary_checkpoint_prints(&tracker, "no speculative output"),
                0
            );
            tx = selected_watch_observations(
                tx,
                selected_watch_epoch(&module, &extension, Some(b"watch")),
            )
            .await;
            tx = enable_scratch_child(tx, &terminal, &tracker, &r).await;
        }
        let SourcePreparationOutcome::Complete(Ok(value)) = tx.compute(&certificate).await.unwrap()
        else {
            panic!("unexpected successor demand");
        };
        if success {
            let repositories = value.result().as_ref().as_ref().unwrap();
            assert!(
                repositories
                    .iter()
                    .map(|(_, _, generated, _)| generated)
                    .eq(["proof"])
            );
            assert_eq!(
                value
                    .observations()
                    .observations()
                    .iter()
                    .filter(|(demand, _)| {
                        demand.path().as_path().ends_with("watch.txt")
                            && demand.operation() == PathObservationOperation::FileDigest
                    })
                    .count(),
                usize::from(watch)
            );
        } else {
            assert!(value.result().is_err());
        }
        assert_eq!(
            ordinary_checkpoint_prints(&tracker, "no speculative output"),
            usize::from(success)
        );
        tx = set_scratch_test_process(
            tx,
            &tracker,
            &r,
            Some(&terminal),
            Some(second),
            Some(std::time::Instant::now() + std::time::Duration::from_secs(60)),
        )
        .await;
        assert!(
            matches!(tx.compute(&key).await.unwrap(), SourcePreparationOutcome::Complete(Ok(owner))
            if owner.result().is_err())
        );
        assert_eq!(
            ordinary_checkpoint_prints(&tracker, "no speculative output"),
            0
        );
    }
}
