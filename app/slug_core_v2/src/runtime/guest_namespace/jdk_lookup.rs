//! rules_java 9.1.0 local_java_repository.bzl:149–180. A which() miss
//! can also mean a cycle or a non-executable file. Require actual leaf
//! misses from the original root, including the route through /bin.
use slug_workspace_v2::ResolvedPathObservationKey;
use slug_workspace_v2::ResolvedPathState;

use super::*;

const CANDIDATES: [&str; 2] = ["/usr/bin/javac", "/bin/javac"];

fn leaf_missing(
    original: &PathObservationEpoch,
    observed: &PathObservationEpoch,
    requested: &NormalizedAbsolutePath,
    real: &NormalizedAbsolutePath,
) -> bool {
    // /bin can be a directory or a symlink to /usr/bin. A dangling
    // javac symlink must not qualify as an absent executable.
    if real != requested
        && !(requested.as_path() == std::path::Path::new(CANDIDATES[1])
            && real.as_path() == std::path::Path::new(CANDIDATES[0]))
    {
        return false;
    }
    let leaf = PathObservationDemand::new(
        PathObservationNamespace::Host,
        real.clone(),
        PathObservationOperation::Lstat,
    );
    matches!(
        observed.get(&leaf).map(Arc::as_ref),
        Some(PathObservationResult::Lstat(PathOperationResult::Missing))
    ) && observed.observations().iter().all(|(key, value)| {
        key.namespace() == PathObservationNamespace::Host && original.get(key) == Some(value)
    })
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
) -> Result<(), NativeDemandSessionError> {
    let host = PathObservationNamespace::Host;
    for candidate in CANDIDATES {
        let path = NormalizedAbsolutePath::new(candidate).unwrap();
        let key = ResolvedPathObservationKey::new(host, path.clone());
        let Ok(PathOutcome::Complete(Ok(observed))) = tx.compute(&key).await else {
            return Err(refused("incomplete_javac_lookup"));
        };
        let resolved = observed
            .result()
            .as_ref()
            .map_err(|_| refused("failed_javac_lookup"))?;
        if resolved.namespace() != host
            || resolved.requested_path() != &path
            || resolved.state() != ResolvedPathState::Missing
            || resolved.symlinks().iter().any(|link| {
                link.path()
                    .as_path()
                    .file_name()
                    .is_some_and(|name| name == "javac")
            })
            || !leaf_missing(
                &command.path_observations,
                observed.observations(),
                &path,
                resolved.real_path(),
            )
        {
            return Err(refused("unexpected_javac_lookup"));
        }
    }
    Ok(())
}

#[test]
fn locked_jdk_lookup_requires_the_original_missing_leaf_and_route() {
    use slug_workspace_v2::PathLstat;

    let path = |p| NormalizedAbsolutePath::new(p).unwrap();
    let demand = |p| {
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            path(p),
            PathObservationOperation::Lstat,
        )
    };
    let real = path(CANDIDATES[0]);
    let alias = path(CANDIDATES[1]);
    let leaf = demand(CANDIDATES[0]);
    let missing = PathObservationResult::Lstat(PathOperationResult::Missing);
    let parent = (
        demand("/usr/bin"),
        PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
            PathNodeKind::Directory,
            123,
            45,
            67,
            89,
            0o755,
        ))),
    );
    let command =
        PathObservationEpoch::new([parent.clone(), (leaf.clone(), missing.clone())]).unwrap();
    assert!(leaf_missing(&command, &command, &real, &real));
    assert!(leaf_missing(&command, &command, &alias, &real));
    assert!(!leaf_missing(&command, &command, &real, &alias));
    let ancestor_only = PathObservationEpoch::new([parent]).unwrap();
    assert!(!leaf_missing(&command, &ancestor_only, &real, &real));
    let leaf_only = PathObservationEpoch::new([(leaf.clone(), missing)]).unwrap();
    assert!(!leaf_missing(&leaf_only, &command, &alias, &real));
    for mode in [0o644, 0o755] {
        let present = PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
            PathNodeKind::RegularFile,
            123,
            45,
            67,
            89,
            mode,
        )));
        let observed = PathObservationEpoch::new([(leaf.clone(), present)]).unwrap();
        assert!(!leaf_missing(&observed, &observed, &real, &real));
    }
}
