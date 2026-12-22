//! Authenticate each singleton reservation before granting its writer.
//! All observations must already be complete in the configured attempt.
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
use slug_identity_v2::CanonicalLabel;
use slug_loading_v2::HostCanonicalRepositoryRouteObservationKey;
use slug_loading_v2::HostSelectedExtensionOwnerCertificateObservationKey;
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
use crate::runtime::dice::source_preparation::locked_query::TOOLCHAINS_ORDINAL;
use crate::runtime::dice::source_preparation::locked_query::TOOLCHAINS_REPO;
use crate::runtime::dice::source_preparation::locked_query::verify_host_spec;
use crate::runtime::dice::source_preparation::locked_query::verify_toolchains_spec;

const NAME: &str = "host_platform";
const TOOLCHAINS: &str = "rust_toolchains";

#[derive(Clone, Copy)]
enum Selection {
    Host,
    Toolchains,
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
    name: &str,
) -> bool {
    let key = demand.key();
    let view = route.view();
    view.workspace() == key.workspace()
        && view.canonical_repo() == key.repository()
        && view.mapping_context() == key.repository()
        && view.internal_name() == Some(name)
        && view.repo_spec() == Some(demand.repo_spec().as_ref())
        && view
            .generated_effect_seed()
            .is_some_and(|seed| seed.owner() == key.owner() && seed.ordinal() == key.ordinal())
        && route.mapping_target(&ApparentRepoName::new(name).unwrap()) == Some(key.repository())
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::Host).await
}

pub(super) async fn verify_toolchains(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    verify_selected(tx, command, need, Selection::Toolchains).await
}

async fn verify_selected(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    selection: Selection,
) -> Result<(), NativeDemandSessionError> {
    let refused =
        |reason: &'static str| NativeDemandSessionError::SelectedExtensionCheckpointRefused {
            ordinal: 2,
            stage: match selection {
                Selection::Host => "locked_host_reservation",
                Selection::Toolchains => "locked_toolchains_reservation",
            },
            reason: reason.into(),
        };
    let (repo, name, unique, ordinal) = match selection {
        Selection::Host => (HOST_REPO, NAME, "platforms+host_platform", 0),
        Selection::Toolchains => (
            TOOLCHAINS_REPO,
            TOOLCHAINS,
            "rules_rust++rust",
            TOOLCHAINS_ORDINAL,
        ),
    };
    let demand = reservation(need).ok_or_else(|| refused("expected_single_reservation"))?;
    let key = demand.key();
    let epoch = command.current_workspace_epoch();
    if key.workspace() != command.runtime.repository_materializer.workspace()
        || key.repository().as_str() != repo
        || key.owner().kind() != HostSelectedExtensionOwnerKind::ModuleExtension
        || key.owner().unique_name().as_str() != unique
        || key.ordinal() != ordinal
    {
        return Err(refused("unexpected_reservation_slot"));
    }
    match selection {
        Selection::Host => verify_host_spec(demand.repo_spec()),
        Selection::Toolchains => verify_toolchains_spec(demand.repo_spec()),
    }
    .map_err(refused)?;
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
        return Err(refused("reused_reservation"));
    }
    let route_key = HostCanonicalRepositoryRouteObservationKey::new(
        key.workspace().clone(),
        key.repository().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(observed))) = tx.compute(&route_key).await else {
        return Err(refused("route_observation"));
    };
    let route = observed
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| refused("route"))?;
    if !matches_route(route, demand, name) {
        return Err(refused("changed_route"));
    }

    // The rule ID pins the defining file. Check the extension export and
    // selected module from the actual owner, independently of its unique name.
    let owner_key = HostSelectedExtensionOwnerInputsObservationKey::new(
        key.workspace().clone(),
        key.owner().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(inputs))) = tx.compute(&owner_key).await else {
        return Err(refused("owner_observation"));
    };
    let owner = inputs
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| refused("owner"))?;
    let (label, symbol, context, _) = owner.request().parts();
    let HostSelectedExtensionDefinitionSource::Selected { definition, .. } =
        owner.request().source()
    else {
        return Err(refused("unexpected_owner_source"));
    };
    let module = definition.view();
    let (metadata, extension) = match selection {
        Selection::Host => (
            ("platforms", "1.1.0"),
            label == &demand.repo_spec().rule_id.bzl_file && symbol == NAME,
        ),
        Selection::Toolchains => (("rules_rust", "0.73.0"), rust_extension(label, symbol)),
    };
    if owner.owner() != key.owner()
        || !extension
        || context != label.package().repo()
        || module.canonical_repo() != context
        || module.kind() != HostCanonicalSelectedModuleKind::SelectedRegistry
        || module.associated_module_metadata() != metadata
    {
        return Err(refused("unexpected_owner_definition"));
    }
    let entry = command
        .repository_results
        .entry_for_repository(context)
        .ok_or_else(|| refused("missing_owner_archive"))?;
    let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
        generation_root,
        observation_instance,
        path_policy: VerifiedSelectedRegistryArchive,
        ..
    }) = &entry.result
    else {
        return Err(refused("unverified_owner_archive"));
    };
    if module.repo_spec() != Some(&entry.request.repo_spec)
        || command.issued_requests.get(&entry.request.id) != Some(&entry.request)
    {
        return Err(refused("foreign_owner_archive"));
    }
    let check_file = |path: &str, len: usize, sha: &str| {
        let file = PathObservationDemand::new(
            PathObservationNamespace::Materialization(*observation_instance),
            NormalizedAbsolutePath::new(generation_root.join(path))
                .map_err(|_| refused("invalid_owner_root"))?,
            PathObservationOperation::FileBytes,
        );
        let bytes = declaration(&file, &command.path_observations, observed.observations())
            .ok_or_else(|| refused("missing_declaration"))?;
        if bytes.len() != len || hex::encode(Sha256::digest(bytes)) != sha {
            return Err(refused("changed_declaration"));
        }
        Ok(())
    };
    if matches!(selection, Selection::Host) {
        return check_file(
            "host/extension.bzl",
            2620,
            "b7686f14f3dc03f586299247aa30b3eeb85da03ee02d8b7fca0b273c82ae56fb",
        );
    }
    // The reviewed root in tools/v2_oracle/bootstrap_dep_info.py pins the
    // explicit rustfmt nightly and all six tool archive digests.
    let root = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(key.workspace().as_path().join("MODULE.bazel")).unwrap(),
        PathObservationOperation::FileBytes,
    );
    let bytes = declaration(&root, &command.path_observations, inputs.observations())
        .ok_or_else(|| refused("missing_root_module"))?;
    if bytes.len() != 2780
        || hex::encode(Sha256::digest(bytes))
            != "144c59f5f145825c4c91f0d20df19fca8abf525175974a0a1f760bacbb8ccfdd"
    {
        return Err(refused("changed_root_module"));
    }
    check_file(
        "rust/extensions.bzl",
        17554,
        "442d1ed351f8237ab1081ba43582ceb032fd218d4d6d083896bdaeb3a4040b78",
    )?;
    check_file(
        "rust/private/repository_utils.bzl",
        41175,
        "1fead25a1ef03f25802d0277addd6857b0abf4115c339b87ee4c5e5c7f476b23",
    )?;
    verify_toolchains_row(tx, route, demand)
        .await
        .map_err(refused)
}

async fn verify_toolchains_row(
    tx: &mut dice::DiceTransaction,
    route: &HostCanonicalRepositoryRoute,
    demand: &RepositoryWorkspaceReservationDemand,
) -> Result<(), &'static str> {
    // rust/private/repositories.bzl declares a tools/proxy pair per
    // registration, then the hub. Compare the final row in declaration order.
    let key = demand.key();
    let certificate = HostSelectedExtensionOwnerCertificateObservationKey::new(
        key.workspace().clone(),
        key.owner().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(certified))) = tx.compute(&certificate).await
    else {
        return Err("toolchains_certificate_observation");
    };
    let certificate = certified
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| "toolchains_certificate")?;
    let mut rows = certificate.iter();
    let Some((repo, spec, internal, mapping)) = rows.nth(TOOLCHAINS_ORDINAL) else {
        return Err("missing_toolchains_row");
    };
    if rows.len() != 0
        || repo != key.repository()
        || spec != demand.repo_spec().as_ref()
        || internal != TOOLCHAINS
        || mapping.context_repo() != repo
        || !route
            .bzl_repository_mapping()
            .iter()
            .map(|(a, c)| (a, c))
            .eq(mapping.entries().iter())
    {
        return Err("changed_toolchains_certificate");
    }
    Ok(())
}

fn rust_extension(label: &CanonicalLabel, symbol: &str) -> bool {
    symbol == "rust"
        && label == &CanonicalLabel::parse("@@rules_rust+//rust:extensions.bzl").unwrap()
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
    check_reservation_route(
        HOST_REPO,
        NAME,
        0,
        "@@platforms//host:extension.bzl",
        "host_platform_repo",
    );
}

#[cfg(test)]
fn check_reservation_route(canonical: &str, name: &str, slot: usize, bzl: &str, rule: &str) {
    use std::sync::Arc;

    use slug_bzlmod_v2::OverrideAttributeValue;
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::NeedPathObservations;
    use starlark_map::small_map::SmallMap;

    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let owner = crate::runtime::dice::physical_root_owner_for_test();
    let repo = CanonicalRepoName::new(canonical).unwrap();
    let spec = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse(bzl).unwrap(),
            rule_name: rule.into(),
        },
        attributes: Arc::default(),
    };
    let key =
        RepositoryWorkspaceStableKey::new(workspace.clone(), owner.clone(), repo.clone(), slot)
            .unwrap();
    let demand =
        RepositoryWorkspaceReservationDemand::new(Arc::new(key), Arc::new(spec.clone())).unwrap();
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
            SmallMap::from_iter([(ApparentRepoName::new(name).unwrap(), repo.clone())]),
        )
        .unwrap()
    };
    let matches =
        |ordinal, internal, spec| matches_route(&route(ordinal, internal, spec), demand, name);
    assert!(matches(slot, name, spec.clone()));
    assert!(!matches(slot + 1, name, spec.clone()));
    assert!(!matches(slot, "other", spec.clone()));
    let mut extra = spec.clone();
    extra.attributes = Arc::new(SmallMap::from_iter([(
        compact_str::CompactString::new("extra"),
        OverrideAttributeValue::None,
    )]));
    assert!(!matches(slot, name, extra));
    let mut changed = spec;
    changed.rule_id.rule_name = "other".into();
    assert!(!matches(slot, name, changed));
}

#[test]
fn locked_toolchains_reservation_distinguishes_extension_rule_and_export() {
    let extension = CanonicalLabel::parse("@@rules_rust+//rust:extensions.bzl").unwrap();
    let bzl = "@@rules_rust+//rust/private:repository_utils.bzl";
    let rule = CanonicalLabel::parse(bzl).unwrap();
    assert!(rust_extension(&extension, "rust"));
    assert!(!rust_extension(&rule, "rust"));
    assert!(!rust_extension(&extension, "rust_host_tools"));
    assert!(!rust_extension(&extension, "toolchain_repository_hub"));
    check_reservation_route(
        TOOLCHAINS_REPO,
        TOOLCHAINS,
        TOOLCHAINS_ORDINAL,
        bzl,
        "toolchain_repository_hub",
    );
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
