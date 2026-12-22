//! Authenticate the sole host_platform_repo call before granting its writer.
//! Both observations must already be complete in the configured attempt.
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::HostCanonicalRepositoryRoute;
use slug_bzlmod_v2::HostCanonicalSelectedModuleKind;
use slug_bzlmod_v2::HostSelectedExtensionDefinitionSource;
use slug_bzlmod_v2::HostSelectedExtensionOwnerInputsObservationKey;
use slug_bzlmod_v2::HostSelectedExtensionOwnerKind;
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_identity_v2::ApparentRepoName;
use slug_loading_v2::HostCanonicalRepositoryRouteObservationKey;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;

use super::NativeDemandCommand;
use super::NativeDemandSessionError;
use crate::runtime::dice::source_preparation::locked_query::HOST_REPO;
use crate::runtime::dice::source_preparation::locked_query::verify_host_spec;

const NAME: &str = "host_platform";
// platforms 1.1.0, host/extension.bzl in the verified release archive.
const EXTENSION_SHA: &str = "b7686f14f3dc03f586299247aa30b3eeb85da03ee02d8b7fca0b273c82ae56fb";

fn refused(reason: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 2,
        stage: "locked_host_reservation",
        reason: reason.into(),
    }
}

fn reservation(need: &SourcePreparationNeeds) -> Option<&RepositoryWorkspaceReservationDemand> {
    let reservations = need.workspace_reservations();
    let one = reservations.values().next()?;
    (reservations.len() == 1
        && *need == SourcePreparationNeeds::repository_workspace_reservation(one.clone()))
    .then_some(one.as_ref())
}

fn matches_route(
    route: &HostCanonicalRepositoryRoute,
    demand: &RepositoryWorkspaceReservationDemand,
) -> bool {
    let key = demand.key();
    let view = route.view();
    view.workspace() == key.workspace()
        && view.canonical_repo() == key.repository()
        && view.mapping_context() == key.repository()
        && view.internal_name() == Some(NAME)
        && view.repo_spec() == Some(demand.repo_spec().as_ref())
        && view
            .generated_effect_seed()
            .is_some_and(|seed| seed.owner() == key.owner() && seed.ordinal() == key.ordinal())
        && route.mapping_target(&ApparentRepoName::new(NAME).unwrap()) == Some(key.repository())
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    let demand = reservation(need).ok_or_else(|| refused("expected_single_reservation"))?;
    let key = demand.key();
    let epoch = command.current_workspace_epoch();
    if key.workspace() != command.runtime.repository_materializer.workspace()
        || key.repository().as_str() != HOST_REPO
        || key.owner().kind() != HostSelectedExtensionOwnerKind::ModuleExtension
        || key.owner().unique_name().as_str() != "platforms+host_platform"
        || key.ordinal() != 0
    {
        return Err(refused("unexpected_host_slot"));
    }
    verify_host_spec(demand.repo_spec()).map_err(refused)?;
    if !matches!(demand.find_in(epoch), Ok(None))
        || epoch.transcripts().is_some_and(|rows| {
            rows.iter()
                .any(|row| row.reservation().repository() == key.repository())
        })
        || command
            .repository_results
            .entry_for_repository(key.repository())
            .is_some()
    {
        return Err(refused("reused_host_reservation"));
    }
    let route_key = HostCanonicalRepositoryRouteObservationKey::new(
        key.workspace().clone(),
        key.repository().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(observed))) = tx.compute(&route_key).await else {
        return Err(refused("host_route_observation"));
    };
    let route = observed
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| refused("host_route"))?;
    if !matches_route(route, demand) {
        return Err(refused("changed_host_route"));
    }

    // The rule ID pins the defining file. Check the extension export and
    // selected module from the actual owner, independently of its unique name.
    let owner_key = HostSelectedExtensionOwnerInputsObservationKey::new(
        key.workspace().clone(),
        key.owner().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(owner))) = tx.compute(&owner_key).await else {
        return Err(refused("host_owner_observation"));
    };
    let owner = owner
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| refused("host_owner"))?;
    let (label, symbol, context, _) = owner.request().parts();
    let HostSelectedExtensionDefinitionSource::Selected { definition, .. } =
        owner.request().source()
    else {
        return Err(refused("unexpected_host_source"));
    };
    let module = definition.view();
    if owner.owner() != key.owner()
        || label != &demand.repo_spec().rule_id.bzl_file
        || symbol != NAME
        || context != label.package().repo()
        || module.canonical_repo() != context
        || module.kind() != HostCanonicalSelectedModuleKind::SelectedRegistry
        || module.associated_module_metadata() != ("platforms", "1.1.0")
    {
        return Err(refused("unexpected_host_definition"));
    }
    let entry = command
        .repository_results
        .entry_for_repository(context)
        .ok_or_else(|| refused("missing_platforms"))?;
    let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
        generation_root,
        observation_instance,
        path_policy: VerifiedSelectedRegistryArchive,
        ..
    }) = &entry.result
    else {
        return Err(refused("unverified_platforms"));
    };
    if module.repo_spec() != Some(&entry.request.repo_spec)
        || command.issued_requests.get(&entry.request.id) != Some(&entry.request)
    {
        return Err(refused("foreign_platforms"));
    }
    let file = PathObservationDemand::new(
        PathObservationNamespace::Materialization(*observation_instance),
        NormalizedAbsolutePath::new(generation_root.join("host/extension.bzl"))
            .map_err(|_| refused("invalid_platforms_root"))?,
        PathObservationOperation::FileBytes,
    );
    let bytes = declaration(&file, &command.path_observations, observed.observations())
        .ok_or_else(|| refused("missing_host_declaration"))?;
    if bytes.len() != 2620 || hex::encode(Sha256::digest(bytes)) != EXTENSION_SHA {
        return Err(refused("changed_host_declaration"));
    }
    Ok(())
}

fn declaration<'a>(
    file: &PathObservationDemand,
    current: &'a PathObservationEpoch,
    observed: &PathObservationEpoch,
) -> Option<&'a [u8]> {
    let result = current.get(file)?;
    let PathObservationResult::FileBytes(PathOperationResult::Present(bytes)) = result.as_ref()
    else {
        return None;
    };
    (observed.get(file) == Some(result)).then_some(bytes.as_ref())
}

#[test]
fn locked_host_reservation_requires_an_unmixed_request_and_exact_route() {
    use std::sync::Arc;

    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;
    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::NeedPathObservations;
    use starlark_map::small_map::SmallMap;

    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let owner = crate::runtime::dice::physical_root_owner_for_test();
    let repo = CanonicalRepoName::new(HOST_REPO).unwrap();
    let spec = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@platforms//host:extension.bzl").unwrap(),
            rule_name: "host_platform_repo".into(),
        },
        attributes: Arc::default(),
    };
    let slot = RepositoryWorkspaceStableKey::new(workspace.clone(), owner.clone(), repo.clone(), 0)
        .unwrap();
    let demand =
        RepositoryWorkspaceReservationDemand::new(Arc::new(slot), Arc::new(spec.clone())).unwrap();
    let one = SourcePreparationNeeds::repository_workspace_reservation(Arc::new(demand));
    let mixed = one
        .try_union(&SourcePreparationNeeds::path(
            NeedPathObservations::singleton(PathObservationDemand::new(
                PathObservationNamespace::Host,
                workspace.clone(),
                PathObservationOperation::Lstat,
            )),
        ))
        .unwrap();
    assert!(reservation(&mixed).is_none());
    let demand = reservation(&one).unwrap();
    let route = |ordinal, internal, spec| {
        HostCanonicalRepositoryRoute::generated(
            workspace.clone(),
            repo.clone(),
            owner.clone(),
            ordinal,
            internal,
            spec,
            repo.clone(),
            SmallMap::from_iter([(ApparentRepoName::new(NAME).unwrap(), repo.clone())]),
        )
        .unwrap()
    };
    assert!(matches_route(&route(0, NAME, spec.clone()), demand));
    assert!(!matches_route(&route(1, NAME, spec.clone()), demand));
    assert!(!matches_route(&route(0, "other", spec.clone()), demand));
    let mut changed = spec;
    changed.rule_id.rule_name = "other".into();
    assert!(!matches_route(&route(0, NAME, changed), demand));
}

#[test]
fn locked_host_declaration_needs_same_generation_and_bytes_on_both_sides() {
    use std::sync::Arc;

    use slug_workspace_v2::PathObservationInstanceId;

    let file = |id| {
        PathObservationDemand::new(
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(id)),
            NormalizedAbsolutePath::new("/platforms/host/extension.bzl").unwrap(),
            PathObservationOperation::FileBytes,
        )
    };
    let epoch = |id, bytes: &[u8]| {
        PathObservationEpoch::new([(
            file(id),
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(bytes))),
        )])
        .unwrap()
    };
    let current = epoch(1, b"source");
    assert_eq!(
        declaration(&file(1), &current, &epoch(1, b"source")),
        Some(b"source".as_slice())
    );
    assert!(declaration(&file(1), &current, &epoch(2, b"source")).is_none());
    assert!(declaration(&file(1), &current, &epoch(1, b"changed")).is_none());
}
