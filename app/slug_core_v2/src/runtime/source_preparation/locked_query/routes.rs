//! Stop at repository definitions. Loading a generated repository would also
//! demand the repository rule's file effects.
use std::sync::Arc;

use dice::DiceTransaction;
use slug_bzlmod_v2::HostCanonicalRepositoryRoute;
use slug_bzlmod_v2::HostSelectedExtensionOwner;
use slug_bzlmod_v2::RepoSpec;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;
use slug_loading_v2::HostCanonicalRepositoryApparentMappingObservationKey;
use slug_loading_v2::HostCanonicalRepositoryRouteObservationKey;
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathObservationEpoch;

// MODULE.bazel use_repo(crate, ...) and the sole Git spoke in Cargo.Bazel.lock.
const HUB: &str = "slug_crates";
const HTTP: &str = "slug_crates__protoc-bin-vendored-linux-x86_64-3.2.0";
const GIT: &str = "slug_crates__sorted_vector_map-0.2.1";
const IMPORTS: [(&str, &str); 9] = [
    (HUB, HUB),
    (
        "slug_protoc_linux_aarch64",
        "slug_crates__protoc-bin-vendored-linux-aarch_64-3.2.0",
    ),
    (
        "slug_protoc_linux_ppcle64",
        "slug_crates__protoc-bin-vendored-linux-ppcle_64-3.2.0",
    ),
    (
        "slug_protoc_linux_s390x",
        "slug_crates__protoc-bin-vendored-linux-s390_64-3.2.0",
    ),
    (
        "slug_protoc_linux_x86",
        "slug_crates__protoc-bin-vendored-linux-x86_32-3.2.0",
    ),
    ("slug_protoc_linux_x86_64", HTTP),
    (
        "slug_protoc_macos_aarch64",
        "slug_crates__protoc-bin-vendored-macos-aarch_64-3.2.0",
    ),
    (
        "slug_protoc_macos_x86_64",
        "slug_crates__protoc-bin-vendored-macos-x86_64-3.2.0",
    ),
    (
        "slug_protoc_windows_x86_64",
        "slug_crates__protoc-bin-vendored-win32-3.2.0",
    ),
];

fn targets(actual: &CanonicalRepoName, name: &str) -> bool {
    actual.as_str().strip_prefix("rules_rust++crate+") == Some(name)
}

// These observed roots join the owner's live attempt before its sole terminal
// selection. Propagate Needs unchanged to the command's retry gate.
pub(in crate::runtime::dice) async fn verify_routes(
    tx: &mut DiceTransaction,
    workspace: &NormalizedAbsolutePath,
    certificate: &HostSelectedExtensionOwnerCertificate,
    owner: &Arc<HostSelectedExtensionOwner>,
) -> Result<SourcePreparationOutcome<Vec<PathObservationEpoch>>, &'static str> {
    use SourcePreparationOutcome::Complete;
    use SourcePreparationOutcome::Need;

    let routes = [HUB, HTTP, GIT];
    let mut epochs = Vec::with_capacity(IMPORTS.len() + routes.len());
    for (alias, name) in IMPORTS {
        let key = HostCanonicalRepositoryApparentMappingObservationKey::new(
            workspace.clone(),
            CanonicalRepoName::root(),
            ApparentRepoName::new(alias).unwrap(),
        );
        let observed = match tx.compute(&key).await.map_err(|_| "root_mapping_compute")? {
            Need(need) => return Ok(Need(need)),
            Complete(value) => value.map_err(|_| "root_mapping_observation")?,
        };
        epochs.push(observed.observations().clone());
        let target = observed
            .result()
            .as_ref()
            .as_ref()
            .map_err(|_| "root_mapping")?
            .resolved_target()
            .ok_or("missing_root_import")?;
        if !targets(target, name)
            || !certificate
                .iter()
                .any(|(repo, _, internal, _)| repo == target && internal == name)
        {
            return Err("wrong_root_import");
        }
    }

    for name in routes {
        let (ordinal, (repo, spec, _, mapping)) = certificate
            .iter()
            .enumerate()
            .find(|(_, (_, _, internal, _))| *internal == name)
            .ok_or("missing_route_certificate")?;
        let key = HostCanonicalRepositoryRouteObservationKey::new(workspace.clone(), repo.clone());
        let observed = match tx.compute(&key).await.map_err(|_| "route_compute")? {
            Need(need) => return Ok(Need(need)),
            Complete(value) => value.map_err(|_| "route_observation")?,
        };
        epochs.push(observed.observations().clone());
        let route = observed
            .result()
            .as_ref()
            .as_ref()
            .map_err(|_| "crate_route")?;
        if !matches_route(route, workspace, owner, ordinal, name, spec)
            || route.view().canonical_repo() != repo
            || mapping.context_repo() != repo
            || !route
                .bzl_repository_mapping()
                .iter()
                .map(|(a, c)| (a, c))
                .eq(mapping.entries().iter())
        {
            return Err("wrong_crate_route");
        }
        if name == HUB {
            for spoke in [HTTP, GIT] {
                let apparent = ApparentRepoName::new(spoke).unwrap();
                if !route
                    .mapping_target(&apparent)
                    .is_some_and(|target| targets(target, spoke))
                {
                    return Err("wrong_hub_mapping");
                }
            }
        }
    }
    Ok(Complete(epochs))
}

fn matches_route(
    route: &HostCanonicalRepositoryRoute,
    workspace: &NormalizedAbsolutePath,
    owner: &Arc<HostSelectedExtensionOwner>,
    ordinal: usize,
    name: &str,
    spec: &RepoSpec,
) -> bool {
    let view = route.view();
    view.workspace() == workspace
        && targets(view.canonical_repo(), name)
        && view.mapping_context() == view.canonical_repo()
        && view.internal_name() == Some(name)
        && view.repo_spec() == Some(spec)
        && view
            .generated_effect_seed()
            .is_some_and(|seed| seed.owner() == owner && seed.ordinal() == ordinal)
}

#[tokio::test]
async fn locked_routes_reject_swapped_targets_ordinal_and_spec() {
    use slug_bzlmod_v2::RepoRuleId;
    use slug_identity_v2::CanonicalLabel;
    use starlark_map::small_map::SmallMap;

    let workspace = NormalizedAbsolutePath::new("/locked-route").unwrap();
    let owner = crate::runtime::generated_repository_definition::tests::selected_owner().await;
    let repo = CanonicalRepoName::new("rules_rust++crate+slug_crates").unwrap();
    assert!(!targets(&repo, HTTP));
    assert!(!targets(
        &CanonicalRepoName::new("other+slug_crates").unwrap(),
        HUB
    ));
    let mut spec = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@//:repo.bzl").unwrap(),
            rule_name: "repo".into(),
        },
        attributes: Arc::new(SmallMap::new()),
    };
    let route = HostCanonicalRepositoryRoute::generated(
        workspace.clone(),
        repo.clone(),
        owner.clone(),
        4,
        HUB,
        spec.clone(),
        repo,
        SmallMap::new(),
    )
    .unwrap();
    let matches =
        |ordinal, spec: &RepoSpec| matches_route(&route, &workspace, &owner, ordinal, HUB, spec);
    assert!(matches(4, &spec));
    assert!(!matches(3, &spec));
    spec.rule_id.rule_name = "other".into();
    assert!(!matches(4, &spec));
}
