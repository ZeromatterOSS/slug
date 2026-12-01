use std::path::PathBuf;

use slug_workspace_v2::AnchoredResolvedPathObservationKey;
use slug_workspace_v2::MaterializationPathAnchor;
use slug_workspace_v2::NeedPathObservations;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathLstat;
use slug_workspace_v2::PathObservationEpochKey;
use slug_workspace_v2::PathObservationInstanceId;
use slug_workspace_v2::PathObservationKey;
use slug_workspace_v2::PathOperationResult;
use slug_workspace_v2::PathOutcome;

use super::*;

fn demand(path: &str, operation: PathObservationOperation) -> PathObservationDemand {
    PathObservationDemand::new(
        PathObservationNamespace::Materialization(PathObservationInstanceId::new(1)),
        NormalizedAbsolutePath::new(path).unwrap(),
        operation,
    )
}

fn route(path: &str) -> AnchoredResolvedPathObservationKey {
    let root = demand("/repo", PathObservationOperation::Lstat);
    AnchoredResolvedPathObservationKey::new(
        MaterializationPathAnchor::new(root.namespace(), root.path().clone()).unwrap(),
        path,
    )
    .unwrap()
}

fn stat(kind: PathNodeKind) -> PathObservationResult {
    PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
        kind, 3, 0, 0, 1, 0o755,
    )))
}

#[tokio::test]
async fn coalesced_link_and_read_replay_individual_dice_facts() {
    use PathNodeKind::Directory;
    use PathNodeKind::RegularFile;
    use PathNodeKind::Symlink;
    use PathObservationOperation::FileBytes;
    use PathObservationOperation::Lstat;
    use PathObservationOperation::ReadLink;

    let key = route("/repo/link");
    let dice = dice::Dice::builder().build(dice::DetectCycles::Enabled);
    let mut updater = dice.updater();
    updater
        .changed_to([(PathObservationEpochKey, PathObservationEpoch::empty())])
        .unwrap();
    let mut tx = updater.commit().await;
    let PathOutcome::Need(resolution) = tx.compute(&key).await.unwrap() else {
        panic!("a fresh route needs its root")
    };
    let root = demand("/repo", Lstat);
    assert_eq!(resolution.demands(), &[root.clone()]);
    let need = key.prepare_file_read(resolution);
    let request = need.anchored_file_read().unwrap();
    let base = PathObservationEpoch::new([(root, stat(Directory))]).unwrap();
    let file = demand("/repo/actual", FileBytes);
    let bytes = Arc::new(PathObservationResult::FileBytes(
        PathOperationResult::Present(Arc::from(&b"abc"[..])),
    ));
    let mut script = [
        (demand("/repo/link", Lstat), Arc::new(stat(Symlink))),
        (
            demand("/repo/link", ReadLink),
            Arc::new(PathObservationResult::ReadLink(
                PathOperationResult::Present(Arc::new(PathBuf::from("actual"))),
            )),
        ),
        (demand("/repo/actual", Lstat), Arc::new(stat(RegularFile))),
        (file.clone(), bytes.clone()),
    ]
    .into_iter();
    let extra = continue_read(
        request,
        &PathObservationEpoch::empty(),
        &base,
        |next| {
            let (expected, result) = script.next().expect("exact continuation");
            assert_eq!(next, &expected);
            Ok(result)
        },
        || Ok(()),
    )
    .unwrap();
    assert!(script.next().is_none());
    let extra = PathObservationEpoch::from_shared(extra).unwrap();
    let facts = base.try_union(&extra).unwrap();
    let mut updater = tx.into_updater();
    updater
        .changed_to([(PathObservationEpochKey, facts.clone())])
        .unwrap();
    let mut tx = updater.commit().await;
    let PathOutcome::Complete(Ok(resolved)) = tx.compute(&key).await.unwrap() else {
        panic!("all exact route facts arrived together")
    };
    assert_eq!(resolved.result().as_ref().unwrap().real_path(), file.path());
    assert_eq!(resolved.observations().observations().len(), 4);
    let PathOutcome::Complete(observed) = tx.compute(&PathObservationKey::new(file)).await.unwrap()
    else {
        panic!("terminal FileBytes is already available")
    };
    assert_eq!(observed, bytes);
}

#[test]
fn missing_target_and_unreached_frontier_do_not_read_content() {
    use PathObservationOperation::Lstat;
    let key = route("/repo/absent");
    let root = demand("/repo", Lstat);
    let file = demand("/repo/absent", Lstat);
    let pending = key.prepare_file_read(NeedPathObservations::singleton(root.clone()));
    let base = PathObservationEpoch::new([(root, stat(PathNodeKind::Directory))]).unwrap();
    let collected = continue_read(
        pending.anchored_file_read().unwrap(),
        &PathObservationEpoch::empty(),
        &base,
        |next| {
            assert_eq!(next, &file);
            Ok(Arc::new(PathObservationResult::Lstat(
                PathOperationResult::Missing,
            )))
        },
        || Ok(()),
    )
    .unwrap();
    assert_eq!(collected.len(), 1);
    let unrelated = key.prepare_file_read(NeedPathObservations::singleton(demand(
        "/repo/mismatch",
        Lstat,
    )));
    assert!(
        continue_read(
            unrelated.anchored_file_read().unwrap(),
            &PathObservationEpoch::empty(),
            &base,
            |_| panic!("the exact supplied frontier must be reached first"),
            || Ok(()),
        )
        .unwrap()
        .is_empty()
    );
    let foreign = key.prepare_file_read(NeedPathObservations::singleton(demand("/foreign", Lstat)));
    assert!(foreign.anchored_file_read().is_none());
}

#[test]
fn foreign_namespace_does_not_create_a_continuation_and_union_preserves_live_frontier() {
    use PathObservationOperation::Lstat;
    let root = demand("/repo", Lstat);
    let foreign = PathObservationDemand::new(
        PathObservationNamespace::Materialization(PathObservationInstanceId::new(2)),
        root.path().clone(),
        Lstat,
    );
    let key = route("/repo/leaf");
    let plain = key.prepare_file_read(NeedPathObservations::singleton(foreign.clone()));
    assert!(plain.anchored_file_read().is_none());
    let file = key.prepare_file_read(NeedPathObservations::singleton(root.clone()));
    assert!(plain.union(&file).anchored_file_read().is_none());
    let merged = file.union(&plain);
    assert_eq!(merged.demands().len(), 2);
    assert!(merged.demands().contains(&foreign));
    assert_eq!(merged.anchored_file_read().unwrap().first_missing(), &root);
}
