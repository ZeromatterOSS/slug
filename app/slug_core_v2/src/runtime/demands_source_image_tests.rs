// Producer namespaces classify image facts; path spellings grant no exemption.
use super::*;
use crate::runtime::demands::selection_path_backing_bytes;

#[test]
fn source_selection_counts_shared_path_backing_across_slices() {
    let path = NormalizedAbsolutePath::new("/workspace/shared").unwrap();
    let alias = path.clone();
    let independent = NormalizedAbsolutePath::new("/workspace/shared").unwrap();
    let alias_bytes = path.retained_storage_bytes().unwrap();
    let independent_bytes = independent.retained_storage_bytes().unwrap();
    let demand = |path| {
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            path,
            PathObservationOperation::Lstat,
        )
    };
    let mut selected = SelectedWorkspaceDemands::for_test([], [demand(path.clone())]);
    selected.command_paths = Arc::from([demand(alias.clone())]);
    let shared_bytes = selected.retained_source_selection_storage_bytes().unwrap();
    selected.command_paths = Arc::from([demand(independent.clone())]);
    assert_eq!(
        selected.retained_source_selection_storage_bytes(),
        Some(shared_bytes + independent_bytes)
    );

    // One slot forces a collision. Reordering changes neither its winner nor
    // the charge, and removing the winner still covers the remaining owner.
    let paths = [&path, &alias, &independent, &independent];
    let collision = 2 * alias_bytes + 2 * independent_bytes
        - if path
            .as_path()
            .as_os_str()
            .as_encoded_bytes()
            .as_ptr()
            .addr()
            < independent
                .as_path()
                .as_os_str()
                .as_encoded_bytes()
                .as_ptr()
                .addr()
        {
            alias_bytes
        } else {
            independent_bytes
        };
    assert_eq!(
        selection_path_backing_bytes::<1>(paths.into_iter()),
        Some(collision)
    );
    assert_eq!(
        selection_path_backing_bytes::<1>(paths.into_iter().rev()),
        Some(collision)
    );
    assert_eq!(
        selection_path_backing_bytes::<1>([&independent, &independent].into_iter()),
        Some(independent_bytes)
    );
}

#[test]
fn command_source_partition_keeps_host_and_other_materialization_validation() {
    use slug_bzlmod_v2::RepositorySourceSnapshotEntry;
    use slug_bzlmod_v2::RepositorySourceSnapshotEpoch;
    use slug_bzlmod_v2::RepositorySourceSnapshotNode;
    use slug_bzlmod_v2::RepositorySourceSnapshotReservation;
    use slug_bzlmod_v2::RepositorySourceSnapshotState;
    use slug_workspace_v2::PathObservationInstanceId;
    let workspace = tempfile::tempdir().unwrap();
    let source = crate::runtime::dice::workspace_source_request_for_test(workspace.path(), 17);
    let display = NormalizedAbsolutePath::new("/__slug_repositories__/s1/partition").unwrap();
    // Pure metadata only; this probe creates no native root or completion.
    let state = RepositorySourceSnapshotState::new(
        Arc::new(
            RepositorySourceSnapshotReservation::new(
                source,
                display.clone(),
                PathObservationInstanceId::new(41),
            )
            .unwrap(),
        ),
        vec![
            RepositorySourceSnapshotEntry::new(
                "".into(),
                0o755,
                RepositorySourceSnapshotNode::Directory,
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let epoch = RepositorySourceSnapshotEpoch::fresh(state.reservation().workspace().clone(), 17)
        .unwrap()
        .with_snapshot(state)
        .unwrap();
    let demand = |namespace, relative| {
        PathObservationDemand::new(
            namespace,
            NormalizedAbsolutePath::new(display.as_path().join(relative)).unwrap(),
            PathObservationOperation::Lstat,
        )
    };
    let image = demand(
        PathObservationNamespace::Materialization(PathObservationInstanceId::new(41)),
        "body",
    );
    let scoped = demand(image.namespace(), "scoped");
    let host = demand(PathObservationNamespace::Host, "body");
    let ordinary = demand(
        PathObservationNamespace::Materialization(PathObservationInstanceId::new(42)),
        "body",
    );
    let repository = request("repo", "rule");
    let selected = SelectedWorkspaceDemands::for_test_with_validation(
        vec![repository.clone()],
        repository.clone(),
        scoped.clone(),
    )
    .with_additional_unscoped_paths([image.clone(), host.clone(), ordinary.clone()]);
    let rows = [&image, &scoped, &host, &ordinary];
    let backing: usize = rows
        .iter()
        .map(|row| row.path().retained_storage_bytes().unwrap())
        .sum();
    let original_bytes = selected.retained_source_selection_storage_bytes().unwrap();
    let sizing = selected.source_selection_sizing(&epoch).unwrap();
    let validation_size = std::mem::size_of_val(&selected.repository_validations()[0]);
    let new_slices = 4 * std::mem::size_of::<[usize; 2]>()
        + 4 * std::mem::size_of::<PathObservationDemand>()
        + validation_size;
    let scratch = 4 * std::mem::size_of::<PathObservationDemand>() + validation_size;
    assert_eq!(sizing.partition_peak, original_bytes + new_slices + scratch);
    assert_eq!(sizing.retained_upper, original_bytes);
    assert_eq!(sizing.path_count, 4);
    assert_eq!(sizing.validation_scope_count, 1);
    assert_eq!(sizing.validation_path_count, 0);
    let original = selected.clone();
    assert_eq!(
        selected
            .clone()
            .partition_command_sources(&RepositorySourceSnapshotEpoch::revoked()),
        original
    );
    let no_matches = SelectedWorkspaceDemands::for_test_with_validation(
        vec![repository.clone()],
        repository.clone(),
        ordinary.clone(),
    )
    .with_additional_unscoped_paths([host.clone()]);
    let unchanged = no_matches.clone().partition_command_sources(&epoch);
    assert!(Arc::ptr_eq(
        &unchanged.unscoped_paths,
        &no_matches.unscoped_paths
    ));
    assert!(Arc::ptr_eq(
        &unchanged.repository_validations,
        &no_matches.repository_validations
    ));
    let sizing = no_matches.source_selection_sizing(&epoch).unwrap();
    assert_eq!(sizing.partition_peak, sizing.retained_upper);
    assert_eq!(sizing.validation_path_count, 1);

    // An exact image demand can be reached through both source lanes. The
    // command Vec allows both occurrences while the published slice keeps one.
    let overlap = SelectedWorkspaceDemands::for_test_with_validation(
        vec![repository.clone()],
        repository.clone(),
        image.clone(),
    )
    .with_additional_unscoped_paths([image.clone()]);
    let sizing = overlap.source_selection_sizing(&epoch).unwrap();
    assert_eq!(sizing.path_count, 2);
    let partitioned = overlap.partition_command_sources(&epoch);
    assert_eq!(partitioned.command_paths(), std::slice::from_ref(&image));
    assert!(
        partitioned
            .retained_source_selection_storage_bytes()
            .unwrap()
            < sizing.retained_upper
    );

    let mut selected = selected.partition_command_sources(&epoch);
    let mut expected = vec![image, scoped];
    expected.sort_unstable();
    assert_eq!(selected.command_paths(), expected);
    let mut reusable = vec![host, ordinary];
    reusable.sort_unstable();
    assert_eq!(selected.unscoped_paths(), reusable);
    assert_eq!(selected.repository_validations().len(), 1);
    assert!(selected.repository_validations()[0].paths().is_empty());
    assert!(Arc::ptr_eq(&selected.repository_requests()[0], &repository));

    let scope = selected.repository_validations()[0].scope();
    assert!(!scope.module_name.is_heap_allocated());
    let retained = 6 * std::mem::size_of::<[usize; 2]>()
        + std::mem::size_of_val(selected.repository_requests())
        + std::mem::size_of_val(selected.repository_validations())
        + std::mem::size_of_val(selected.unscoped_paths())
        + std::mem::size_of_val(selected.command_paths())
        + scope.workspace.retained_storage_bytes().unwrap()
        + backing;
    assert_eq!(
        selected.retained_source_selection_storage_bytes(),
        Some(retained)
    );

    let name = compact_str::CompactString::with_capacity(96);
    let name_bytes = name.capacity();
    assert!(name.is_heap_allocated());
    Arc::get_mut(&mut selected.repository_validations).unwrap()[0]
        .scope
        .module_name = name;
    assert_eq!(
        selected.retained_source_selection_storage_bytes(),
        Some(retained + name_bytes)
    );
}
