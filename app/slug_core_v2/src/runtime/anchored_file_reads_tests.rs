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
use slug_workspace_v2::ResolvedPathObservationKey;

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
    let request = need.file_read().unwrap();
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
        Path::new("/repo"),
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
        pending.file_read().unwrap(),
        Path::new("/repo"),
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
            unrelated.file_read().unwrap(),
            Path::new("/repo"),
            &PathObservationEpoch::empty(),
            &base,
            |_| panic!("the exact supplied frontier must be reached first"),
            || Ok(()),
        )
        .unwrap()
        .is_empty()
    );
    let foreign = key.prepare_file_read(NeedPathObservations::singleton(demand("/foreign", Lstat)));
    assert!(foreign.file_read().is_none());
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
    assert!(plain.file_read().is_none());
    let file = key.prepare_file_read(NeedPathObservations::singleton(root.clone()));
    assert!(plain.union(&file).file_read().is_none());
    let merged = file.union(&plain);
    assert_eq!(merged.demands().len(), 2);
    assert!(merged.demands().contains(&foreign));
    assert_eq!(merged.file_read().unwrap().first_missing(), &root);
}

#[test]
fn late_general_file_read_uses_only_the_installed_publication_window() {
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::RepositoryMaterializationEpochEntry;
    use slug_bzlmod_v2::RepositoryMaterializationPathPolicy;
    use slug_bzlmod_v2::RepositoryMaterializationRequest;
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;
    use slug_bzlmod_v2::RepositoryMaterializationResult;
    use slug_bzlmod_v2::RepositoryMaterializationSuccess;
    use slug_bzlmod_v2::RepositoryWorkspaceReservation;
    use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
    use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
    use slug_bzlmod_v2::source_preparation::general_workspace_source_identity;
    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::CanonicalRepoName;

    const LATE: u64 = ORDINARY_PUBLICATION_LIMIT as u64 + 1;
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let owner = crate::runtime::dice::physical_root_owner_for_test();
    let spec = Arc::new(RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@//:repo.bzl").unwrap(),
            rule_name: "generic".into(),
        },
        attributes: Arc::default(),
    });
    let epoch = |first| {
        RepositoryMaterializationResultEpoch::new(
            workspace.clone(),
            (first..=LATE).map(|number| {
                let canonical_repo =
                    CanonicalRepoName::new(format!("{}+r{number}", owner.unique_name().as_str()))
                        .unwrap();
                let generation_root = PathBuf::from(format!("/generations/{number}"));
                let observation_instance = PathObservationInstanceId::new(number);
                let (kind, source_identity) = if number == LATE {
                    let reservation = Arc::new(
                        RepositoryWorkspaceReservation::new(
                            workspace.clone(),
                            owner.clone(),
                            canonical_repo.clone(),
                            0,
                            spec.clone(),
                            NormalizedAbsolutePath::new(generation_root.clone()).unwrap(),
                            observation_instance,
                            1,
                            RepositoryWorkspaceRetentionLimits::new(1, 64 * 1024, 1024).unwrap(),
                        )
                        .unwrap(),
                    );
                    let realization = RepositoryWorkspaceTranscript::new(reservation, 0o755)
                        .unwrap()
                        .realize(0)
                        .unwrap();
                    let source_identity = general_workspace_source_identity(&realization);
                    (
                        RepositoryMaterializationKind::GeneralWorkspace(realization),
                        source_identity,
                    )
                } else {
                    (RepositoryMaterializationKind::Immutable, "legacy".into())
                };
                RepositoryMaterializationEpochEntry {
                    request: Arc::new(RepositoryMaterializationRequest {
                        id: RepositoryMaterializationRequestId {
                            workspace: workspace.clone(),
                            canonical_repo,
                        },
                        repo_spec: spec.as_ref().clone(),
                        kind,
                    }),
                    result: RepositoryMaterializationResult::Success(
                        RepositoryMaterializationSuccess::Immutable {
                            source_identity,
                            generation_root,
                            observation_instance,
                            path_policy: RepositoryMaterializationPathPolicy::GenerationRoot,
                        },
                    ),
                }
            }),
        )
        .unwrap()
    };
    let anchored = |number, root: &Path| {
        let namespace =
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(number));
        let root = NormalizedAbsolutePath::new(root).unwrap();
        let key = AnchoredResolvedPathObservationKey::new(
            MaterializationPathAnchor::new(namespace, root.clone()).unwrap(),
            root.as_path().join("file"),
        )
        .unwrap();
        let first = PathObservationDemand::new(namespace, root, PathObservationOperation::Lstat);
        let need = key.prepare_file_read(NeedPathObservations::singleton(first.clone()));
        let observed = PathObservationEpoch::new([(first, stat(PathNodeKind::Directory))]).unwrap();
        (need, observed)
    };
    let generation = PathBuf::from(format!("/generations/{LATE}"));
    let (need, observed) = anchored(LATE, &generation);
    let request = need.file_read().unwrap();
    let wide = epoch(1);
    let limit = NonZeroUsize::new(LATE as usize);
    assert_eq!(
        file_read_generation_root(&wide, &workspace, request, &observed, limit),
        Some(generation.as_path())
    );
    assert_eq!(
        file_read_generation_root(&wide, &workspace, request, &observed, None),
        None
    );
    assert_eq!(
        file_read_generation_root(&epoch(2), &workspace, request, &observed, None),
        Some(generation.as_path())
    );
    assert_eq!(
        file_read_generation_root(
            &wide,
            &workspace,
            request,
            &PathObservationEpoch::empty(),
            limit
        ),
        None
    );

    for (instance, root) in [
        (LATE + 1, generation.as_path()),
        (LATE, Path::new("/generations/stale")),
        (1, Path::new("/generations/1")),
    ] {
        let (foreign, observed) = anchored(instance, root);
        assert_eq!(
            file_read_generation_root(
                &wide,
                &workspace,
                foreign.file_read().unwrap(),
                &observed,
                limit
            ),
            None
        );
    }
}

#[tokio::test]
async fn materialized_file_read_keeps_each_dice_fact_and_stops_at_generation_boundary() {
    use PathNodeKind::Directory;
    use PathNodeKind::RegularFile;
    use PathNodeKind::Symlink;
    use PathObservationOperation::FileBytes;
    use PathObservationOperation::Lstat;
    use PathObservationOperation::ReadLink;

    let leaf = demand("/repo/dir/file", Lstat);
    let checked = ResolvedPathObservationKey::new(leaf.namespace(), leaf.path().clone());
    let prior = PathObservationEpoch::new([
        (demand("/", Lstat), stat(Directory)),
        (demand("/repo", Lstat), stat(Directory)),
    ])
    .unwrap();
    let dice = dice::Dice::builder().build(dice::DetectCycles::Enabled);
    let mut updater = dice.updater();
    updater
        .changed_to([(PathObservationEpochKey, prior.clone())])
        .unwrap();
    let mut tx = updater.commit().await;
    let PathOutcome::Need(missing) = tx.compute(&checked).await.unwrap() else {
        panic!("the unanchored route needs its package directory");
    };
    let directory = demand("/repo/dir", Lstat);
    assert_eq!(missing.demands(), std::slice::from_ref(&directory));
    let request = checked.prepare_file_read(missing);
    let request = request.file_read().unwrap();
    assert!(request.anchor().is_none());
    let first = PathObservationEpoch::new([(directory, stat(Directory))]).unwrap();
    let file = demand("/repo/dir/file", FileBytes);
    let body = Arc::new(PathObservationResult::FileBytes(
        PathOperationResult::Present(Arc::from(&b"legacy source"[..])),
    ));
    let mut expected = [
        (leaf.clone(), Arc::new(stat(RegularFile))),
        (file.clone(), body.clone()),
    ]
    .into_iter();
    let extra = continue_read(
        request,
        Path::new("/repo"),
        &prior,
        &first,
        |demand| {
            let (key, result) = expected.next().expect("only the missing file facts");
            assert_eq!(demand, &key);
            Ok(result)
        },
        || Ok(()),
    )
    .unwrap();
    assert!(expected.next().is_none());
    let joined = prior
        .try_union(&first)
        .unwrap()
        .try_union(&PathObservationEpoch::from_shared(extra).unwrap())
        .unwrap();
    let mut updater = tx.into_updater();
    updater
        .changed_to([(PathObservationEpochKey, joined)])
        .unwrap();
    let mut tx = updater.commit().await;
    let PathOutcome::Complete(Ok(resolved)) = tx.compute(&checked).await.unwrap() else {
        panic!("the original DICE route receives each collected fact");
    };
    assert_eq!(resolved.result().as_ref().unwrap().real_path(), file.path());
    let PathOutcome::Complete(bytes) = tx.compute(&PathObservationKey::new(file)).await.unwrap()
    else {
        panic!("the terminal file observation is already available");
    };
    assert_eq!(bytes, body);

    let link = demand("/repo/dir/file", ReadLink);
    let link_result = Arc::new(PathObservationResult::ReadLink(
        PathOperationResult::Present(Arc::new(PathBuf::from("/repo-other/body"))),
    ));
    let mut expected = [(leaf, Arc::new(stat(Symlink))), (link, link_result)].into_iter();
    let extra = continue_read(
        request,
        Path::new("/repo"),
        &prior,
        &first,
        |demand| {
            let (key, result) = expected.next().expect("no new fact outside the generation");
            assert_eq!(demand, &key);
            Ok(result)
        },
        || Ok(()),
    )
    .unwrap();
    assert!(expected.next().is_none());
    assert_eq!(extra.len(), 2);
}
