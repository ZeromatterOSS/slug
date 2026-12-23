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

// The platforms BUILD loads can be requested alongside independent paths.
// Compare the entire frontier. Ordinary progress still receives it intact.
fn frontier(
    need: &SourcePreparationNeeds,
    profile: Profile,
) -> Result<&Arc<RepositoryMaterializationRequest>, &'static str> {
    let requests = need.repository_materializations();
    let request = requests.values().next().ok_or("no_materialization")?;
    if requests.len() != 1 || request.id.canonical_repo.as_str() != profile.repo() {
        return Err("unexpected_frontier");
    }
    let mut expected = SourcePreparationNeeds::repository(request.as_ref().clone());
    if let Some(paths) = need.path_observations()
        && profile == Profile::PackageMetadata
    {
        expected = expected
            .try_union(&SourcePreparationNeeds::path(paths.clone()))
            .map_err(|_| "unexpected_frontier")?;
    }
    if *need != expected {
        return Err("unexpected_frontier");
    }
    Ok(request)
}

pub(super) async fn admit(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    profile: Profile,
) -> Result<Arc<RepositoryMaterializationRequest>, NativeDemandSessionError> {
    let request = frontier(need, profile)
        .map_err(|reason| archive_refused(need.repository_materializations().len(), reason))?;
    admit_request(tx, command, request, profile).await?;
    report_registry(profile);
    Ok(request.clone())
}

// The Python caller authenticates the full mixed frontier and retains its
// sole archive request. Do not project a synthetic singleton for progress.
pub(super) async fn admit_license(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    request: &Arc<RepositoryMaterializationRequest>,
) -> Result<(), NativeDemandSessionError> {
    admit_request(tx, command, request, Profile::RulesLicense).await
}

fn archive_refused(count: usize, reason: &'static str) -> NativeDemandSessionError {
    eprintln!("SLUG_LOCKED_NEXT count={count} refused={reason}");
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 2,
        stage: "locked_next_repository",
        reason: reason.into(),
    }
}

async fn admit_request(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    request: &RepositoryMaterializationRequest,
    profile: Profile,
) -> Result<(), NativeDemandSessionError> {
    let refuse = |reason| archive_refused(1, reason);
    if &request.id.workspace != command.runtime.repository_materializer.workspace()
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
    Ok(())
}

pub(super) fn report_registry(profile: Profile) {
    let (module, version) = profile.module();
    let overlays = profile.overlay_count();
    eprintln!(
        "SLUG_LOCKED_REGISTRY repo={module} version={version} route=selected_registry overlays={overlays}"
    );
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
    if after == "PYTHON_PATHS" && need.workspace_reservations().len() == 2 {
        for demand in need.workspace_reservations().values() {
            eprintln!(
                "SLUG_LOCKED_PENDING_TOOLCHAIN repo={} ordinal={} rule={}",
                token(demand.key().repository().as_str()),
                demand.key().ordinal(),
                token(demand.repo_spec().rule_id.rule_name.as_str())
            );
        }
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

#[cfg(test)]
mod tests {
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;
    use slug_bzlmod_v2::RootModuleBootstrapRequest;
    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::NeedPathObservations;
    use slug_workspace_v2::NormalizedAbsolutePath;
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationNamespace;
    use slug_workspace_v2::PathObservationOperation;

    use super::*;

    fn archive(profile: Profile) -> SourcePreparationNeeds {
        SourcePreparationNeeds::repository(RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: NormalizedAbsolutePath::new("/workspace").unwrap(),
                canonical_repo: CanonicalRepoName::new(profile.repo()).unwrap(),
            },
            kind: Kind::Immutable,
            repo_spec: RepoSpec {
                rule_id: RepoRuleId {
                    bzl_file: CanonicalLabel::parse(
                        "@@bazel_tools//tools/build_defs/repo:http.bzl",
                    )
                    .unwrap(),
                    rule_name: "http_archive".into(),
                },
                attributes: Arc::default(),
            },
        })
    }

    fn paths() -> SourcePreparationNeeds {
        SourcePreparationNeeds::path(NeedPathObservations::singleton(PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new("/workspace/BUILD").unwrap(),
            PathObservationOperation::Lstat,
        )))
    }

    #[test]
    fn locked_platform_metadata_alone_allows_companion_paths() {
        for (profile, accepts_paths) in [
            (Profile::PackageMetadata, true),
            (Profile::RulesLicense, false),
            (Profile::Platforms, false),
            (Profile::RulesShell, false),
            (Profile::RulesCc, false),
            (Profile::Apple, false),
            (Profile::Protobuf, false),
            (Profile::RulesJava, false),
            (Profile::RulesPython, false),
            (Profile::RulesKotlin, false),
            (Profile::RulesSwift, false),
        ] {
            let one = archive(profile);
            let mixed = one.try_union(&paths()).unwrap();
            assert!(frontier(&one, profile).is_ok());
            assert!(frontier(&paths(), profile).is_err());
            assert_eq!(
                frontier(&mixed, profile).is_ok(),
                accepts_paths,
                "{profile:?}"
            );
        }
    }

    #[test]
    fn locked_platform_metadata_rejects_sibling_and_hidden_bootstrap() {
        let metadata = archive(Profile::PackageMetadata);
        let other = archive(Profile::RulesSwift);
        let both = metadata.try_union(&other).unwrap();
        let extra = SourcePreparationNeeds::root_module_bootstrap(RootModuleBootstrapRequest {
            workspace: NormalizedAbsolutePath::new("/workspace").unwrap(),
        });
        for (profile, sibling) in [
            (Profile::PackageMetadata, other),
            (Profile::RulesSwift, metadata),
        ] {
            assert!(frontier(&sibling, profile).is_err());
            for wrong in [&both, &archive(profile).try_union(&extra).unwrap()] {
                assert!(frontier(wrong, profile).is_err());
                assert!(frontier(&wrong.try_union(&paths()).unwrap(), profile).is_err());
            }
        }
    }
}
