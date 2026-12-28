use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use async_trait::async_trait;
use dice::DetectCycles;
use dice::Dice;
use dice::DiceComputations;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use slug_identity_v2::CanonicalLabel;
use starlark_map::small_map::SmallMap;

use super::*;

fn workspace() -> NormalizedAbsolutePath {
    NormalizedAbsolutePath::new("/workspace").unwrap()
}
fn limits() -> RepositoryWorkspaceRetentionLimits {
    RepositoryWorkspaceRetentionLimits::new(128, 16 * 1024 * 1024, 1024 * 1024 * 1024).unwrap()
}
fn epoch(lease: u64) -> RepositoryWorkspaceEpoch {
    RepositoryWorkspaceEpoch::fresh(workspace(), lease, limits()).unwrap()
}
fn reservation(id: u64, lease: u64) -> Arc<RepositoryWorkspaceReservation> {
    Arc::new(
        RepositoryWorkspaceReservation::new(
            workspace(),
            Arc::new(HostSelectedExtensionOwner::testing("owner")),
            CanonicalRepoName::new(format!("owner+repo{id}")).unwrap(),
            id as usize,
            Arc::new(RepoSpec {
                rule_id: crate::RepoRuleId {
                    bzl_file: CanonicalLabel::parse("@@//:repo.bzl").unwrap(),
                    rule_name: "repo".into(),
                },
                attributes: Arc::new(SmallMap::new()),
            }),
            NormalizedAbsolutePath::new(format!("/logical/repo{id}")).unwrap(),
            PathObservationInstanceId::new(id),
            lease,
            limits(),
        )
        .unwrap(),
    )
}
fn demand(
    reservation: &RepositoryWorkspaceReservation,
) -> Arc<RepositoryWorkspaceReservationDemand> {
    Arc::new(
        RepositoryWorkspaceReservationDemand::new(
            Arc::new(
                crate::source_preparation::RepositoryWorkspaceStableKey::new(
                    reservation.workspace().clone(),
                    reservation.owner().clone(),
                    reservation.repository().clone(),
                    reservation.ordinal(),
                )
                .unwrap(),
            ),
            reservation.expected_repo_spec().clone(),
        )
        .unwrap(),
    )
}
fn append(
    epoch: &RepositoryWorkspaceEpoch,
    reservation: &RepositoryWorkspaceReservation,
) -> RepositoryWorkspaceEpoch {
    let transcript = demand(reservation).find_in(epoch).unwrap().unwrap();
    epoch
        .complete(
            epoch
                .request_at(
                    reservation,
                    transcript.records().len(),
                    RepositoryWorkspaceOperation::Exists("".into()),
                )
                .unwrap(),
            RepositoryWorkspaceResult::Exists(true),
            RepositoryWorkspaceMode::Archive,
            vec![
                RepositoryWorkspaceEntry::new("".into(), 0o755, RepositoryWorkspaceNode::Directory)
                    .unwrap(),
            ],
        )
        .unwrap()
}

#[derive(Clone, Debug, Allocative)]
struct Consumer {
    projection: RepositoryWorkspaceTranscriptProjection,
    scoped: bool,
    #[allocative(skip)]
    counter: Arc<AtomicUsize>,
}
impl PartialEq for Consumer {
    fn eq(&self, other: &Self) -> bool {
        self.scoped == other.scoped
            && self.projection == other.projection
            && Arc::ptr_eq(&self.counter, &other.counter)
    }
}
impl Eq for Consumer {}
impl Hash for Consumer {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.projection.hash(state);
        self.scoped.hash(state);
        Arc::as_ptr(&self.counter).hash(state);
    }
}
impl fmt::Display for Consumer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "consumer:{}", self.projection)
    }
}
#[async_trait]
impl Key for Consumer {
    type Value = Result<Arc<RepositoryWorkspaceTranscriptObservation>, RepositoryWorkspaceError>;
    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        self.counter.fetch_add(1, Ordering::Relaxed);
        if self.scoped {
            return RepositoryWorkspaceContextInputKey::new(workspace())
                .observe_transcript(ctx, &self.projection.demand)
                .await
                .map_err(|error| error.downcast().expect("typed workspace refusal"));
        }
        let opaque = ctx
            .compute_opaque(&RepositoryWorkspaceEpochKey::new(workspace()))
            .await
            .unwrap();
        ctx.projection(&opaque, &self.projection).unwrap()
    }
    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        a == b
    }
    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

#[tokio::test]
async fn opaque_transcript_cutoff_preserves_presence_own_append_and_freshness() {
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let a = reservation(1, 7);
    let b = reservation(2, 7);
    let counter = Arc::new(AtomicUsize::new(0));
    let key = Consumer {
        projection: RepositoryWorkspaceTranscriptProjection::new(demand(&a)),
        scoped: false,
        counter: counter.clone(),
    };
    let base_key = RepositoryWorkspaceEpochKey::new(workspace());
    let uninitialized = dice.updater().commit().await;
    assert!(
        uninitialized.compute_opaque(&base_key).await.is_err(),
        "missing injection must not become active absence"
    );
    drop(uninitialized);
    let mut current = epoch(7);
    let mut update = dice.updater();
    update
        .changed_to([(base_key.clone(), current.clone())])
        .unwrap();
    let mut tx = update.commit().await;
    let absent = tx.compute(&key).await.unwrap().unwrap();
    assert!(absent.transcript().is_none());
    assert_eq!(counter.load(Ordering::Relaxed), 1);
    drop(tx);

    current = current.reserve(a.clone(), 0o755).unwrap();
    current = append(&current, &a);
    let mut update = dice.updater();
    update
        .changed_to([(base_key.clone(), current.clone())])
        .unwrap();
    let mut tx = update.commit().await;
    let present = tx.compute(&key).await.unwrap().unwrap();
    assert_eq!(present.transcript().unwrap().records().len(), 1);
    assert_eq!(counter.load(Ordering::Relaxed), 2);
    drop(tx);

    current = current.reserve(b.clone(), 0o755).unwrap();
    current = append(&current, &b);
    let mut update = dice.updater();
    update
        .changed_to([(base_key.clone(), current.clone())])
        .unwrap();
    let mut tx = update.commit().await;
    assert_eq!(tx.compute(&key).await.unwrap().unwrap(), present);
    assert_eq!(
        counter.load(Ordering::Relaxed),
        2,
        "unrelated B must not activate the consumer"
    );
    drop(tx);

    current = append(&current, &a);
    let mut update = dice.updater();
    update.changed_to([(base_key.clone(), current)]).unwrap();
    let mut tx = update.commit().await;
    assert_eq!(
        tx.compute(&key)
            .await
            .unwrap()
            .unwrap()
            .transcript()
            .unwrap()
            .records()
            .len(),
        2
    );
    assert_eq!(counter.load(Ordering::Relaxed), 3);
    drop(tx);
    let mut update = dice.updater();
    update.changed_to([(base_key.clone(), epoch(8))]).unwrap();
    let mut tx = update.commit().await;
    let fresh = tx.compute(&key).await.unwrap().unwrap();
    assert_eq!(fresh.context().lease(), 8);
    assert!(fresh.transcript().is_none());
    assert_ne!(fresh, absent);
    assert_eq!(counter.load(Ordering::Relaxed), 4);
    drop(tx);
    let mut update = dice.updater();
    update
        .changed_to([(base_key, RepositoryWorkspaceEpoch::revoked())])
        .unwrap();
    let mut tx = update.commit().await;
    assert_eq!(
        tx.compute(&key).await.unwrap(),
        Err(RepositoryWorkspaceError::Revoked)
    );
}

#[tokio::test]
async fn scoped_workspace_first_reads_survive_revocation() {
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let reservation = reservation(1, 7);
    let active = append(
        &epoch(7).reserve(reservation.clone(), 0o755).unwrap(),
        &reservation,
    );
    let context_key = RepositoryWorkspaceContextInputKey::new(workspace());
    let slot = RepositoryWorkspaceTranscriptInputKey::from_reservation(&reservation).unwrap();
    let epoch_key = RepositoryWorkspaceEpochKey::new(workspace());
    let mut update = dice.updater();
    context_key
        .clone()
        .stage(
            &mut update,
            RepositoryWorkspaceContextInput::Scoped(RepositoryWorkspaceContext::from_epoch(
                &active,
                &workspace(),
            )),
        )
        .unwrap();
    RepositoryWorkspaceTranscriptInputKey::stage(
        &mut update,
        [(slot.clone(), Some(active.transcripts().unwrap()[0].clone()))],
    )
    .unwrap();
    update.changed_to([(epoch_key.clone(), active)]).unwrap();
    let mut historical = update.commit().await;

    let mut update = dice.updater();
    context_key
        .clone()
        .stage(
            &mut update,
            RepositoryWorkspaceContextInput::Scoped(Err(RepositoryWorkspaceError::Revoked)),
        )
        .unwrap();
    RepositoryWorkspaceTranscriptInputKey::stage(&mut update, [(slot.clone(), None)]).unwrap();
    update
        .changed_to([(epoch_key, RepositoryWorkspaceEpoch::revoked())])
        .unwrap();
    let mut latest = update.commit().await;
    assert!(latest.compute(&slot).await.unwrap().unwrap().is_none());
    assert_eq!(
        context_key
            .observe(&mut latest)
            .await
            .err()
            .unwrap()
            .downcast_ref(),
        Some(&RepositoryWorkspaceError::Revoked)
    );
    let transcript = historical
        .compute(&slot)
        .await
        .unwrap()
        .unwrap()
        .expect("held transcript")
        .transcript;
    assert_eq!(transcript.records().len(), 1);
    let historical_context = context_key.observe(&mut historical).await.unwrap();
    assert!(matches!(
        historical_context,
        RepositoryWorkspaceContextObservation::Scoped(_)
    ));
    let observed = historical_context
        .transcript(&mut historical, &demand(&reservation))
        .await
        .unwrap();
    assert_eq!(observed.context().lease(), 7);
    assert_eq!(observed.transcript(), Some(&transcript));
}

#[test]
fn observation_factories_reject_foreign_spec_and_keep_full_context_identity() {
    let a = reservation(1, 7);
    let current = epoch(7).reserve(a.clone(), 0o755).unwrap();
    let context = RepositoryWorkspaceContext::from_epoch(&current, &workspace()).unwrap();
    assert_eq!(context.limits(), limits());
    assert_eq!(
        RepositoryWorkspaceContext::from_epoch(
            &current,
            &NormalizedAbsolutePath::new("/foreign").unwrap()
        ),
        Err(RepositoryWorkspaceError::ForeignReservation)
    );
    let mut spec = a.expected_repo_spec().as_ref().clone();
    spec.rule_id.rule_name = "SECRET_SPEC_NOT_DEBUG".into();
    let bad = Arc::new(
        RepositoryWorkspaceReservationDemand::new(demand(&a).key().clone(), Arc::new(spec))
            .unwrap(),
    );
    assert_eq!(
        RepositoryWorkspaceTranscriptObservation::from_epoch(&current, &bad),
        Err(RepositoryWorkspaceError::ForeignReservation)
    );
    let transcript = current.transcripts().unwrap()[0].clone();
    for (context, demand) in [
        (context.clone(), bad.clone()),
        (
            RepositoryWorkspaceContext::from_epoch(&epoch(8), &workspace()).unwrap(),
            demand(&a),
        ),
        (context.clone(), demand(&reservation(2, 7))),
    ] {
        assert_eq!(
            RepositoryWorkspaceTranscriptObservation::from_input(
                context,
                &demand,
                Some(RepositoryWorkspaceTranscriptInput::current(
                    transcript.clone()
                ))
            ),
            Err(RepositoryWorkspaceError::ForeignReservation)
        );
    }
    let changed = RepositoryWorkspaceTranscriptProjection::new(bad);
    assert!(!format!("{changed:?}").contains("SECRET_SPEC_NOT_DEBUG"));
    assert_ne!(
        RepositoryWorkspaceTranscriptProjection::new(demand(&a)),
        changed
    );
    let different_limits = RepositoryWorkspaceRetentionLimits::new(
        127,
        limits().metadata_bytes(),
        limits().archive_body_bytes(),
    )
    .unwrap();
    let changed_context = RepositoryWorkspaceContext::from_epoch(
        &RepositoryWorkspaceEpoch::fresh(workspace(), 7, different_limits).unwrap(),
        &workspace(),
    )
    .unwrap();
    assert_ne!(context, changed_context);
    assert!(RepositoryWorkspaceTranscriptProjection::validity(
        &RepositoryWorkspaceTranscriptObservation::from_epoch(&epoch(7), &demand(&a))
    ));
    assert!(!RepositoryWorkspaceTranscriptProjection::validity(&Err(
        RepositoryWorkspaceError::Revoked
    )));
}

#[tokio::test]
async fn staged_archive_replay_binds_transcript_and_materialization_to_one_request() {
    use starlark_map::small_set::SmallSet;

    use crate::source_preparation::*;

    let first = reservation(1, 7);
    let mut second = reservation(2, 8).as_ref().clone();
    second.request_lease = first.request_lease();
    let second = Arc::new(second);
    let original = append(&epoch(7).reserve(first.clone(), 0o755).unwrap(), &first);
    let first_transcript = &original.transcripts().unwrap()[0];
    let successor = epoch(8).reserve(second.clone(), 0o755).unwrap();
    let realization = first_transcript.realize(1).unwrap();
    let request = Arc::new(RepositoryMaterializationRequest {
        id: RepositoryMaterializationRequestId {
            workspace: workspace(),
            canonical_repo: first.repository().clone(),
        },
        repo_spec: first.expected_repo_spec().as_ref().clone(),
        kind: RepositoryMaterializationKind::GeneralWorkspace(realization.clone()),
    });
    let result =
        RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
            source_identity: realization.source_identity().clone(),
            generation_root: first.display_root().as_path().to_path_buf(),
            observation_instance: first.instance(),
            path_policy: RepositoryMaterializationPathPolicy::GenerationRoot,
        });
    let results = RepositoryMaterializationResultEpoch::new(
        workspace(),
        [RepositoryMaterializationEpochEntry {
            request: request.clone(),
            result,
        }],
    )
    .unwrap();
    let context_key = RepositoryWorkspaceContextInputKey::new(workspace());
    let first_slot = RepositoryWorkspaceTranscriptInputKey::from_reservation(&first).unwrap();
    let second_slot = RepositoryWorkspaceTranscriptInputKey::from_reservation(&second).unwrap();
    let origin = RepositoryWorkspaceContext::from_epoch(&original, &workspace()).unwrap();
    let successor_context = RepositoryWorkspaceContext::from_stage(&successor, &origin).unwrap();
    assert!(matches!(
        RepositoryWorkspaceTranscriptInput::published_workspace(&realization, &successor_context),
        Err(RepositoryWorkspaceError::ForeignReservation)
    ));
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let mut update = dice.updater();
    context_key
        .clone()
        .stage(
            &mut update,
            RepositoryWorkspaceContextInput::Scoped(Ok(successor_context)),
        )
        .unwrap();
    RepositoryWorkspaceTranscriptInputKey::stage_inputs(
        &mut update,
        [
            (
                first_slot,
                Some(
                    RepositoryWorkspaceTranscriptInput::published_workspace(&realization, &origin)
                        .unwrap(),
                ),
            ),
            (
                second_slot,
                Some(RepositoryWorkspaceTranscriptInput::current(
                    successor.transcripts().unwrap()[0].clone(),
                )),
            ),
        ],
    )
    .unwrap();
    results
        .inject_active_inputs(&mut update, &mut SmallSet::new())
        .unwrap();
    let mut transaction = update.commit().await;
    let context = context_key.observe(&mut transaction).await.unwrap();
    for (reservation, transcript) in [
        (&first, first_transcript),
        (&second, &successor.transcripts().unwrap()[0]),
    ] {
        let observed = context
            .transcript(&mut transaction, &demand(reservation))
            .await
            .unwrap();
        assert_eq!(observed.context().lease(), 8);
        assert_eq!(observed.transcript(), Some(transcript));
    }
    let observation = RepositoryMaterializationObservation::observe(
        &mut transaction,
        context.context().clone(),
        request.clone(),
    )
    .await
    .unwrap();
    assert!(Arc::ptr_eq(&observation.entry().unwrap().request, &request));

    let changed = append(&original, &first);
    let changed = Arc::new(RepositoryMaterializationRequest {
        kind: RepositoryMaterializationKind::GeneralWorkspace(
            changed.transcripts().unwrap()[0].realize(2).unwrap(),
        ),
        ..request.as_ref().clone()
    });
    assert_eq!(
        RepositoryMaterializationObservation::observe(
            &mut transaction,
            context.context().clone(),
            changed,
        )
        .await
        .unwrap_err()
        .downcast_ref(),
        Some(&RepositoryWorkspaceError::ForeignReservation),
    );

    let published = Consumer {
        projection: RepositoryWorkspaceTranscriptProjection::new(demand(&first)),
        scoped: true,
        counter: Arc::new(AtomicUsize::new(0)),
    };
    let live = Consumer {
        projection: RepositoryWorkspaceTranscriptProjection::new(demand(&second)),
        scoped: true,
        counter: Arc::new(AtomicUsize::new(0)),
    };
    let original_publication = transaction.compute(&published).await.unwrap().unwrap();
    assert!(original_publication.is_published());
    assert_eq!(original_publication.context().lease(), 7);
    let live_observation = transaction.compute(&live).await.unwrap().unwrap();
    assert!(!live_observation.is_published());
    assert_eq!(live_observation.context().lease(), 8);

    let mut update = transaction.into_updater();
    context_key
        .clone()
        .stage(
            &mut update,
            RepositoryWorkspaceContextInput::Scoped(RepositoryWorkspaceContext::from_stage(
                &epoch(9),
                &origin,
            )),
        )
        .unwrap();
    let mut transaction = update.commit().await;
    let same_publication = transaction.compute(&published).await.unwrap().unwrap();
    assert!(Arc::ptr_eq(&same_publication, &original_publication));
    assert_eq!(published.counter.load(Ordering::Relaxed), 1);
    assert_eq!(
        transaction.compute(&live).await.unwrap(),
        Err(RepositoryWorkspaceError::ForeignReservation),
    );
    assert_eq!(live.counter.load(Ordering::Relaxed), 2);

    let mut update = transaction.into_updater();
    context_key
        .clone()
        .stage(
            &mut update,
            RepositoryWorkspaceContextInput::Scoped(RepositoryWorkspaceContext::from_epoch(
                &epoch(10),
                &workspace(),
            )),
        )
        .unwrap();
    let mut transaction = update.commit().await;
    let context = context_key.observe(&mut transaction).await.unwrap();
    assert_eq!(
        transaction.compute(&published).await.unwrap(),
        Err(RepositoryWorkspaceError::ForeignReservation),
    );
    assert_eq!(published.counter.load(Ordering::Relaxed), 2);
    assert!(matches!(
        context.transcript(&mut transaction, &demand(&first)).await,
        Err(error) if error.downcast_ref() == Some(&RepositoryWorkspaceError::ForeignReservation)
    ));
    assert_eq!(
        RepositoryMaterializationObservation::observe(
            &mut transaction,
            context.context().clone(),
            request,
        )
        .await
        .unwrap_err()
        .downcast_ref(),
        Some(&RepositoryWorkspaceError::ForeignReservation),
    );
}
