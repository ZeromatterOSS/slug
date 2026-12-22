//! Inspect the configured query's pending request without issuing it. The
//! caller must drain the transaction and refresh inputs before acquisition.
use std::sync::Arc;

use slug_bzlmod_v2::HostCanonicalRepositoryRoute;
use slug_bzlmod_v2::HostCanonicalRepositoryRouteKind as Route;
use slug_bzlmod_v2::HostCanonicalRepositorySourceInput;
use slug_bzlmod_v2::HostCanonicalSelectedModuleIdentity as Module;
use slug_bzlmod_v2::HostRepositorySourceInputDispositionView as Disposition;
use slug_bzlmod_v2::RepositoryMaterializationKind as Kind;
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_bzlmod_v2::host_canonical_repository_source_input;
use slug_loading_v2::HostCanonicalRepositoryRouteObservationKey;

use super::NativeDemandCommand;
use super::NativeDemandSessionError;
use super::refused;
use super::registry_profile::Profile;

fn token(text: &str) -> &str {
    if (1..=160).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    {
        text
    } else {
        "redacted"
    }
}

pub(super) async fn admit(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    profile: Profile,
) -> Result<Arc<RepositoryMaterializationRequest>, NativeDemandSessionError> {
    let workspace = command.runtime.repository_materializer.workspace();
    let requests = need.repository_materializations();
    let first = requests.values().next();
    let refuse = |reason: &'static str| {
        eprintln!("SLUG_LOCKED_NEXT count={} refused={reason}", requests.len());
        NativeDemandSessionError::SelectedExtensionCheckpointRefused {
            ordinal: 2,
            stage: "locked_next_repository",
            reason: reason.into(),
        }
    };
    let request = first.ok_or_else(|| refuse("no_materialization"))?;
    if requests.len() != 1
        || *need != SourcePreparationNeeds::repository(request.as_ref().clone())
        || &request.id.workspace != workspace
        || request.id.canonical_repo.as_str() != profile.repo()
    {
        return Err(refuse("unexpected_frontier"));
    }
    if command.issued_requests.contains_key(&request.id)
        || command.reusable_requests.contains_key(&request.id)
        || command
            .repository_results
            .entry_for_repository(&request.id.canonical_repo)
            .is_some()
    {
        return Err(refuse("reused_registry_request"));
    }
    verified_source(tx, command, request, profile)
        .await
        .map_err(refuse)?;
    let (module, version) = profile.module();
    let overlays = if profile == Profile::Platforms { 3 } else { 0 };
    eprintln!(
        "SLUG_LOCKED_REGISTRY repo={module} version={version} route=selected_registry overlays={overlays}"
    );
    Ok(request.clone())
}

// Both a new registry request and a snapshot of an issued archive must
// project the same pinned rule, workspace and selected module mapping.
pub(super) async fn verified_source(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    request: &RepositoryMaterializationRequest,
    profile: Profile,
) -> Result<HostCanonicalRepositorySourceInput, &'static str> {
    profile.verify(command, request)?;
    let key = HostCanonicalRepositoryRouteObservationKey::new(
        request.id.workspace.clone(),
        request.id.canonical_repo.clone(),
    );
    let observed = match tx.compute(&key).await.map_err(|_| "route_compute")? {
        SourcePreparationOutcome::Need(_) => return Err("route_need"),
        SourcePreparationOutcome::Complete(value) => value.map_err(|_| "route_observation")?,
    };
    let route = observed
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| "route_error")?;
    verify_route(route, request, profile)
}

fn verify_route(
    route: &HostCanonicalRepositoryRoute,
    request: &RepositoryMaterializationRequest,
    profile: Profile,
) -> Result<HostCanonicalRepositorySourceInput, &'static str> {
    let view = route.view();
    if view.workspace() != &request.id.workspace
        || view.canonical_repo() != &request.id.canonical_repo
        || view.mapping_context() != view.canonical_repo()
        || view.repo_spec() != Some(&request.repo_spec)
    {
        return Err("route_mismatch");
    }
    let (module, version) = profile.module();
    if view.kind() != Route::SelectedRegistry
        || !matches!(request.kind, Kind::Immutable)
        || view.canonical_repo().as_str() != profile.repo()
        || !matches!(view.selected_module_identity(),
            Some(Module::Module { name, normalized_version })
                if name == module && normalized_version == version)
        || view.associated_module_metadata() != Some((module, version))
    {
        return Err("registry_identity");
    }
    let projected = host_canonical_repository_source_input(Arc::new(route.clone()), None)
        .map_err(|_| "selected_projection")?;
    if !matches!(projected.view().disposition(), Disposition::Request(expected) if expected.as_ref() == request)
    {
        return Err("selected_mismatch");
    }
    Ok(projected)
}

// Report only the configured root's request. Do not add a diagnostic
// computation or advance the next repository.
pub(super) fn report_frontier(
    need: &SourcePreparationNeeds,
    after: &'static str,
) -> Result<(), NativeDemandSessionError> {
    let requests = need.repository_materializations();
    if need.selected_extension_process_request().is_some()
        || !need.repository_executes().is_empty()
        || !need.selected_extension_downloads().is_empty()
        || requests
            .keys()
            .any(|id| id.canonical_repo.as_str() == "platforms")
    {
        return Err(refused("unexpected_registry_successor"));
    }
    let first = requests.values().next();
    let repo = first.map_or("none", |r| token(r.id.canonical_repo.as_str()));
    let kind = match first.map(|r| &r.kind) {
        None => "none",
        Some(Kind::Immutable) => "immutable",
        Some(Kind::Local { .. }) => "local",
        Some(Kind::GeneralWorkspace(_)) => "workspace",
        Some(Kind::GeneratedFileEffects(_)) => "generated_files",
        Some(Kind::GeneratedFilesystemEffects(_)) => "generated_filesystem",
    };
    let rule = first.map_or("none", |r| token(r.repo_spec.rule_id.rule_name.as_str()));
    let reservation = need
        .workspace_reservations()
        .keys()
        .next()
        .map_or("none", |key| token(key.repository().as_str()));
    eprintln!(
        "SLUG_LOCKED_{after}_STOP repo={repo} kind={kind} rule={rule} materializations={} reservation={reservation} reservations={} operations={} paths={}",
        requests.len(),
        need.workspace_reservations().len(),
        need.workspace_operations().len(),
        need.path_observations().map_or(0, |p| p.demands().len()),
    );
    Ok(())
}

#[test]
fn locked_next_repository_limits_diagnostic_tokens() {
    assert_eq!(
        token("rules_rust++crate+slug_crates"),
        "rules_rust++crate+slug_crates"
    );
    for value in ["", "a\nb", "key=value", "/private/root", &"x".repeat(161)] {
        assert_eq!(token(value), "redacted");
    }
}
