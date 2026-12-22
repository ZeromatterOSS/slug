//! Bind the configured host platform's direct load to this command's two
//! materializations. The generated module coordinate alone has no instance.
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_loading_v2::BzlModuleIdentity;
use slug_loading_v2::HostPackageInventoryObservationKey;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::package::NativeToolchainTarget;

use super::*;
use crate::runtime::dice::source_preparation::locked_query::HOST_CONSTRAINTS;
use crate::runtime::dice::source_preparation::locked_query::HOST_REPO;

const CONSTRAINTS: &str = "constraints.bzl";

fn invalid(reason: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 2,
        stage: "locked_host_load",
        reason: reason.into(),
    }
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    reservation: &RepositoryWorkspaceReservationDemand,
) -> Result<(), NativeDemandSessionError> {
    let key = reservation.key();
    let constraints = generated_file(command, reservation)?;
    let host = CanonicalLabel::parse("@@platforms//host:host").unwrap();
    let archive = command
        .repository_results
        .entry_for_repository(host.package().repo())
        .ok_or_else(|| invalid("missing_platforms_archive"))?;
    let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
        generation_root,
        observation_instance,
        path_policy: RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive,
        ..
    }) = &archive.result
    else {
        return Err(invalid("unverified_platforms_archive"));
    };
    if command.issued_requests.get(&archive.request.id) != Some(&archive.request) {
        return Err(invalid("unissued_platforms_archive"));
    }
    registry_profile::verify(command, &archive.request).map_err(invalid)?;
    let build = PathObservationDemand::new(
        PathObservationNamespace::Materialization(*observation_instance),
        NormalizedAbsolutePath::new(generation_root.join("host/BUILD"))
            .map_err(|_| invalid("invalid_host_build_path"))?,
        PathObservationOperation::FileBytes,
    );
    // No auxiliary key can supply either read. Require both in the original
    // root's inputs before asking Loading how it interpreted the package.
    let build_bytes =
        host_inputs(&command.path_observations, &build, &constraints).map_err(invalid)?;
    let package =
        HostPackageInventoryObservationKey::new(key.workspace().clone(), host.package().clone());
    let observed = match tx
        .compute(&package)
        .await
        .map_err(|_| invalid("host_package_compute"))?
    {
        SourcePreparationOutcome::Need(_) => return Err(invalid("host_package_need")),
        SourcePreparationOutcome::Complete(value) => {
            value.map_err(|_| invalid("host_package_observation"))?
        }
    };
    let loaded = observed
        .result()
        .loaded()
        .map_err(|_| invalid("host_package_load"))?;
    if host_inputs(observed.observations(), &build, &constraints) != Ok(build_bytes) {
        return Err(invalid("foreign_host_load_bytes"));
    }
    let target = loaded
        .targets
        .iter()
        .find(|target| target.name == host.target().as_str())
        .ok_or_else(|| invalid("missing_host_target"))?;
    let PackageTargetKind::NativeToolchain(native) = &target.kind else {
        return Err(invalid("wrong_host_target"));
    };
    check_platform(&loaded.direct_load_roots, native).map_err(invalid)
}

fn generated_file(
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
) -> Result<PathObservationDemand, NativeDemandSessionError> {
    let key = demand.key();
    if key.repository().as_str() != HOST_REPO
        || key.ordinal() != 0
        || key.workspace() != command.runtime.repository_materializer.workspace()
    {
        return Err(invalid("foreign_host_slot"));
    }
    locked_query::verify_host_spec(demand.repo_spec()).map_err(invalid)?;
    let entry = command
        .repository_results
        .entry_for_repository(key.repository())
        .ok_or_else(|| invalid("missing_host_generation"))?;
    let issued = command
        .issued_requests
        .get(&entry.request.id)
        .ok_or_else(|| invalid("unissued_host_generation"))?;
    if !Arc::ptr_eq(issued, &entry.request)
        && !command.repository_requests_equal(issued, &entry.request)?
    {
        return Err(invalid("changed_host_request"));
    }
    let RepositoryMaterializationKind::GeneralWorkspace(realization) = &entry.request.kind else {
        return Err(invalid("wrong_host_kind"));
    };
    let reservation = realization.reservation();
    let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
        generation_root,
        observation_instance,
        source_identity,
        path_policy: RepositoryMaterializationPathPolicy::GenerationRoot,
    }) = &entry.result
    else {
        return Err(invalid("unsealed_host_generation"));
    };
    if !demand.matches(reservation)
        || entry.request.validate_general_workspace_binding().is_err()
        || command.current_workspace_epoch().lease() != Some(reservation.lease())
        || *observation_instance != reservation.instance()
        || generation_root.as_os_str() != reservation.display_root().as_path().as_os_str()
        || source_identity != realization.source_identity()
    {
        return Err(invalid("foreign_host_generation"));
    }
    if !realization.final_state().entry(CONSTRAINTS).is_some_and(|file| {
        file.mode() == 0o755 && matches!(file.node(), RepositoryWorkspaceNode::File(body) if body.equals_slice(HOST_CONSTRAINTS))
    }) {
        return Err(invalid("changed_host_constraints"));
    }
    Ok(PathObservationDemand::new(
        PathObservationNamespace::Materialization(*observation_instance),
        NormalizedAbsolutePath::new(generation_root.join(CONSTRAINTS))
            .map_err(|_| invalid("invalid_constraints_path"))?,
        PathObservationOperation::FileBytes,
    ))
}

fn host_inputs<'a>(
    epoch: &'a PathObservationEpoch,
    build: &PathObservationDemand,
    constraints: &PathObservationDemand,
) -> Result<&'a [u8], &'static str> {
    let bytes = |demand: &PathObservationDemand| match epoch.get(demand)?.as_ref() {
        PathObservationResult::FileBytes(PathOperationResult::Present(bytes)) => {
            Some(bytes.as_ref())
        }
        _ => None,
    };
    if bytes(constraints) != Some(HOST_CONSTRAINTS) {
        return Err("missing_configured_constraints");
    }
    bytes(build).ok_or("missing_configured_host_build")
}

fn check_platform(
    direct: &[BzlModuleIdentity],
    native: &NativeToolchainTarget,
) -> Result<(), &'static str> {
    let [module] = direct else {
        return Err("wrong_host_load_count");
    };
    let repo = module.label.package().repo();
    if repo.as_str() != HOST_REPO
        || !module.label.package().package().as_str().is_empty()
        || module.label.target().as_str() != CONSTRAINTS
        || module.source.generated_file_coordinate() != Some((repo, Path::new(CONSTRAINTS)))
    {
        return Err("foreign_host_load");
    }
    let NativeToolchainTarget::Platform { constraint_values } = native else {
        return Err("not_a_platform");
    };
    if constraint_values.as_ref()
        != [
            CanonicalLabel::parse("@@platforms//cpu:x86_64").unwrap(),
            CanonicalLabel::parse("@@platforms//os:linux").unwrap(),
        ]
    {
        return Err("wrong_host_constraints");
    }
    Ok(())
}

#[test]
fn locked_host_load_requires_both_live_generations_and_exact_constraints_bytes() {
    use slug_workspace_v2::PathObservationInstanceId;

    let read = |id, path| {
        PathObservationDemand::new(
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(id)),
            NormalizedAbsolutePath::new(path).unwrap(),
            PathObservationOperation::FileBytes,
        )
    };
    let build = read(1, "/archive/host/BUILD");
    let constraints = read(2, "/host/constraints.bzl");
    let observe = |body: &[u8]| {
        let file = |bytes: &[u8]| {
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(bytes)))
        };
        PathObservationEpoch::new([
            (build.clone(), file(b"build")),
            (constraints.clone(), file(body)),
        ])
        .unwrap()
    };
    let epoch = observe(HOST_CONSTRAINTS);
    assert_eq!(
        host_inputs(&epoch, &build, &constraints),
        Ok(b"build".as_slice())
    );
    assert!(host_inputs(&epoch, &read(3, "/archive/host/BUILD"), &constraints).is_err());
    assert!(host_inputs(&epoch, &build, &read(3, "/host/constraints.bzl")).is_err());
    assert!(host_inputs(&observe(b"changed"), &build, &constraints).is_err());
}

#[test]
fn locked_host_load_requires_generated_direct_root_and_ordered_constraints() {
    use slug_build_api_v2::ModuleSourceOrigin;
    let label = |s: &str| CanonicalLabel::parse(s).unwrap();
    let mut module = BzlModuleIdentity {
        label: label("@@platforms+host_platform+host_platform//:constraints.bzl"),
        source: ModuleSourceOrigin::Workspace("/stale/constraints.bzl".into()),
        repository_mapping: Arc::from([]),
    };
    let cpu = label("@@platforms//cpu:x86_64");
    let os = label("@@platforms//os:linux");
    let platform = |values: [CanonicalLabel; 2]| NativeToolchainTarget::Platform {
        constraint_values: Arc::from(values),
    };
    let host = platform([cpu.clone(), os.clone()]);
    assert!(check_platform(std::slice::from_ref(&module), &host).is_err());
    let generated = |repo, path: &str| {
        ModuleSourceOrigin::generated_repository_file(repo, Arc::new(path.into())).unwrap()
    };
    let repo = module.label.package().repo().clone();
    module.source = generated(repo.clone(), CONSTRAINTS);
    let direct = std::slice::from_ref(&module);
    assert_eq!(check_platform(direct, &host), Ok(()));
    assert!(check_platform(&[], &host).is_err());
    assert!(check_platform(&[module.clone(), module.clone()], &host).is_err());
    assert!(check_platform(direct, &platform([os.clone(), cpu])).is_err());
    assert!(
        check_platform(
            direct,
            &platform([label("@@platforms//cpu:aarch64"), os.clone()])
        )
        .is_err()
    );
    assert!(check_platform(direct, &NativeToolchainTarget::ToolchainType).is_err());
    module.source = generated(repo, "other.bzl");
    assert!(check_platform(std::slice::from_ref(&module), &host).is_err());
    module.source = generated(os.package().repo().clone(), CONSTRAINTS);
    assert!(check_platform(&[module], &host).is_err());
}
