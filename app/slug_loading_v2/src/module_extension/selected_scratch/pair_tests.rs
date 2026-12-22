#[tokio::test]
async fn scratch_child_pair_preserves_foreign_pure_owner_and_rejects_stale_claims() {
    let (mut tx, key, tracker, resources) =
        ordinary_checkpoint_test(SCRATCH_TEST_MODULE, SCRATCH_TEST_EXTENSION).await;
    let pure = tx.compute(&key).await.unwrap();
    let foreign = SelectedExtensionProcessInput::scratch_child_pair(
        key.0.workspace.dupe(),
        CanonicalRepoName::new("other+extension").unwrap(),
    );
    tx = enable_scratch_child(tx, &foreign, &tracker, &resources).await;
    assert!(HostSelectedExtensionOwnerPureObservationKey::equality(
        &pure,
        &tx.compute(&key).await.unwrap()
    ));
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
    for other in [probe, prepare, fresh, foreign] {
        assert!(other.ordinary_predecessor(&claim, &resources).is_err());
        tx = enable_scratch_child(tx, &other, &tracker, &resources).await;
        assert!(
            crate::claim_discovered_extension_checkpoint(&mut tx, &other, prefix)
                .await
                .is_err()
        );
    }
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

#[tokio::test]
async fn scratch_child_pair_replays_only_one_silent_result_to_the_same_owner() {
    use slug_bzlmod_v2::SelectedScratchCapturedBytes;
    use slug_bzlmod_v2::SelectedScratchCapturedEntry;
    use slug_bzlmod_v2::SelectedScratchProcessResult;

    use super::selected_scratch::SelectedExtensionReplay;

    let extension = tool_test_source(true, true, "")
        .replace(
            "ctx.path('generator')",
            "ctx.path('crate').get_child('generator')",
        )
        .replace(
            "fail('must not execute after checkpoint')",
            "print('no speculative output')\n    ctx.execute([p, 'generate'])",
        );
    let (tx, key, tracker, r) = ordinary_checkpoint_test(SCRATCH_TEST_MODULE, &extension).await;
    let [_, _, pair] = scratch_child_inputs(&key);
    let mut tx = scratch_pair_guest_inputs(tx, &tracker, &r, &pair, None).await;
    let SourcePreparationOutcome::Need(need) = tx.compute(&key).await.unwrap() else {
        panic!("expected a first checkpoint");
    };
    let first = crate::claim_discovered_extension_checkpoint(
        &mut tx,
        &pair,
        need.only_selected_extension_process_request().unwrap(),
    )
    .await
    .unwrap();
    let guest = guest_test_api::SelectedGuestNamespaceFactsKey::new(
        runtime_test_api::RuntimeSourceProfileKey::new(scratch_child_tool_requests(
            first.checkpoint_key(),
        )),
    );
    let plan = runtime_test_requests(
        crate::compute_runtime_source_requests(&mut tx, guest.profile_key().requests_key())
            .await
            .unwrap(),
    );
    tx = scratch_pair_guest_inputs(tx, &tracker, &r, &pair, Some(&plan)).await;
    let facts = guest_test_facts(
        crate::compute_selected_guest_namespace_facts(&mut tx, &guest)
            .await
            .unwrap(),
    );
    let prefix = facts.profile().tool_sources().prefix().prefix();
    assert_eq!(prefix, first.prefix());
    let append = |code, stdout: &[u8], stderr: &[u8]| {
        let entries = prefix
            .entries()
            .iter()
            .map(|entry| SelectedScratchCapturedEntry {
                path: entry.path().relative().into(),
                mode: entry.mode(),
                bytes: entry
                    .blob()
                    .map(|blob| SelectedScratchCapturedBytes::Sealed(blob.dupe())),
            });
        let result =
            SelectedScratchProcessResult::capture(prefix.dupe(), code, stdout, stderr, entries)
                .unwrap();
        SelectedExtensionReplay::append(None, facts.dupe(), result, &r)
    };
    assert!(append(1, b"", b"").is_err());
    assert!(append(0, b"x", b"").is_err());
    assert!(append(0, b"", b"x").is_err());
    let replay = append(0, b"", b"").unwrap();
    let [probe, prepare, fresh] = scratch_child_inputs(&key);
    for other in [probe, prepare, fresh] {
        assert!(other.advance_ordinary(&replay, &r).is_err());
    }
    let next = pair.advance_ordinary(&replay, &r).unwrap();
    assert!(next.is_scratch_child_pair() && next.has_ordinary_replay());
    assert!(next.advance_ordinary(&replay, &r).is_err());
    tx = enable_scratch_child(tx, &next, &tracker, &r).await;
    let SourcePreparationOutcome::Need(need) = tx.compute(&key).await.unwrap() else {
        panic!("expected the immediate successor");
    };
    let second = need.only_selected_extension_process_request().unwrap();
    assert_eq!(second.process_index(), 1);
    assert_eq!(second.process().arguments()[1].spelling(), "generate");
    assert!(second.predecessor().unwrap().same_instance(replay.result()));
    let claim = crate::claim_discovered_extension_checkpoint(&mut tx, &next, second)
        .await
        .unwrap();
    let prior = next.ordinary_predecessor(&claim, &r).unwrap().unwrap();
    assert!(prior.result().same_instance(replay.result()));
    assert!(pair.ordinary_predecessor(&claim, &r).is_err());
    assert_eq!(
        ordinary_checkpoint_prints(&tracker, "no speculative output"),
        0
    );
}
