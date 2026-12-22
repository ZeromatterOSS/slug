//! Authenticate the configured root's Python hub without granting its
//! interpreter repositories or the separate UV registration.
use slug_bzlmod_v2::HostSelectedRegistrationPatterns;
use slug_bzlmod_v2::HostSelectedRegistrationPatternsObservationKey;

use super::super::registry_read::BaseFile;
use super::super::registry_read::PYTHON_FILES;
use super::*;
use crate::runtime::dice::source_preparation::locked_query::PYTHON_HUB_REPO as REPO;

const HUB: &str = "pythons_hub";
const EXTENSION: &str = "@@rules_python+//python/extensions:python.bzl";
const RULE: &str = "@@rules_python+//python/private:pythons_hub.bzl";
const HUB_FILE: BaseFile = BaseFile {
    path: "python/private/pythons_hub.bzl",
    len: 6_940,
    sha256: "1283d5a20719ce62c320237a4574c04c7ea3e6e42621113e3869348e08a3cd13",
};

fn refused(reason: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 2,
        stage: "locked_python_registration",
        reason: reason.into(),
    }
}

pub(in super::super) async fn verify<'a>(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &'a SourcePreparationNeeds,
) -> Result<&'a RepositoryWorkspaceReservationDemand, NativeDemandSessionError> {
    let demand = reservation(need).ok_or_else(|| refused("expected_single_reservation"))?;
    let key = demand.key();
    let rule = &demand.repo_spec().rule_id;
    let epoch = command.current_workspace_epoch();
    if key.workspace() != command.runtime.repository_materializer.workspace()
        || key.repository().as_str() != REPO
        || key.owner().kind() != HostSelectedExtensionOwnerKind::ModuleExtension
        || key.owner().unique_name().as_str() != "rules_python++python"
        || rule.bzl_file != CanonicalLabel::parse(RULE).unwrap()
        || rule.rule_name != "hub_repo"
        || !matches!(demand.find_in(epoch), Ok(None))
        || epoch.transcripts().is_some_and(|rows| {
            rows.iter()
                .any(|row| row.reservation().repository() == key.repository())
        })
        || command
            .repository_results
            .entry_for_repository(key.repository())
            .is_some()
    {
        return Err(refused("unexpected_python_reservation"));
    }

    let patterns = HostSelectedRegistrationPatternsObservationKey::new(key.workspace().clone());
    let Ok(SourcePreparationOutcome::Complete(Ok(patterns))) = tx.compute(&patterns).await else {
        return Err(refused("registration_observation"));
    };
    let selected = patterns
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| refused("registration_error"))?;
    registration(selected).map_err(refused)?;

    // Loading derives this route from the unique owner-certificate row.
    // Compare its actual ordinal and entire RepoSpec, without guessing a
    // position from the order of the MODULE imports.
    let route = HostCanonicalRepositoryRouteObservationKey::new(
        key.workspace().clone(),
        key.repository().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(observed))) = tx.compute(&route).await else {
        return Err(refused("route_observation"));
    };
    let route = observed
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| refused("route"))?;
    if !matches_route(route, demand, HUB) {
        return Err(refused("changed_route"));
    }
    let owner = HostSelectedExtensionOwnerInputsObservationKey::new(
        key.workspace().clone(),
        key.owner().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(inputs))) = tx.compute(&owner).await else {
        return Err(refused("owner_observation"));
    };
    let owner = inputs
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| refused("owner"))?;
    let request = owner.request();
    let HostSelectedExtensionDefinitionSource::Selected { definition, .. } = request.source()
    else {
        return Err(refused("unexpected_owner_source"));
    };
    let module = definition.view();
    let profile = Profile::RulesPython;
    let (label, symbol, context, mapping) = request.parts();
    let (unique, namespace, _, overrides) = request.namespace_parts();
    let alias = ApparentRepoName::new(HUB).unwrap();
    let imports = request.validation_parts().0.iter().map(|import| {
        let (local, generated, _) = import.parts();
        (local, generated)
    });
    let archive = command
        .repository_results
        .entry_for_repository(context)
        .ok_or_else(|| refused("missing_owner_archive"))?;
    if owner.owner() != key.owner()
        || unique != key.owner().unique_name()
        || namespace != context
        || !overrides.is_empty()
        || !python_extension(label, symbol, imports)
        || context.as_str() != profile.repo()
        || mapping.get(&alias) != Some(key.repository())
        || module.canonical_repo() != context
        || module.kind() != HostCanonicalSelectedModuleKind::SelectedRegistry
        || !matches!(
            module.identity(),
            HostCanonicalSelectedModuleIdentity::Module {
                name: "rules_python",
                normalized_version: "1.7.0"
            }
        )
        || module.associated_module_metadata() != profile.module()
        || module.repo_spec() != Some(&archive.request.repo_spec)
    {
        return Err(refused("unexpected_owner_definition"));
    }
    // Both extension reads have already been witnessed on original path
    // retries. The rule definition must also belong to that same generation.
    for file in PYTHON_FILES.iter().chain([&HUB_FILE]) {
        let path = profile.issued_file(command, file.path).map_err(refused)?;
        declaration(&path, &command.path_observations, observed.observations())
            .ok_or_else(|| refused("missing_python_declaration"))?;
        file.verify(&command.path_observations, &path)?;
    }
    Ok(demand)
}

pub(in super::super) fn registration(
    selected: &HostSelectedRegistrationPatterns,
) -> Result<(), &'static str> {
    let alias = ApparentRepoName::new(HUB).unwrap();
    registered(selected.toolchains().map(|row| {
        (
            row.mapping_context().as_str(),
            row.raw_pattern(),
            row.mapping_target(&alias).map(|repo| repo.as_str()),
        )
    }))
    .then_some(())
    .ok_or("wrong_python_registration")
}

// rules_python 1.7.0 MODULE.bazel:39-61,455. The UV registration is a
// distinct later wildcard and supplies no evidence for the Python hub.
fn registered<'a>(rows: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>) -> bool {
    let mut rows = rows.filter(|(context, _, _)| *context == "rules_python+");
    matches!(rows.next(), Some((_, "@pythons_hub//:all", Some(REPO))))
        && rows.map(|(_, pattern, _)| pattern).eq(["@uv//:all"])
}

fn python_extension<'a>(
    label: &CanonicalLabel,
    symbol: &str,
    imports: impl Iterator<Item = (&'a str, &'a str)>,
) -> bool {
    symbol == "python"
        && label == &CanonicalLabel::parse(EXTENSION).unwrap()
        && imports
            .filter(|(local, generated)| *local == HUB || *generated == HUB)
            .eq([(HUB, HUB)])
}

#[test]
fn locked_python_registration_requires_the_selected_mapped_hub_before_uv() {
    let row = ("rules_python+", "@pythons_hub//:all", Some(REPO));
    let uv = ("rules_python+", "@uv//:all", Some(REPO));
    assert!(registered([row, uv].into_iter()));
    assert!(!registered([uv, row].into_iter()));
    assert!(!registered([row, row, uv].into_iter()));
    for changed in [
        ("", row.1, row.2),
        (row.0, "@pythons_hub//:*", row.2),
        (row.0, row.1, Some("rules_python++uv+uv")),
        (row.0, row.1, None),
    ] {
        assert!(!registered([changed, uv].into_iter()));
    }
}

#[test]
fn locked_python_registration_distinguishes_the_public_extension_and_private_rule() {
    let public = CanonicalLabel::parse(EXTENSION).unwrap();
    let rule = CanonicalLabel::parse(RULE).unwrap();
    let hub = (HUB, HUB);
    let other = ("python", "python_versions");
    assert!(python_extension(
        &public,
        "python",
        [hub, other].into_iter()
    ));
    assert!(!python_extension(&rule, "python", [hub].into_iter()));
    assert!(!python_extension(&public, "hub_repo", [hub].into_iter()));
    for imports in [
        [hub, hub],
        [(HUB, "other"), other],
        [("other", HUB), other],
        [hub, ("other", HUB)],
    ] {
        assert!(!python_extension(&public, "python", imports.into_iter()));
    }
    check_reservation_route(REPO, HUB, 12, RULE, "hub_repo");
}
