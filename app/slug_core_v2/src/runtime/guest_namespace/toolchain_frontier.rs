//! rules_rust 0.73.0 repository_utils.bzl:1022–1035 and Bazel 9.2
//! tools/build_defs/repo/utils.bzl:491–511 consult HOME before downloading.
//! Only a previously observed missing Host parent can rule out that file.
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_workspace_v2::ResolvedPathObservationKey;
use slug_workspace_v2::ResolvedPathState;

use super::*;

const HOME: &str = "/__slug_module";

fn verify_home(
    env: &RepositoryEnvironmentSnapshot,
    epoch: &PathObservationEpoch,
) -> Result<(), &'static str> {
    // Even an empty NETRC would select the explicit file branch.
    if env.get("NETRC").is_some() || env.get("HOME").map(AsRef::as_ref) != Some(HOME) {
        return Err("unexpected_toolchain_environment");
    }
    let mut missing = false;
    for (key, result) in epoch.observations().iter() {
        if key.namespace() != PathObservationNamespace::Host
            || !key.path().as_path().starts_with(HOME)
        {
            continue;
        }
        if key.path().as_path() != std::path::Path::new(HOME) {
            return Err("unexpected_guest_home_descendant");
        }
        match result.as_ref() {
            PathObservationResult::DirectoryTraversal(PathOperationResult::Missing) => {
                missing = true
            }
            _ => return Err("unexpected_guest_home_observation"),
        }
    }
    missing.then_some(()).ok_or("missing_guest_home_traversal")
}

pub(super) fn before(command: &NativeDemandCommand<'_>) -> Result<(), NativeDemandSessionError> {
    verify_home(
        &command.inputs.request.repository_environment,
        &command.path_observations,
    )
    .map_err(refused)
}

// The earlier slug_rust_host_tools rule already resolved the same path.
// The witness must finish entirely from the current command's facts.
pub(super) async fn verify_missing(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
) -> Result<(), NativeDemandSessionError> {
    before(command)?;
    let host = PathObservationNamespace::Host;
    let path = NormalizedAbsolutePath::new("/__slug_module/.netrc").unwrap();
    let key = ResolvedPathObservationKey::new(host, path.clone());
    let Ok(PathOutcome::Complete(Ok(observed))) = tx.compute(&key).await else {
        return Err(refused("unresolved_toolchain_home"));
    };
    let result = observed
        .result()
        .as_ref()
        .map_err(|_| refused("invalid_toolchain_home"))?;
    if result.namespace() != host
        || result.requested_path() != &path
        || result.real_path() != &path
        || result.state() != ResolvedPathState::Missing
        || !result.symlinks().is_empty()
        || !observed
            .observations()
            .observations()
            .iter()
            .all(|(key, value)| {
                key.namespace() == host && command.path_observations.get(key) == Some(value)
            })
    {
        return Err(refused("changed_toolchain_home"));
    }
    verify_home(
        &command.inputs.request.repository_environment,
        observed.observations(),
    )
    .map_err(refused)
}

pub(super) fn stop(
    command: &NativeDemandCommand<'_>,
    pair: &toolchain_pair::Pair,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    before(command)?;
    let names = need
        .repository_environment()
        .map_or(0, |env| env.names().len());
    let paths = need.path_observations().map_or(0, |p| p.demands().len());
    eprintln!(
        "SLUG_LOCKED_TOOLCHAIN_PAIR_STOP environment={names} paths={paths} operations={} reservations={} materializations={}",
        need.workspace_operations().len(),
        need.workspace_reservations().len(),
        need.repository_materializations().len()
    );
    compiler_environment::verify(command, need)?;
    let environment = need
        .repository_environment()
        .ok_or_else(|| refused("missing_compiler_environment"))?;
    let demand = need
        .workspace_operations()
        .values()
        .next()
        .ok_or_else(|| refused("missing_rust_toolchain_request"))?;
    let expected = SourcePreparationNeeds::environment(environment.clone())
        .try_union(&SourcePreparationNeeds::repository_workspace_operation(
            demand.clone(),
        ))
        .map_err(|_| refused("toolchain_request_conflict"))?;
    if expected != *need || !pair.rust_request(command, demand) {
        return Err(refused("unexpected_toolchain_successor"));
    }
    rust_archive::verify(demand)
}

#[test]
fn locked_toolchain_pair_requires_a_missing_parent_and_no_credential_override() {
    use slug_bzlmod_v2::RepositoryEnvironmentEntry as Entry;
    let snapshot = |entries| RepositoryEnvironmentSnapshot::from_canonical(entries).unwrap();
    let home = Entry::new("HOME", HOME);
    let env = snapshot(vec![home.clone()]);
    let host = PathObservationNamespace::Host;
    let parent = (
        PathObservationDemand::new(
            host,
            NormalizedAbsolutePath::new(HOME).unwrap(),
            PathObservationOperation::DirectoryTraversal,
        ),
        PathObservationResult::DirectoryTraversal(PathOperationResult::Missing),
    );
    let missing = PathObservationEpoch::new([parent.clone()]).unwrap();
    assert!(verify_home(&env, &missing).is_ok());
    assert!(verify_home(&env, &PathObservationEpoch::empty()).is_err());
    for entries in [
        vec![],
        vec![Entry::new("HOME", "")],
        vec![Entry::new("HOME", "/other")],
        vec![home, Entry::new("NETRC", "")],
    ] {
        assert!(verify_home(&snapshot(entries), &missing).is_err());
    }
    for path in [HOME, "/__slug_module/.netrc"] {
        let key = PathObservationDemand::new(
            host,
            NormalizedAbsolutePath::new(path).unwrap(),
            PathObservationOperation::Lstat,
        );
        let row = (
            key,
            PathObservationResult::Lstat(PathOperationResult::Missing),
        );
        assert!(verify_home(&env, &PathObservationEpoch::new([row.clone()]).unwrap()).is_err());
        {
            assert!(
                verify_home(
                    &env,
                    &PathObservationEpoch::new([parent.clone(), row]).unwrap()
                )
                .is_err()
            );
        }
    }
}
