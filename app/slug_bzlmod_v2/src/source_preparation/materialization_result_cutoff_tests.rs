//! Pure selection/cutoff tests over the actual result key and validated epochs.
//! These metadata fixtures mint no native root, receipt or materialization IO.
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use dice::DetectCycles;
use dice::Dice;
use dice::DiceEvent;
use dice::DiceEventListener;
use dice::DiceTransaction;
use dice::UserComputationData;

use super::*;

#[derive(Default, Allocative)]
struct ResultComputes {
    #[allocative(skip)]
    count: AtomicUsize,
    #[allocative(skip)]
    checks: AtomicUsize,
}
impl DiceEventListener for ResultComputes {
    fn event(&self, event: DiceEvent) {
        match event {
            DiceEvent::ComputeStarted {
                key_type: "RepositoryMaterializationResultKey",
            } => {
                self.count.fetch_add(1, Ordering::Relaxed);
            }
            DiceEvent::CheckDepsStarted {
                key_type: "RepositoryMaterializationResultKey",
            } => {
                self.checks.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
    }
}
fn workspace() -> NormalizedAbsolutePath {
    NormalizedAbsolutePath::new("/result-cutoff").unwrap()
}
fn request(name: &str) -> Arc<RepositoryMaterializationRequest> {
    Arc::new(RepositoryMaterializationRequest {
        id: RepositoryMaterializationRequestId {
            workspace: workspace(),
            canonical_repo: CanonicalRepoName::new(name).unwrap(),
        },
        repo_spec: crate::RepoSpec {
            rule_id: crate::RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/build_defs/repo:local.bzl")
                    .unwrap(),
                rule_name: "local_repository".into(),
            },
            attributes: Arc::default(),
        },
        kind: RepositoryMaterializationKind::Local {
            logical_root: NormalizedAbsolutePath::new(format!("/result-cutoff/{name}")).unwrap(),
        },
    })
}
fn local(request: Arc<RepositoryMaterializationRequest>) -> RepositoryMaterializationEpochEntry {
    RepositoryMaterializationEpochEntry {
        request,
        result: RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Local),
    }
}
fn epoch(
    entries: impl IntoIterator<Item = RepositoryMaterializationEpochEntry>,
) -> RepositoryMaterializationResultEpoch {
    RepositoryMaterializationResultEpoch::new(workspace(), entries).unwrap()
}
async fn fixture() -> (DiceTransaction, Arc<ResultComputes>) {
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let counter = Arc::new(ResultComputes::default());
    let tx = dice
        .updater_with_data(UserComputationData {
            tracker: counter.clone(),
            ..Default::default()
        })
        .commit()
        .await;
    (tx, counter)
}
async fn publish(
    tx: DiceTransaction,
    value: RepositoryMaterializationResultEpoch,
) -> DiceTransaction {
    publish_with_mode(tx, value, None).await
}

async fn publish_with_mode(
    tx: DiceTransaction,
    value: RepositoryMaterializationResultEpoch,
    staged: Option<&mut SmallSet<CanonicalRepoName>>,
) -> DiceTransaction {
    let mut updater = tx.into_updater();
    if let Some(staged) = staged {
        value.inject_active_inputs(&mut updater, staged).unwrap();
    }
    updater
        .changed_to([(
            RepositoryMaterializationResultEpochKey {
                workspace: workspace(),
            },
            value,
        )])
        .unwrap();
    updater.commit().await
}
type Outcome = <RepositoryMaterializationResultKey as Key>::Value;
async fn query(
    tx: &mut DiceTransaction,
    request: &Arc<RepositoryMaterializationRequest>,
) -> Outcome {
    tx.compute(&RepositoryMaterializationResultKey {
        request: request.clone(),
    })
    .await
    .unwrap()
}
fn need(value: &Outcome, expected: &Arc<RepositoryMaterializationRequest>) {
    let SourcePreparationOutcome::Need(needs) = value else {
        panic!("expected scheduling Need")
    };
    assert_eq!(
        needs.repository_materializations().get(&expected.id),
        Some(expected)
    );
    assert!(
        !RepositoryMaterializationResultKey::validity(value),
        "Need remains non-cacheable"
    );
}

#[tokio::test]
async fn completed_result_a_stays_cached_across_unrelated_b_and_retained_publication() {
    unrelated_updates(false).await;
    unrelated_updates(true).await;
}

async fn unrelated_updates(scoped: bool) {
    let mut staged = scoped.then(SmallSet::new);
    let (tx, counter) = fixture().await;
    let a = request("a+");
    let b = request("b+");
    let mut tx = publish_with_mode(tx, epoch([local(a.clone())]), staged.as_mut()).await;
    let first = query(&mut tx, &a).await;
    assert!(matches!(&first, SourcePreparationOutcome::Complete(result) if result.is_ok()));
    let initial = counter.count.load(Ordering::Relaxed);
    assert_eq!(initial, 1);
    for entries in [
        vec![local(a.clone()), local(b.clone())],
        vec![
            local(a.clone()),
            RepositoryMaterializationEpochEntry {
                request: b.clone(),
                result: RepositoryMaterializationResult::SpecError("unrelated failure".into()),
            },
        ],
        vec![local(a.clone())],
    ] {
        tx = publish_with_mode(tx, epoch(entries), staged.as_mut()).await;
        let checks = counter.checks.load(Ordering::Relaxed);
        assert!(RepositoryMaterializationResultKey::equality(
            &first,
            &query(&mut tx, &a).await
        ));
        assert_eq!(
            counter.count.load(Ordering::Relaxed),
            initial,
            "unrelated B must not recompute completed A"
        );
        assert_eq!(counter.checks.load(Ordering::Relaxed) == checks, scoped);
    }
    let mut generated = (*request("retained+")).clone();
    generated.kind = RepositoryMaterializationKind::GeneratedFileEffects(
        crate::GeneratedRepositoryFileEffectPlan::build([(
            "out".into(),
            Arc::<[u8]>::from(&b"retained"[..]),
            false,
        )])
        .unwrap(),
    );
    let old = epoch([RepositoryMaterializationEpochEntry {
        request: Arc::new(generated),
        result: RepositoryMaterializationResult::Success(
            RepositoryMaterializationSuccess::Immutable {
                source_identity: "retained identity".into(),
                generation_root: PathBuf::from("/retained-output"),
                observation_instance: PathObservationInstanceId::new(91),
                path_policy: RepositoryMaterializationPathPolicy::LegacyUnbounded,
            },
        ),
    }]);
    let with_inventory = epoch([local(a.clone())])
        .retaining_generated_outputs(Some(&old), 4)
        .unwrap();
    let old_entry = old
        .entry_for_repository(&CanonicalRepoName::new("retained+").unwrap())
        .unwrap();
    let retired = old_entry.request.clone();
    let retained = with_inventory
        .borrowed_retained_generated(&workspace(), 4)
        .unwrap();
    assert_eq!(retained.len(), 1);
    assert!(std::ptr::eq(retained[0].as_ref().as_ref(), old_entry));
    tx = publish_with_mode(tx, with_inventory, staged.as_mut()).await;
    let checks = counter.checks.load(Ordering::Relaxed);
    assert!(RepositoryMaterializationResultKey::equality(
        &first,
        &query(&mut tx, &a).await
    ));
    assert_eq!(
        counter.count.load(Ordering::Relaxed),
        initial,
        "retained inventory is not A's current result"
    );
    assert_eq!(counter.checks.load(Ordering::Relaxed) == checks, scoped);
    need(&query(&mut tx, &retired).await, &retired);
}

#[tokio::test]
async fn result_selection_absence_foreign_workspace_and_full_request_conflict_preserve_need() {
    let (mut tx, _) = fixture().await;
    let a = request("a+");
    need(&query(&mut tx, &a).await, &a); // Missing injected epoch.
    tx = publish(tx, epoch([])).await;
    need(&query(&mut tx, &a).await, &a);
    let foreign = NormalizedAbsolutePath::new("/foreign-result-cutoff").unwrap();
    tx = publish(
        tx,
        RepositoryMaterializationResultEpoch::new(foreign, []).unwrap(),
    )
    .await;
    need(&query(&mut tx, &a).await, &a);
    tx = publish(tx, epoch([local(a.clone())])).await;
    assert!(
        matches!(query(&mut tx, &a).await, SourcePreparationOutcome::Complete(result) if result.is_ok())
    );
    tx = publish(tx, epoch([])).await;
    need(&query(&mut tx, &a).await, &a);
    for change_spec in [false, true] {
        let mut other = (*a).clone();
        if change_spec {
            other.repo_spec.rule_id.rule_name = "different_repository".into();
        } else {
            other.kind = RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new("/other-input").unwrap(),
            };
        }
        tx = publish(tx, epoch([local(Arc::new(other))])).await;
        need(&query(&mut tx, &a).await, &a);
    }
    tx = publish(tx, epoch([local(a.clone())])).await;
    assert!(
        matches!(query(&mut tx, &a).await, SourcePreparationOutcome::Complete(result) if result.is_ok())
    );
}

#[tokio::test]
async fn scoped_absence_and_conflict_shadow_the_legacy_result_and_keep_old_revisions() {
    let (tx, _) = fixture().await;
    let a = request("a+");
    let legacy = epoch([local(a.clone())]);
    let mut tx = publish(tx, legacy.clone()).await;
    let earlier = query(&mut tx, &a).await;
    assert!(matches!(&earlier, SourcePreparationOutcome::Complete(result) if result.is_ok()));

    let mut staged = SmallSet::new();
    let mut historical = tx.clone();
    // Leave the legacy A installed throughout. Scoped absence and a different
    // full request in A's slot must never fall back to the old result.
    let mut update = tx.into_updater();
    epoch([])
        .inject_active_inputs(&mut update, &mut staged)
        .unwrap();
    let mut tx = update.commit().await;
    need(&query(&mut tx, &a).await, &a);
    for change_spec in [false, true] {
        let mut changed = a.as_ref().clone();
        if change_spec {
            changed.repo_spec.rule_id.rule_name = "other".into();
        } else {
            changed.kind = RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new("/other").unwrap(),
            };
        }
        let mut update = tx.into_updater();
        epoch([local(Arc::new(changed))])
            .inject_active_inputs(&mut update, &mut staged)
            .unwrap();
        tx = update.commit().await;
        need(&query(&mut tx, &a).await, &a);
    }
    let mut update = tx.into_updater();
    legacy
        .inject_active_inputs(&mut update, &mut staged)
        .unwrap();
    let mut active = update.commit().await;
    let injected = active
        .compute(
            &super::materialization_inputs::RepositoryMaterializationResultInputKey(a.id.clone()),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(std::ptr::eq(
        &injected.value,
        legacy.entry_for_repository(&a.id.canonical_repo).unwrap(),
    ));
    assert!(RepositoryMaterializationResultKey::equality(
        &earlier,
        &query(&mut active, &a).await
    ));
    let mut update = active.clone().into_updater();
    epoch([])
        .inject_active_inputs(&mut update, &mut staged)
        .unwrap();
    let mut current = update.commit().await;
    need(&query(&mut current, &a).await, &a);
    assert!(RepositoryMaterializationResultKey::equality(
        &earlier,
        &query(&mut active, &a).await
    ));
    assert!(RepositoryMaterializationResultKey::equality(
        &earlier,
        &query(&mut historical, &a).await
    ));
}

#[tokio::test]
async fn scoped_slot_delta_tracks_changed_and_discarded_rows_for_recovery() {
    use super::materialization_inputs::RepositoryMaterializationResultInputKey;

    let (tx, _) = fixture().await;
    let removed = request("a+");
    let unchanged = request("b+");
    let added = request("c+");
    let discarded = request("d+");
    let replaced = request("e+");
    let initial = epoch([
        local(removed.clone()),
        local(unchanged.clone()),
        local(replaced.clone()),
    ]);
    let desired = epoch([
        local(unchanged.clone()),
        local(added.clone()),
        RepositoryMaterializationEpochEntry {
            request: replaced.clone(),
            result: RepositoryMaterializationResult::SpecError("changed result".into()),
        },
    ]);
    let mut staged = SmallSet::new();
    let mut historical = publish_with_mode(tx, initial.clone(), Some(&mut staged)).await;

    let mut abandoned = historical.clone().into_updater();
    epoch([local(discarded.clone())])
        .inject_active_input_delta(&mut abandoned, &mut staged, &initial)
        .unwrap();
    drop(abandoned);
    assert!(staged.contains(&discarded.id.canonical_repo));

    let mut update = historical.clone().into_updater();
    desired
        .inject_active_input_delta(&mut update, &mut staged, &initial)
        .unwrap();
    // The structurally equal B was built in a different epoch. Registering
    // its slot succeeds only if the delta skipped it.
    let key = RepositoryMaterializationResultInputKey(unchanged.id.clone());
    update
        .changed_to([(
            key,
            Ok(Some(MaterializationOwner::unmetered(local(unchanged.clone())))),
        )])
        .unwrap();
    let mut current = update.commit().await;
    assert!(matches!(
        query(&mut current, &added).await,
        SourcePreparationOutcome::Complete(result) if result.is_ok()
    ));
    assert!(matches!(
        query(&mut current, &replaced).await,
        SourcePreparationOutcome::Complete(result) if result.is_err()
    ));
    need(&query(&mut current, &removed).await, &removed);
    need(&query(&mut current, &discarded).await, &discarded);
    // These are first reads in the historical transaction. Live worker
    // results from before the removal or replacement cannot satisfy them.
    for request in [&removed, &replaced] {
        let slot = historical
            .compute(&RepositoryMaterializationResultInputKey(request.id.clone()))
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(std::ptr::eq(
            &slot.value,
            initial
                .entry_for_repository(&request.id.canonical_repo)
                .unwrap(),
        ));
        assert!(matches!(
            query(&mut historical, request).await,
            SourcePreparationOutcome::Complete(result) if result.is_ok()
        ));
    }
    need(&query(&mut historical, &added).await, &added);

    let mut restore = current.into_updater();
    initial
        .inject_active_inputs(&mut restore, &mut staged)
        .unwrap();
    let mut restored = restore.commit().await;
    assert!(matches!(
        query(&mut restored, &removed).await,
        SourcePreparationOutcome::Complete(result) if result.is_ok()
    ));
    assert!(matches!(
        query(&mut restored, &replaced).await,
        SourcePreparationOutcome::Complete(result) if result.is_ok()
    ));
    need(&query(&mut restored, &added).await, &added);
}

#[tokio::test]
async fn selected_immutable_result_fields_and_error_changes_invalidate() {
    let (tx, counter) = fixture().await;
    let mut a = (*request("archive+")).clone();
    a.kind = RepositoryMaterializationKind::Immutable;
    let a = Arc::new(a);
    let result =
        |identity: &str, root: &str, instance, path_policy| RepositoryMaterializationEpochEntry {
            request: a.clone(),
            result: RepositoryMaterializationResult::Success(
                RepositoryMaterializationSuccess::Immutable {
                    source_identity: identity.into(),
                    generation_root: root.into(),
                    observation_instance: PathObservationInstanceId::new(instance),
                    path_policy,
                },
            ),
        };
    let mut tx = publish(
        tx,
        epoch([result(
            "a",
            "/archive-a",
            11,
            RepositoryMaterializationPathPolicy::LegacyUnbounded,
        )]),
    )
    .await;
    let mut prior = query(&mut tx, &a).await;
    for entry in [
        result(
            "b",
            "/archive-a",
            11,
            RepositoryMaterializationPathPolicy::LegacyUnbounded,
        ),
        result(
            "b",
            "/archive-b",
            11,
            RepositoryMaterializationPathPolicy::LegacyUnbounded,
        ),
        result(
            "b",
            "/archive-b",
            12,
            RepositoryMaterializationPathPolicy::LegacyUnbounded,
        ),
        result(
            "b",
            "/archive-b",
            12,
            RepositoryMaterializationPathPolicy::GenerationRoot,
        ),
        RepositoryMaterializationEpochEntry {
            request: a.clone(),
            result: RepositoryMaterializationResult::SpecError("selected failure".into()),
        },
    ] {
        let before = counter.count.load(Ordering::Relaxed);
        tx = publish(tx, epoch([entry])).await;
        let next = query(&mut tx, &a).await;
        assert_eq!(counter.count.load(Ordering::Relaxed), before + 1);
        assert!(!RepositoryMaterializationResultKey::equality(&prior, &next));
        assert!(RepositoryMaterializationResultKey::validity(&next));
        prior = next;
    }
}

#[tokio::test]
async fn selected_transport_and_materialization_errors_keep_generation_retry_dependency() {
    for transport in [true, false] {
        let a = request("a+");
        let generation = RepositoryMaterializationGeneration(7);
        let result = if transport {
            RepositoryMaterializationResult::TransportError {
                generation,
                message: "transport failed".into(),
            }
        } else {
            RepositoryMaterializationResult::MaterializationError {
                generation,
                message: "materialization failed".into(),
            }
        };
        let selected = epoch([RepositoryMaterializationEpochEntry {
            request: a.clone(),
            result,
        }]);
        let (missing, _) = fixture().await;
        let mut missing = publish(missing, selected.clone()).await;
        assert!(
            matches!(query(&mut missing, &a).await, SourcePreparationOutcome::Complete(result)
            if matches!(result.as_ref(), Err(RepositoryMaterializationError::MissingGeneration(_))))
        );
        drop(missing);

        // A failed lookup of an uninjected key does not establish the same
        // dependency as a successful injected read. Exercise retry on a fresh
        // fixture with generation 7 installed before its first result query.
        let (tx, _) = fixture().await;
        let mut tx = publish(tx, selected).await;
        for current in [7, 8, 7] {
            let mut update = tx.into_updater();
            update
                .changed_to([(
                    RepositoryMaterializationGenerationKey {
                        workspace: workspace().as_path().to_owned(),
                    },
                    RepositoryMaterializationGeneration(current),
                )])
                .unwrap();
            tx = update.commit().await;
            let value = query(&mut tx, &a).await;
            if current != 7 {
                need(&value, &a);
            } else {
                let SourcePreparationOutcome::Complete(result) = value else {
                    panic!("matching generation must return selected error")
                };
                assert!(matches!(
                    (transport, result.as_ref()),
                    (true, Err(RepositoryMaterializationError::Transport(_)))
                        | (
                            false,
                            Err(RepositoryMaterializationError::Materialization(_))
                        )
                ));
            }
        }
    }
}
