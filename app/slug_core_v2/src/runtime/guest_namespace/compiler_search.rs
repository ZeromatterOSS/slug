//! rules_cc 0.2.17 unix_cc_configure.bzl:62–87, 294–320, 376–440.
//! Recheck the resolver in the original transaction. Only the caller may
//! service the first missing observation after draining that transaction.
use slug_workspace_v2::NeedPathObservations;
use slug_workspace_v2::PathNodeKind;
use slug_workspace_v2::ResolvedPathObservationKey;
use slug_workspace_v2::ResolvedPathState;

use super::*;

// Four silent _find_generic calls, then _get_tool_paths in declaration
// order, skipping gcc and the four overrides even when they returned None.
const TOOLS: [&str; 12] = [
    "gcov",
    "llvm-cov",
    "llvm-profdata",
    "ar",
    "ld",
    "cpp",
    "dwp",
    "nm",
    "objcopy",
    "objdump",
    "strip",
    "c++filt",
];
const TEMPLATE: [&str; 2] = ["c++filt", "nm"];

fn paths(name: &str) -> [NormalizedAbsolutePath; 2] {
    ["/usr/bin", "/bin"].map(|dir| NormalizedAbsolutePath::new(format!("{dir}/{name}")).unwrap())
}

// lib_cc_configure.bzl:143–154 returns the original logical spelling or
// _find_tool's /usr/bin default after two misses.
fn template_path(
    name: &str,
    hit: Option<NormalizedAbsolutePath>,
) -> (NormalizedAbsolutePath, bool) {
    match hit {
        Some(path) => (path, true),
        None => {
            let [first, _] = paths(name);
            (first, false)
        }
    }
}

fn pending(
    original: &PathObservationEpoch,
    root: &SourcePreparationNeeds,
    next: &NeedPathObservations,
) -> Result<PathObservationDemand, NativeDemandSessionError> {
    let [key] = next.demands() else {
        return Err(refused("unexpected_compiler_lookup_count"));
    };
    if key.namespace() != PathObservationNamespace::Host
        || !matches!(
            key.operation(),
            PathObservationOperation::DirectoryTraversal
                | PathObservationOperation::Lstat
                | PathObservationOperation::ReadLink
        )
        || original.get(key).is_some()
        || *next != NeedPathObservations::singleton(key.clone())
        || *root != SourcePreparationNeeds::path(next.clone())
    {
        return Err(refused("unexpected_compiler_lookup_request"));
    }
    Ok(key.clone())
}

// A missing parent also resolves as Missing. Require the actual physical
// leaf lstat, and corroborate every parent and link against this command.
fn leaf(
    original: &PathObservationEpoch,
    observed: &PathObservationEpoch,
    real: &NormalizedAbsolutePath,
    state: ResolvedPathState,
) -> Option<bool> {
    let key = PathObservationDemand::new(
        PathObservationNamespace::Host,
        real.clone(),
        PathObservationOperation::Lstat,
    );
    if !observed.observations().iter().all(|(key, result)| {
        key.namespace() == PathObservationNamespace::Host && original.get(key) == Some(result)
    }) {
        return None;
    }
    let PathObservationResult::Lstat(result) = observed.get(&key)?.as_ref() else {
        return None;
    };
    match (state, result) {
        (ResolvedPathState::Present(stat), PathOperationResult::Present(actual))
            if stat == *actual
                && stat.kind() == PathNodeKind::RegularFile
                && stat.permissions() >= 0
                && stat.permissions() & 0o100 != 0 =>
        {
            Some(true)
        }
        (ResolvedPathState::Missing, PathOperationResult::Missing) => Some(false),
        _ => None,
    }
}

enum Probe {
    Pending(NeedPathObservations),
    Complete(bool),
}

async fn probe(
    tx: &mut dice::DiceTransaction,
    original: &PathObservationEpoch,
    path: &NormalizedAbsolutePath,
) -> Result<Probe, NativeDemandSessionError> {
    let host = PathObservationNamespace::Host;
    let key = ResolvedPathObservationKey::new(host, path.clone());
    let observed = match tx.compute(&key).await {
        Ok(PathOutcome::Need(next)) => return Ok(Probe::Pending(next)),
        Ok(PathOutcome::Complete(Ok(observed))) => observed,
        _ => return Err(refused("incomplete_compiler_lookup")),
    };
    let resolved = observed
        .result()
        .as_ref()
        .map_err(|_| refused("failed_compiler_lookup"))?;
    // A hit can resolve through versioned tool aliases. A miss may follow
    // a directory link such as /bin, but never a dangling tool link.
    if resolved.namespace() != host
        || resolved.requested_path() != path
        || (resolved.state() == ResolvedPathState::Missing
            && resolved
                .symlinks()
                .iter()
                .any(|link| link.path().as_path().file_name() == path.as_path().file_name()))
    {
        return Err(refused("wrong_compiler_lookup_route"));
    }
    leaf(
        original,
        observed.observations(),
        resolved.real_path(),
        resolved.state(),
    )
    .map(Probe::Complete)
    .ok_or_else(|| refused("unexpected_compiler_lookup_leaf"))
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    templates: bool,
) -> Result<Option<PathObservationDemand>, NativeDemandSessionError> {
    let env = &command.inputs.request.repository_environment;
    if env.get("PATH").map(AsRef::as_ref) != Some("/usr/bin:/bin")
        || ["GCOV", "BAZEL_LLVM_COV", "BAZEL_LLVM_PROFDATA", "AR"]
            .iter()
            .any(|name| env.get(name).is_some())
    {
        return Err(refused("unexpected_compiler_search_environment"));
    }
    let original = &command.path_observations;
    let mut selected = TEMPLATE.map(|_| None);
    for name in TOOLS {
        for path in paths(name) {
            match probe(tx, original, &path).await? {
                Probe::Pending(next) => return pending(original, need, &next).map(Some),
                Probe::Complete(false) => continue,
                Probe::Complete(true) => {
                    if let Some(slot) = TEMPLATE.iter().position(|tool| *tool == name) {
                        selected[slot] = Some(path);
                    }
                    break;
                }
            }
        }
    }
    // Both repository_ctx.path calls must now complete from existing facts.
    for (name, hit) in TEMPLATE.into_iter().zip(selected) {
        let (path, expected) = template_path(name, hit);
        // The pinned script body uses the logical spelling selected by
        // which(), even if the executable is a symlink or a fallback.
        if templates && path != paths(name)[0] {
            return Err(refused("unexpected_compiler_script_path"));
        }
        if !matches!(probe(tx, original, &path).await?, Probe::Complete(found) if found == expected)
        {
            return Err(refused("unexpected_compiler_template_path"));
        }
    }
    Ok(None)
}

#[test]
fn locked_compiler_tools_keep_logical_path_order_and_template_fallback() {
    assert_eq!(TEMPLATE, ["c++filt", "nm"]);
    for name in TEMPLATE {
        let [first, second] = paths(name);
        assert_eq!(first.as_path(), std::path::Path::new("/usr/bin").join(name));
        assert_eq!(second.as_path(), std::path::Path::new("/bin").join(name));
        assert_eq!(
            template_path(name, Some(first.clone())),
            (first.clone(), true)
        );
        assert_eq!(template_path(name, Some(second.clone())), (second, true));
        assert_eq!(template_path(name, None), (first, false));
    }
}

#[test]
fn locked_compiler_tools_require_the_first_unhinted_metadata_request() {
    use PathObservationOperation::FileBytes;
    use PathObservationOperation::Lstat;
    let [first, second] = paths("gcov");
    let demand = |path, op| PathObservationDemand::new(PathObservationNamespace::Host, path, op);
    let key = demand(first.clone(), Lstat);
    let next = NeedPathObservations::singleton(key.clone());
    let root = SourcePreparationNeeds::path(next.clone());
    let empty = PathObservationEpoch::empty();
    assert_eq!(pending(&empty, &root, &next).unwrap(), key);
    let second = demand(second, Lstat);
    let later = NeedPathObservations::singleton(second.clone());
    assert!(pending(&empty, &SourcePreparationNeeds::path(later.clone()), &next).is_err());
    assert!(pending(&empty, &root, &later).is_err());
    for other in [
        NeedPathObservations::try_from_iter([key.clone(), second]).unwrap(),
        next.clone()
            .with_checkout_file_read(&NormalizedAbsolutePath::new("/usr").unwrap(), &first),
        NeedPathObservations::singleton(demand(first, FileBytes)),
    ] {
        let wrong = SourcePreparationNeeds::path(other.clone());
        assert!(pending(&empty, &wrong, &next).is_err());
        assert!(pending(&empty, &wrong, &other).is_err());
    }
    let prior = PathObservationEpoch::new([(
        key,
        PathObservationResult::Lstat(PathOperationResult::Missing),
    )])
    .unwrap();
    assert!(pending(&prior, &root, &next).is_err());
}

#[test]
fn locked_compiler_tools_require_physical_leaf_and_original_owner_execute() {
    use slug_workspace_v2::PathLstat;
    let real = NormalizedAbsolutePath::new("/usr/bin/gcov-15").unwrap();
    let fact = |path, result| {
        (
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                path,
                PathObservationOperation::Lstat,
            ),
            PathObservationResult::Lstat(result),
        )
    };
    let stat = |kind, mode| PathLstat::new(kind, 1, 2, 3, 4, mode);
    let parent = fact(
        NormalizedAbsolutePath::new("/usr/bin").unwrap(),
        PathOperationResult::Present(stat(PathNodeKind::Directory, 0o755)),
    );
    let file = stat(PathNodeKind::RegularFile, 0o700);
    let target = fact(real.clone(), PathOperationResult::Present(file));
    let command = PathObservationEpoch::new([parent.clone(), target.clone()]).unwrap();
    let state = ResolvedPathState::Present(file);
    assert_eq!(leaf(&command, &command, &real, state), Some(true));
    let stale = PathObservationEpoch::new([target]).unwrap();
    assert_eq!(leaf(&stale, &command, &real, state), None);
    let ancestor = PathObservationEpoch::new([parent]).unwrap();
    let missing = ResolvedPathState::Missing;
    assert_eq!(leaf(&ancestor, &ancestor, &real, missing), None);
    let absent =
        PathObservationEpoch::new([fact(real.clone(), PathOperationResult::Missing)]).unwrap();
    assert_eq!(leaf(&absent, &absent, &real, missing), Some(false));
    for mode in [0o011, 0o644, -1] {
        let bad = stat(PathNodeKind::RegularFile, mode);
        let facts =
            PathObservationEpoch::new([fact(real.clone(), PathOperationResult::Present(bad))])
                .unwrap();
        assert_eq!(
            leaf(&facts, &facts, &real, ResolvedPathState::Present(bad)),
            None
        );
    }
}
