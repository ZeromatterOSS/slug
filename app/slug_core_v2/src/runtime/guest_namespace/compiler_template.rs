//! Stop at the first source resolution in unix_cc_configure.bzl:430–440.
use slug_bzlmod_v2::RepositorySourceSnapshotNode as Node;
use slug_bzlmod_v2::RepositorySourceSnapshotState;
use slug_workspace_v2::AnchoredResolvedPathObservationKey;
use slug_workspace_v2::MaterializationPathAnchor;
use slug_workspace_v2::NeedPathObservations;

use super::*;

const TEMPLATE: &str = "cc/private/toolchain/validate_static_library.sh.tpl";
const SHA256: &str = "dac4472af5a1367ecd8a3c27a71fbbf308c03af97312973eca07cb3577bb6b97";

fn pinned(node: &Node) -> bool {
    matches!(node, Node::File(digest)
        if digest.size_bytes() == 1881 && hex::encode(digest.sha256()) == SHA256)
}

// BUILD.toolchains.tpl already resolved the same source directory. Loading's
// source_snapshot::read returns the missing leaf without any read-ahead hint.
fn pending(
    anchor: MaterializationPathAnchor,
    observed: &PathObservationEpoch,
    need: &SourcePreparationNeeds,
) -> Option<AnchoredResolvedPathObservationKey> {
    let path = NormalizedAbsolutePath::new(anchor.root().as_path().join(TEMPLATE)).ok()?;
    let demand = |op| PathObservationDemand::new(anchor.namespace(), path.clone(), op);
    let stat = demand(PathObservationOperation::Lstat);
    if observed.get(&stat).is_some()
        || observed
            .get(&demand(PathObservationOperation::FileBytes))
            .is_some()
        || *need != SourcePreparationNeeds::path(NeedPathObservations::singleton(stat))
    {
        return None;
    }
    AnchoredResolvedPathObservationKey::new(anchor, path.as_path()).ok()
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    source: &RepositorySourceSnapshotState,
) -> Result<(), NativeDemandSessionError> {
    if !source
        .entry(TEMPLATE)
        .is_some_and(|entry| pinned(entry.node()))
    {
        return Err(refused("wrong_compiler_template_source"));
    }
    let slot = source.reservation();
    let anchor = MaterializationPathAnchor::new(
        PathObservationNamespace::Materialization(slot.instance()),
        slot.display_root().clone(),
    )
    .map_err(|_| refused("invalid_compiler_template_anchor"))?;
    let key = pending(anchor, &command.path_observations, need)
        .ok_or_else(|| refused("wrong_compiler_template_request"))?;
    let Ok(PathOutcome::Need(paths)) = tx.compute(&key).await else {
        return Err(refused("missing_compiler_template_resolution"));
    };
    if SourcePreparationNeeds::path(paths) != *need {
        return Err(refused("changed_compiler_template_resolution"));
    }
    Ok(())
}

#[test]
fn locked_compiler_tools_pin_the_original_regular_template() {
    use slug_workspace_v2::FileContentDigest;
    let sha: [u8; 32] = hex::decode(SHA256).unwrap().try_into().unwrap();
    let file = |hash, size| Node::File(FileContentDigest::new(hash, size).unwrap());
    assert!(pinned(&file(sha, 1881)));
    assert!(!pinned(&file(sha, 1880)));
    assert!(!pinned(&file([0; 32], 1881)));
    assert!(!pinned(&Node::Link(TEMPLATE.into())));
}

#[test]
fn locked_compiler_tools_require_fresh_singleton_template_stat() {
    use PathObservationOperation::FileBytes;
    use PathObservationOperation::Lstat;
    use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
    use slug_bzlmod_v2::RepositoryEnvironmentNameFrontier;
    use slug_workspace_v2::PathObservationInstanceId;

    let ns = |id| PathObservationNamespace::Materialization(PathObservationInstanceId::new(id));
    let root = NormalizedAbsolutePath::new("/snapshot").unwrap();
    let anchor = MaterializationPathAnchor::new(ns(7), root.clone()).unwrap();
    let demand = |id, name: &str, op| {
        let path = NormalizedAbsolutePath::new(root.as_path().join(name)).unwrap();
        PathObservationDemand::new(ns(id), path, op)
    };
    let stat = demand(7, TEMPLATE, Lstat);
    let paths = NeedPathObservations::singleton(stat.clone());
    let need = SourcePreparationNeeds::path(paths.clone());
    let empty = PathObservationEpoch::empty();
    let check = |n: &SourcePreparationNeeds| pending(anchor.clone(), &empty, n);
    let key = check(&need).unwrap();
    for other in [
        demand(8, TEMPLATE, Lstat),
        demand(7, "cc/private/toolchain/BUILD.tpl", Lstat),
        demand(7, TEMPLATE, FileBytes),
    ] {
        let foreign = SourcePreparationNeeds::path(NeedPathObservations::singleton(other));
        assert!(check(&foreign).is_none());
        assert!(check(&need.try_union(&foreign).unwrap()).is_none());
    }
    assert!(check(&SourcePreparationNeeds::path(key.prepare_file_read(paths))).is_none());
    let env = SourcePreparationNeeds::environment(
        NeedRepositoryEnvironmentNames::new(
            root.clone(),
            RepositoryEnvironmentNameFrontier::from_unsorted(["CC".into()]),
        )
        .unwrap(),
    );
    assert!(check(&need.try_union(&env).unwrap()).is_none());
    for (key, value) in [
        (
            stat,
            PathObservationResult::Lstat(PathOperationResult::Missing),
        ),
        (
            demand(7, TEMPLATE, FileBytes),
            PathObservationResult::FileBytes(PathOperationResult::Missing),
        ),
    ] {
        let prior = PathObservationEpoch::new([(key, value)]).unwrap();
        assert!(pending(anchor.clone(), &prior, &need).is_none());
    }
}
