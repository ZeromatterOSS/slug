//! rules_shell 0.6.1 probes bash before sh. With the reviewed environment,
//! the first candidate must be an owner-executable regular file. Do not
//! issue a missing path request from this witness or read the executable.
use slug_workspace_v2::PathLstat;
use slug_workspace_v2::ResolvedPathObservationKey;
use slug_workspace_v2::ResolvedPathState;

use super::*;

fn matches_lookup(
    original: &PathObservationEpoch,
    observed: &PathObservationEpoch,
    leaf: &PathObservationDemand,
    stat: PathLstat,
) -> bool {
    stat.kind() == PathNodeKind::RegularFile
        && stat.permissions() >= 0
        && stat.permissions() & 0o100 != 0
        && matches!(observed.get(leaf).map(Arc::as_ref),
            Some(PathObservationResult::Lstat(PathOperationResult::Present(metadata))) if *metadata == stat)
        && observed.observations().iter().all(|(demand, result)| {
            demand.namespace() == PathObservationNamespace::Host
                && original.get(demand) == Some(result)
        })
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
) -> Result<(), NativeDemandSessionError> {
    let host = PathObservationNamespace::Host;
    let path = NormalizedAbsolutePath::new("/usr/bin/bash").unwrap();
    let key = ResolvedPathObservationKey::new(host, path.clone());
    let Ok(PathOutcome::Complete(Ok(observed))) = tx.compute(&key).await else {
        return Err(refused("incomplete_shell_lookup"));
    };
    let resolved = observed
        .result()
        .as_ref()
        .map_err(|_| refused("failed_shell_lookup"))?;
    let ResolvedPathState::Present(stat) = resolved.state() else {
        return Err(refused("missing_shell_executable"));
    };
    let leaf = PathObservationDemand::new(host, path, PathObservationOperation::Lstat);
    if resolved.namespace() != host
        || resolved.requested_path() != leaf.path()
        || resolved.real_path() != leaf.path()
        || !matches_lookup(
            &command.path_observations,
            observed.observations(),
            &leaf,
            stat,
        )
    {
        return Err(refused("unexpected_shell_lookup"));
    }
    Ok(())
}

#[test]
fn locked_shell_lookup_requires_the_original_executable_and_ancestor_observations() {
    let demand = |path| {
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(path).unwrap(),
            PathObservationOperation::Lstat,
        )
    };
    let leaf = demand("/usr/bin/bash");
    let parent = demand("/usr/bin");
    let stat = |kind, mode| PathLstat::new(kind, 123, 45, 67, 89, mode);
    let file = stat(PathNodeKind::RegularFile, 0o755);
    let dir = stat(PathNodeKind::Directory, 0o755);
    let present = |metadata| PathObservationResult::Lstat(PathOperationResult::Present(metadata));
    let facts = |directory, executable| {
        PathObservationEpoch::new([
            (parent.clone(), present(directory)),
            (leaf.clone(), present(executable)),
        ])
        .unwrap()
    };
    let command = facts(dir, file);
    assert!(matches_lookup(&command, &facts(dir, file), &leaf, file));
    let missing = PathObservationEpoch::new([(leaf.clone(), present(file))]).unwrap();
    assert!(!matches_lookup(&missing, &command, &leaf, file));
    let changed = facts(stat(PathNodeKind::Directory, 0o700), file);
    assert!(!matches_lookup(&changed, &command, &leaf, file));
    assert!(!matches_lookup(
        &command,
        &command,
        &demand("/bin/bash"),
        file
    ));
    for wrong in [
        stat(PathNodeKind::RegularFile, -1),
        stat(PathNodeKind::RegularFile, 0o011),
        stat(PathNodeKind::SpecialFile, 0o755),
        dir,
    ] {
        let epoch = facts(dir, wrong);
        assert!(!matches_lookup(&epoch, &epoch, &leaf, wrong));
    }
}
