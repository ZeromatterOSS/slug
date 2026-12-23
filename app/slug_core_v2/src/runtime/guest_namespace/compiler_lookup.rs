//! A which() miss can also mean a cycle or a non-executable file. Require
//! actual leaf misses from the original root, including the route through /bin.
use slug_workspace_v2::ResolvedPathObservationKey;
use slug_workspace_v2::ResolvedPathState;

use super::*;

const JAVAC: [&str; 2] = ["/usr/bin/javac", "/bin/javac"];
// swift_autoconfiguration.bzl:382–405 constructs the Windows stanza
// before the Linux stanza, even on Linux.
const SWIFT: [[&str; 2]; 2] = [
    ["/usr/bin/swiftc.exe", "/bin/swiftc.exe"],
    ["/usr/bin/swiftc", "/bin/swiftc"],
];

fn leaf_missing(
    candidates: [&str; 2],
    original: &PathObservationEpoch,
    observed: &PathObservationEpoch,
    requested: &NormalizedAbsolutePath,
    real: &NormalizedAbsolutePath,
) -> bool {
    // /bin can be a directory or a symlink to /usr/bin. A dangling
    // leaf symlink must not qualify as an absent executable.
    if real != requested
        && !(requested.as_path() == std::path::Path::new(candidates[1])
            && real.as_path() == std::path::Path::new(candidates[0]))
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

pub(super) async fn verify_javac(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
) -> Result<(), NativeDemandSessionError> {
    // rules_java 9.1.0 local_java_repository.bzl:149–180.
    verify_missing(
        tx,
        command,
        JAVAC,
        [
            "incomplete_javac_lookup",
            "failed_javac_lookup",
            "unexpected_javac_lookup",
        ],
    )
    .await
}

pub(super) async fn verify_swift(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
) -> Result<(), NativeDemandSessionError> {
    for candidates in SWIFT {
        verify_missing(
            tx,
            command,
            candidates,
            [
                "incomplete_swift_lookup",
                "failed_swift_lookup",
                "unexpected_swift_lookup",
            ],
        )
        .await?;
    }
    Ok(())
}

async fn verify_missing(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    candidates: [&str; 2],
    [incomplete, failed, unexpected]: [&'static str; 3],
) -> Result<(), NativeDemandSessionError> {
    let host = PathObservationNamespace::Host;
    for candidate in candidates {
        let path = NormalizedAbsolutePath::new(candidate).unwrap();
        let key = ResolvedPathObservationKey::new(host, path.clone());
        let Ok(PathOutcome::Complete(Ok(observed))) = tx.compute(&key).await else {
            return Err(refused(incomplete));
        };
        let resolved = observed.result().as_ref().map_err(|_| refused(failed))?;
        if resolved.namespace() != host
            || resolved.requested_path() != &path
            || resolved.state() != ResolvedPathState::Missing
            || resolved
                .symlinks()
                .iter()
                .any(|link| link.path().as_path().file_name() == path.as_path().file_name())
            || !leaf_missing(
                candidates,
                &command.path_observations,
                observed.observations(),
                &path,
                resolved.real_path(),
            )
        {
            return Err(refused(unexpected));
        }
    }
    Ok(())
}

#[test]
fn locked_jdk_lookup_requires_the_original_missing_leaf_and_route() {
    check_route(JAVAC);
}

#[test]
fn locked_swift_lookup_requires_both_missing_leaves_in_search_order() {
    assert_eq!(
        SWIFT,
        [
            ["/usr/bin/swiftc.exe", "/bin/swiftc.exe"],
            ["/usr/bin/swiftc", "/bin/swiftc"],
        ]
    );
    for candidates in SWIFT {
        check_route(candidates);
    }
}

#[cfg(test)]
fn check_route(candidates: [&str; 2]) {
    use slug_workspace_v2::PathLstat;

    let path = |p| NormalizedAbsolutePath::new(p).unwrap();
    let demand = |p| {
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            path(p),
            PathObservationOperation::Lstat,
        )
    };
    let real = path(candidates[0]);
    let alias = path(candidates[1]);
    let leaf = demand(candidates[0]);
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
    assert!(leaf_missing(candidates, &command, &command, &real, &real));
    assert!(leaf_missing(candidates, &command, &command, &alias, &real));
    assert!(!leaf_missing(candidates, &command, &command, &real, &alias));
    assert!(!leaf_missing(
        candidates,
        &command,
        &command,
        &path("/bin/other"),
        &real
    ));
    let ancestor_only = PathObservationEpoch::new([parent]).unwrap();
    assert!(!leaf_missing(
        candidates,
        &command,
        &ancestor_only,
        &real,
        &real
    ));
    let leaf_only = PathObservationEpoch::new([(leaf.clone(), missing)]).unwrap();
    assert!(!leaf_missing(
        candidates, &leaf_only, &command, &alias, &real
    ));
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
        assert!(!leaf_missing(
            candidates, &observed, &observed, &real, &real
        ));
    }
}
