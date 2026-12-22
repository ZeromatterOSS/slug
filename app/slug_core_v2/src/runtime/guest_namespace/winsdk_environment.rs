//! The Linux rule still declares the MSVC inputs. Only the original
//! command can request missing names. No process environment is read here.
use slug_bzlmod_v2::RepositoryEnvironmentNameFrontier;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_workspace_v2::NormalizedAbsolutePath;

use super::NativeDemandCommand;
use super::NativeDemandProgress;
use super::NativeDemandSessionError;
use super::refused;

// Bazel 9.2 tools/res/winsdk_configure.bzl imports MSVC_ENVVARS from
// rules_cc 0.2.17 cc/private/toolchain/cc_configure.bzl. Frontier order
// is canonical, independent of the order of the Starlark list.
const DECLARED: [&str; 13] = [
    "BAZEL_VC",
    "BAZEL_VC_FULL_VERSION",
    "BAZEL_VS",
    "BAZEL_WINSDK_FULL_VERSION",
    "TEMP",
    "TMP",
    "VS100COMNTOOLS",
    "VS110COMNTOOLS",
    "VS120COMNTOOLS",
    "VS140COMNTOOLS",
    "VS150COMNTOOLS",
    "VS160COMNTOOLS",
    "VS90COMNTOOLS",
];

pub(super) fn complete(known: &RepositoryEnvironmentNameFrontier) -> bool {
    DECLARED.iter().all(|name| known.contains(name))
}

fn missing_count(
    workspace: &NormalizedAbsolutePath,
    known: &RepositoryEnvironmentNameFrontier,
    need: &SourcePreparationNeeds,
) -> Option<usize> {
    let request = need.repository_environment()?;
    let names = request.names();
    if request.workspace() != workspace
        || *need != SourcePreparationNeeds::environment(request.clone())
        || !names
            .iter()
            .map(|name| name.as_str())
            .eq(DECLARED.into_iter().filter(|name| !known.contains(name)))
    {
        return None;
    }
    Some(names.len())
}

pub(super) fn advance(
    command: &mut NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<usize, NativeDemandSessionError> {
    let count = missing_count(
        command.runtime.repository_materializer.workspace(),
        &command.repository_environment_frontier,
        need,
    )
    .ok_or_else(|| refused("unexpected_winsdk_environment"))?;
    if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Environment
        || !complete(&command.repository_environment_frontier)
    {
        return Err(refused("incomplete_winsdk_retry"));
    }
    Ok(count)
}

#[test]
fn locked_winsdk_environment_requires_the_entire_missing_set_and_nothing_else() {
    use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
    use slug_workspace_v2::NeedPathObservations;
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationNamespace;
    use slug_workspace_v2::PathObservationOperation;

    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let frontier = |names: &[&str]| {
        RepositoryEnvironmentNameFrontier::from_unsorted(names.iter().map(|name| (*name).into()))
    };
    let need = |names: &[&str]| {
        SourcePreparationNeeds::environment(
            NeedRepositoryEnvironmentNames::new(workspace.clone(), frontier(names)).unwrap(),
        )
    };
    let all = need(&DECLARED);
    let empty = RepositoryEnvironmentNameFrontier::empty();
    assert_eq!(missing_count(&workspace, &empty, &all), Some(13));
    let known = frontier(&["TEMP", "TMP", "PATH"]);
    let mut missing = DECLARED.to_vec();
    missing.drain(4..6);
    let exact = need(&missing);
    let count = |request: &SourcePreparationNeeds| missing_count(&workspace, &known, request);
    assert_eq!(count(&exact), Some(11));
    assert_eq!(count(&all), None);
    assert_eq!(count(&need(&missing[1..])), None);
    missing[0] = "BAZEL_SH";
    assert_eq!(count(&need(&missing)), None);
    let foreign = NormalizedAbsolutePath::new("/other").unwrap();
    assert_eq!(missing_count(&foreign, &known, &exact), None);
    let mixed = exact
        .try_union(&SourcePreparationNeeds::path(
            NeedPathObservations::singleton(PathObservationDemand::new(
                PathObservationNamespace::Host,
                workspace.clone(),
                PathObservationOperation::Lstat,
            )),
        ))
        .unwrap();
    assert_eq!(count(&mixed), None);
    let done = known.union(exact.repository_environment().unwrap().names());
    assert!(complete(&done));
    assert_eq!(missing_count(&workspace, &done, &exact), None);
}
