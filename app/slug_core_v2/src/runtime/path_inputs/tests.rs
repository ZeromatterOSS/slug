use std::sync::Arc;

use dice::DetectCycles;
use dice::Dice;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathObservationEpochKey;
use slug_workspace_v2::PathObservationInputKey;
use slug_workspace_v2::PathObservationKey;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;
use slug_workspace_v2::PathOutcome;

use super::*;

fn demand(name: &str) -> PathObservationDemand {
    PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(format!("/workspace/{name}")).unwrap(),
        PathObservationOperation::FileBytes,
    )
}

fn epoch(demand: PathObservationDemand, bytes: &[u8]) -> PathObservationEpoch {
    PathObservationEpoch::new([(
        demand,
        PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(bytes))),
    )])
    .unwrap()
}

#[tokio::test]
async fn observed_append_transfers_the_table_and_stages_only_new_cells() {
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let existing = demand("existing");
    let added = demand("added");
    let mut desired = epoch(existing.clone(), b"old");
    let original_table = std::ptr::from_ref(desired.observations());
    let ledger = NativePathInputLedger::new(&desired);
    let mut update = dice.updater();
    ledger.inject_attempt(&mut update, &desired).unwrap();
    let mut historical = update.commit().await;
    ledger.confirm_attempt(&desired);
    assert!(!ledger.has_exact_append(&desired));

    let batch = epoch(existing.clone(), b"old")
        .try_union(&epoch(added.clone(), b"new"))
        .unwrap();
    ledger.append_observations(&mut desired, &batch).unwrap();
    assert!(ledger.has_exact_append(&desired));
    assert!(!ledger.has_exact_append(&batch));
    assert_eq!(std::ptr::from_ref(desired.observations()), original_table);
    let mut discarded = dice.updater();
    ledger.inject_attempt(&mut discarded, &desired).unwrap();
    // The equal existing row belongs to the left table and is not staged.
    discarded
        .changed_to([(
            PathObservationInputKey::new(existing.clone()),
            desired.get(&existing).cloned(),
        )])
        .unwrap();
    drop(discarded);

    let mut update = dice.updater();
    ledger.inject_attempt(&mut update, &desired).unwrap();
    let mut current = update.commit().await;
    let added_key = PathObservationInputKey::new(added.clone());
    assert_eq!(
        current.compute(&added_key).await.unwrap().as_ref(),
        desired.get(&added)
    );
    assert!(historical.compute(&added_key).await.is_err());

    // An independently replaced table invalidates the append witness. Full
    // staging updates that row and clears the previously staged addition.
    let replacement = epoch(existing.clone(), b"replacement");
    let mut restore = dice.updater();
    ledger.inject_attempt(&mut restore, &replacement).unwrap();
    let mut restored = restore.commit().await;
    assert!(restored.compute(&added_key).await.unwrap().is_none());
    assert_eq!(
        restored
            .compute(&PathObservationInputKey::new(existing.clone()))
            .await
            .unwrap()
            .as_ref(),
        replacement.get(&existing),
    );
}

#[tokio::test]
async fn conflicting_optional_file_bytes_leave_singleton_and_ledger_available() {
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let optional = demand("paired");
    let actual = PathObservationDemand::new(
        PathObservationNamespace::Host,
        optional.path().clone(),
        PathObservationOperation::Lstat,
    );
    let singleton = PathObservationEpoch::new([(
        actual.clone(),
        PathObservationResult::Lstat(PathOperationResult::Missing),
    )])
    .unwrap();
    let prior = epoch(optional.clone(), b"retained");
    let mut desired = prior.clone();
    let ledger = NativePathInputLedger::new(&prior);
    let mut initial = dice.updater();
    ledger.inject_attempt(&mut initial, &desired).unwrap();
    let mut historical = initial.commit().await;
    ledger.confirm_attempt(&desired);
    let pair = singleton
        .try_union(&epoch(optional.clone(), b"new"))
        .unwrap();

    assert_eq!(
        ledger.append_observations(&mut desired, &pair),
        Err(PathObservationEpochError::ConflictingDemand(
            optional.clone()
        ))
    );
    assert!(desired.shares_observations(&prior));
    assert!(desired.get(&actual).is_none());
    {
        let state = ledger.state.lock().unwrap();
        assert_eq!(state.known.len(), 1);
        assert!(state.known.contains(&optional));
        assert!(matches!(
            &state.attempt,
            AttemptInputs::Confirmed(committed) if committed.shares_observations(&prior)
        ));
    }
    assert!(
        historical
            .compute(&PathObservationInputKey::new(actual.clone()))
            .await
            .is_err()
    );

    ledger
        .append_observations(&mut desired, &singleton)
        .unwrap();
    assert!(ledger.has_exact_append(&desired));
    let mut update = dice.updater();
    ledger.inject_attempt(&mut update, &desired).unwrap();
    let mut current = update.commit().await;
    assert_eq!(
        current
            .compute(&PathObservationInputKey::new(actual.clone()))
            .await
            .unwrap()
            .as_ref(),
        singleton.get(&actual)
    );
    assert_eq!(
        current
            .compute(&PathObservationInputKey::new(optional.clone()))
            .await
            .unwrap()
            .as_ref(),
        prior.get(&optional)
    );
}

#[tokio::test]
async fn discarded_selected_updater_keeps_union_for_abort_revocation_and_restoration() {
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let original = demand("original");
    let transient = demand("transient");
    let never_committed = demand("staged-but-discarded");
    let prior = epoch(original.clone(), b"old");
    let ledger = NativePathInputLedger::new(&prior);
    let mut initial = dice.updater();
    ledger.inject(&mut initial, &prior).unwrap();
    drop(initial.commit().await);

    let provisional = epoch(transient.clone(), b"temporary");
    let mut attempt = dice.updater();
    ledger.inject(&mut attempt, &provisional).unwrap();
    drop(attempt.commit().await);

    // Selected staging may be dropped by source/version retry before commit.
    let mut abandoned = dice.updater();
    ledger
        .inject(&mut abandoned, &epoch(never_committed.clone(), b"unused"))
        .unwrap();
    drop(abandoned);
    assert_eq!(ledger.state.lock().unwrap().known.len(), 3);

    let mut restore = dice.updater();
    ledger.inject(&mut restore, &prior).unwrap();
    let mut restored = restore.commit().await;
    assert!(matches!(
        restored
            .compute(&PathObservationKey::new(original.clone()))
            .await
            .unwrap(),
        PathOutcome::Complete(result) if result == *prior.get(&original).unwrap()
    ));
    for absent in [transient, never_committed] {
        assert!(
            restored
                .compute(&PathObservationInputKey::new(absent.clone()))
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            restored
                .compute(&PathObservationKey::new(absent))
                .await
                .unwrap(),
            PathOutcome::Need(_)
        ));
    }
    assert!(restored.compute(&PathObservationEpochKey).await.is_err());
}

#[tokio::test]
async fn selected_subset_revokes_surplus_and_successor_does_not_resurrect_it() {
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let selected = demand("selected");
    let surplus = demand("surplus");
    let full = PathObservationEpoch::from_shared([
        (
            selected.clone(),
            epoch(selected.clone(), b"a")
                .get(&selected)
                .unwrap()
                .clone(),
        ),
        (
            surplus.clone(),
            epoch(surplus.clone(), b"b").get(&surplus).unwrap().clone(),
        ),
    ])
    .unwrap();
    let ledger = NativePathInputLedger::new(&PathObservationEpoch::empty());
    let mut attempt = dice.updater();
    ledger.inject(&mut attempt, &full).unwrap();
    drop(attempt.commit().await);
    let retained = epoch(selected.clone(), b"a");
    let mut acceptance = dice.updater();
    ledger.inject(&mut acceptance, &retained).unwrap();
    drop(acceptance.commit().await);
    drop(ledger);

    let successor = NativePathInputLedger::new(&retained);
    let mut next = dice.updater();
    successor.inject(&mut next, &retained).unwrap();
    let mut next = next.commit().await;
    assert!(matches!(
        next.compute(&PathObservationKey::new(selected))
            .await
            .unwrap(),
        PathOutcome::Complete(_)
    ));
    assert!(matches!(
        next.compute(&PathObservationKey::new(surplus))
            .await
            .unwrap(),
        PathOutcome::Need(_)
    ));
}

#[tokio::test]
async fn attempt_deltas_follow_confirmed_inputs_through_retry_and_restoration() {
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let remove = demand("remove");
    let replace = demand("replace");
    let added = demand("added");
    let fixed = demand("fixed");
    let canceled = demand("canceled");
    let workset = |rows: &[(PathObservationDemand, &[u8])]| {
        PathObservationEpoch::new(rows.iter().map(|(demand, bytes)| {
            (
                demand.clone(),
                PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(*bytes))),
            )
        }))
        .unwrap()
    };
    let initial = workset(&[
        (remove.clone(), b"old"),
        (replace.clone(), b"before"),
        (fixed.clone(), b"same"),
    ]);
    let desired = workset(&[
        (added.clone(), b"new"),
        (replace.clone(), b"after"),
        (fixed.clone(), b"same"),
    ]);
    let ledger = NativePathInputLedger::new(&initial);
    let mut init = dice.updater();
    ledger.inject_attempt(&mut init, &initial).unwrap();
    let mut historical = init.commit().await;
    ledger.confirm_attempt(&initial);

    let mut discarded = dice.updater();
    ledger
        .inject_attempt(
            &mut discarded,
            &workset(&[
                (canceled.clone(), b"discarded"),
                (replace.clone(), b"after"),
            ]),
        )
        .unwrap();
    drop(discarded);

    let mut update = dice.updater();
    ledger.inject_attempt(&mut update, &desired).unwrap();
    let mut applied = update.commit().await;
    ledger.confirm_attempt(&desired);
    for key in [&remove, &replace, &added, &fixed] {
        let old = historical
            .compute(&PathObservationKey::new(key.clone()))
            .await
            .unwrap();
        match (old, initial.get(key)) {
            (PathOutcome::Complete(actual), Some(expected)) => assert_eq!(&actual, expected),
            (PathOutcome::Need(needs), None) => {
                assert_eq!(needs.demands(), std::slice::from_ref(key))
            }
            (outcome, expected) => {
                panic!("unexpected historical outcome {outcome:?} for {expected:?}")
            }
        }
        assert_eq!(
            applied
                .compute(&PathObservationInputKey::new(key.clone()))
                .await
                .unwrap()
                .as_ref(),
            desired.get(key),
        );
    }
    let mut same = dice.updater();
    ledger.inject_attempt(&mut same, &desired.clone()).unwrap();
    let same = same.commit().await;
    assert!(same.equivalent(&applied));

    let mut newer = dice.updater();
    ledger.inject(&mut newer, &initial).unwrap();
    drop(newer.commit().await);
    ledger.forget_attempt();
    let mut retry = dice.updater();
    ledger.inject_attempt(&mut retry, &desired).unwrap();
    let mut retried = retry.commit().await;
    assert_eq!(
        retried
            .compute(&PathObservationInputKey::new(replace.clone()))
            .await
            .unwrap()
            .as_ref(),
        desired.get(&replace),
    );

    let mut restore = dice.updater();
    ledger.inject(&mut restore, &initial).unwrap();
    let mut restored = restore.commit().await;
    for key in [remove, replace, added, fixed, canceled] {
        assert_eq!(
            restored
                .compute(&PathObservationInputKey::new(key.clone()))
                .await
                .unwrap()
                .as_ref(),
            initial.get(&key),
        );
    }
}
