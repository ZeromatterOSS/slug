//! The three original source reads in unix_cc_configure.bzl:430–471.
use slug_bzlmod_v2::RepositorySourceSnapshotNode as Node;
use slug_bzlmod_v2::RepositorySourceSnapshotState;
use slug_workspace_v2::AnchoredResolvedPathObservationKey;
use slug_workspace_v2::MaterializationPathAnchor;
use slug_workspace_v2::NeedPathObservations;
use slug_workspace_v2::PathLstat;
use slug_workspace_v2::PathNodeKind;
use slug_workspace_v2::PathObservationKey;
use slug_workspace_v2::ResolvedPathState;

use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Step {
    Stat,
    Bytes,
    Ready,
}

struct Leaf {
    record: usize,
    stat: PathObservationDemand,
    bytes: PathObservationDemand,
}

impl Leaf {
    fn new(anchor: &MaterializationPathAnchor, index: usize) -> Option<Self> {
        let path = NormalizedAbsolutePath::new(
            anchor.root().as_path().join(compiler_scripts::path(index)),
        )
        .ok()?;
        let demand = |op| PathObservationDemand::new(anchor.namespace(), path.clone(), op);
        Some(Self {
            record: index,
            stat: demand(PathObservationOperation::Lstat),
            bytes: demand(PathObservationOperation::FileBytes),
        })
    }

    // BUILD.toolchains.tpl already resolved this directory. Loading returns
    // the leaf stat and then the bytes as two separate, unhinted needs.
    fn step(
        &self,
        original: &PathObservationEpoch,
        need: &SourcePreparationNeeds,
        index: usize,
    ) -> Option<Step> {
        use PathObservationResult::FileBytes;
        use PathObservationResult::Lstat;
        use PathOperationResult::Present;
        let exact = |key: &PathObservationDemand| {
            *need == SourcePreparationNeeds::path(NeedPathObservations::singleton(key.clone()))
        };
        let stat = original.get(&self.stat).map(Arc::as_ref);
        let bytes = original.get(&self.bytes).map(Arc::as_ref);
        match (stat, bytes) {
            // A later script must still be untouched. Never query it in DICE.
            (None, None) if self.record > index => Some(Step::Ready),
            (None, None) if self.record == index && exact(&self.stat) => Some(Step::Stat),
            (Some(Lstat(Present(_))), None) if self.record == index && exact(&self.bytes) => {
                Some(Step::Bytes)
            }
            (Some(Lstat(Present(_))), Some(FileBytes(Present(body))))
                if self.record <= index && compiler_scripts::source_bytes(self.record, body) =>
            {
                Some(Step::Ready)
            }
            _ => None,
        }
    }
}

fn regular(stat: PathLstat, size: u64, mode: u16) -> bool {
    stat.kind() == PathNodeKind::RegularFile
        && stat.permissions() == i32::from(mode)
        && u64::try_from(stat.size()) == Ok(size)
}

pub(super) async fn observe(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    source: &RepositorySourceSnapshotState,
    index: usize,
) -> Result<Step, NativeDemandSessionError> {
    if !(5..=8).contains(&index) {
        return Err(refused("wrong_compiler_template_index"));
    }
    let slot = source.reservation();
    let anchor = MaterializationPathAnchor::new(
        PathObservationNamespace::Materialization(slot.instance()),
        slot.display_root().clone(),
    )
    .map_err(|_| refused("invalid_compiler_template_anchor"))?;
    let original = &command.path_observations;
    let mut next = Step::Ready;
    for record in 5..=7 {
        let leaf =
            Leaf::new(&anchor, record).ok_or_else(|| refused("invalid_compiler_template_path"))?;
        let step = leaf
            .step(original, need, index)
            .ok_or_else(|| refused("wrong_compiler_template_request"))?;
        if record > index {
            continue;
        }
        next = step;
        let entry = source
            .entry(compiler_scripts::path(record))
            .filter(|entry| compiler_scripts::pinned(record, entry.node()))
            .ok_or_else(|| refused("wrong_compiler_template_source"))?;
        let Node::File(digest) = entry.node() else {
            return Err(refused("wrong_compiler_template_kind"));
        };
        let path = leaf.stat.path();
        let key = AnchoredResolvedPathObservationKey::new(anchor.clone(), path.as_path())
            .map_err(|_| refused("invalid_compiler_template_anchor"))?;
        let observed = match tx.compute(&key).await {
            Ok(PathOutcome::Need(paths))
                if step == Step::Stat && SourcePreparationNeeds::path(paths.clone()) == *need =>
            {
                continue;
            }
            Ok(PathOutcome::Complete(Ok(value))) if step != Step::Stat => value,
            _ => return Err(refused("changed_compiler_template_resolution")),
        };
        let resolved = observed
            .result()
            .as_ref()
            .map_err(|_| refused("failed_compiler_template_resolution"))?;
        let facts = observed.observations();
        if resolved.anchor() != Some(&anchor)
            || resolved.content_origin().anchor() != Some(&anchor)
            || resolved.requested_path() != path
            || resolved.real_path() != path
            || !resolved.symlinks().is_empty()
            || !matches!(resolved.state(), ResolvedPathState::Present(stat)
                if regular(stat, digest.size_bytes(), entry.mode())
                    && matches!(facts.get(&leaf.stat).map(Arc::as_ref),
                        Some(PathObservationResult::Lstat(PathOperationResult::Present(actual))) if *actual == stat))
            || !facts.observations().iter().all(|(key, value)| {
                key.namespace() == anchor.namespace() && original.get(key) == Some(value)
            })
        {
            return Err(refused("foreign_compiler_template_resolution"));
        }
        match tx
            .compute(&PathObservationKey::new(leaf.bytes.clone()))
            .await
        {
            Ok(PathOutcome::Need(paths))
                if step == Step::Bytes && SourcePreparationNeeds::path(paths.clone()) == *need => {}
            Ok(PathOutcome::Complete(value))
                if step == Step::Ready && original.get(&leaf.bytes) == Some(&value) => {}
            _ => return Err(refused("wrong_compiler_template_bytes")),
        }
    }
    Ok(next)
}

#[test]
fn locked_compiler_tools_pin_the_original_regular_template() {
    use slug_workspace_v2::FileContentDigest;
    let sha: [u8; 32] =
        hex::decode("dac4472af5a1367ecd8a3c27a71fbbf308c03af97312973eca07cb3577bb6b97")
            .unwrap()
            .try_into()
            .unwrap();
    let file = |hash, size| Node::File(FileContentDigest::new(hash, size).unwrap());
    let pinned = |node: &Node| compiler_scripts::pinned(5, node);
    assert!(pinned(&file(sha, 1881)));
    assert!(!pinned(&file(sha, 1880)));
    assert!(!pinned(&file([0; 32], 1881)));
    assert!(!pinned(&Node::Link(compiler_scripts::path(5).into())));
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
    let leaf = Leaf::new(&anchor, 5).unwrap();
    let template = "cc/private/toolchain/validate_static_library.sh.tpl";
    let demand = |id, name: &str, op| {
        let path = NormalizedAbsolutePath::new(root.as_path().join(name)).unwrap();
        PathObservationDemand::new(ns(id), path, op)
    };
    let stat = demand(7, template, Lstat);
    let paths = NeedPathObservations::singleton(stat.clone());
    let need = SourcePreparationNeeds::path(paths.clone());
    let empty = PathObservationEpoch::empty();
    let check = |n: &SourcePreparationNeeds| leaf.step(&empty, n, 5);
    assert_eq!(check(&need), Some(Step::Stat));
    let key =
        AnchoredResolvedPathObservationKey::new(anchor.clone(), stat.path().as_path()).unwrap();
    for other in [
        demand(8, template, Lstat),
        demand(7, "cc/private/toolchain/BUILD.tpl", Lstat),
        demand(7, template, FileBytes),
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
            demand(7, template, FileBytes),
            PathObservationResult::FileBytes(PathOperationResult::Missing),
        ),
    ] {
        let prior = PathObservationEpoch::new([(key, value)]).unwrap();
        assert!(leaf.step(&prior, &need, 5).is_none());
    }
}

#[test]
fn locked_compiler_templates_require_stat_then_bytes_in_script_order() {
    use PathObservationResult::FileBytes;
    use PathObservationResult::Lstat;
    use PathOperationResult::Present;
    use slug_workspace_v2::PathObservationInstanceId;
    let anchor = MaterializationPathAnchor::new(
        PathObservationNamespace::Materialization(PathObservationInstanceId::new(7)),
        NormalizedAbsolutePath::new("/snapshot").unwrap(),
    )
    .unwrap();
    let request = |key: &PathObservationDemand| {
        SourcePreparationNeeds::path(NeedPathObservations::singleton(key.clone()))
    };
    for index in 5..=7 {
        let leaf = Leaf::new(&anchor, index).unwrap();
        let stat = request(&leaf.stat);
        let bytes = request(&leaf.bytes);
        let empty = PathObservationEpoch::empty();
        let metadata = (
            leaf.stat.clone(),
            Lstat(Present(PathLstat::new(
                PathNodeKind::RegularFile,
                1881,
                1,
                2,
                3,
                0o644,
            ))),
        );
        let read = (
            leaf.bytes.clone(),
            FileBytes(Present(Arc::from(&b"wrong"[..]))),
        );
        let known = PathObservationEpoch::new([metadata.clone()]).unwrap();
        assert_eq!(leaf.step(&empty, &stat, index), Some(Step::Stat));
        assert_eq!(leaf.step(&known, &bytes, index), Some(Step::Bytes));
        assert!(leaf.step(&empty, &bytes, index).is_none());
        assert!(leaf.step(&known, &stat, index).is_none());
        assert!(
            leaf.step(&known, &bytes.try_union(&stat).unwrap(), index)
                .is_none()
        );
        assert!(leaf.step(&known, &bytes, index - 1).is_none());
        assert!(leaf.step(&known, &bytes, index + 1).is_none());
        let early = PathObservationEpoch::new([read.clone()]).unwrap();
        assert!(leaf.step(&early, &stat, index).is_none());
        let corrupt = PathObservationEpoch::new([metadata, read]).unwrap();
        assert!(leaf.step(&corrupt, &stat, index + 1).is_none());
    }
}

#[test]
fn locked_compiler_templates_require_original_kind_mode_and_length() {
    use PathNodeKind::RegularFile;
    use PathNodeKind::Symlink;
    let valid = |kind, len, mode| regular(PathLstat::new(kind, len, 1, 2, 3, mode), 1881, 0o644);
    assert!(valid(RegularFile, 1881, 0o644));
    assert!(!valid(Symlink, 1881, 0o644));
    assert!(!valid(RegularFile, 1880, 0o644));
    assert!(!valid(RegularFile, 1881, 0o755));
}
