//! Follow rules_java's toolchain package into its generated compatibility
//! module. Only the original query may acquire any of the four inputs.
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_loading_v2::BzlModuleIdentity;
use slug_loading_v2::HostPackageInventoryObservationKey;

use super::registry_read::BaseFile;
use super::registry_read::JAVA_BUILD;
use super::*;
use crate::runtime::dice::source_preparation::locked_query::JAVA_PROXY_REPO;

const PROXY: &str = "proxy.bzl";
const ALIAS: BaseFile = BaseFile {
    path: "toolchains/java_toolchain_alias.bzl",
    len: 3937,
    sha256: "56f84699c33ebd2e871615b30bcab4ae5a824cfab78e0dd80afc7e1fbf92e510",
};
const COMMON: BaseFile = BaseFile {
    path: "java/common/java_common.bzl",
    len: 727,
    sha256: "2848c3ac4f305d2b2d4c96dc2daa2828b1031ee0c0764515ecdebc8f125bdb71",
};

pub(super) fn pending(
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
) -> Result<PathObservationDemand, NativeDemandSessionError> {
    let transcript = demand
        .find_in(command.current_workspace_epoch())
        .ok()
        .flatten()
        .ok_or_else(|| refused("missing_java_proxy_slot"))?;
    let slot = transcript.reservation();
    if slot.repository().as_str() != JAVA_PROXY_REPO || slot.ordinal() != 0 {
        return Err(refused("foreign_java_proxy_slot"));
    }
    let file = PathObservationDemand::new(
        PathObservationNamespace::Materialization(slot.instance()),
        NormalizedAbsolutePath::new(slot.display_root().as_path().join(PROXY))
            .map_err(|_| refused("invalid_java_proxy_path"))?,
        PathObservationOperation::FileBytes,
    );
    if command.path_observations.get(&file).is_some() {
        return Err(refused("reused_java_proxy"));
    }
    Ok(file)
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    reservation: &RepositoryWorkspaceReservationDemand,
    pending: &PathObservationDemand,
) -> Result<(), NativeDemandSessionError> {
    let proxy = file_writer::issued_file(command, reservation, PROXY)?;
    if &proxy != pending {
        return Err(refused("changed_java_proxy_slot"));
    }
    let Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) =
        command.path_observations.get(&proxy).map(Arc::as_ref)
    else {
        return Err(refused("missing_java_proxy_read"));
    };
    locked_query::verify_java_proxy(bytes).map_err(refused)?;
    let archive = |file: &BaseFile| -> Result<_, NativeDemandSessionError> {
        let key = Profile::RulesJava
            .issued_file(command, file.path)
            .map_err(refused)?;
        file.verify(&command.path_observations, &key)?;
        Ok(key)
    };
    let reads = [
        archive(&JAVA_BUILD)?,
        archive(&ALIAS)?,
        archive(&COMMON)?,
        proxy,
    ];
    let label = CanonicalLabel::parse("@@rules_java+//toolchains:all").unwrap();
    let package = HostPackageInventoryObservationKey::new(
        reservation.key().workspace().clone(),
        label.package().clone(),
    );
    let SourcePreparationOutcome::Complete(Ok(observed)) = tx
        .compute(&package)
        .await
        .map_err(|_| refused("java_package_compute"))?
    else {
        return Err(refused("java_package_observation"));
    };
    if reads
        .iter()
        .any(|key| observed.observations().get(key) != command.path_observations.get(key))
    {
        return Err(refused("foreign_java_proxy_read"));
    }
    let package = observed
        .result()
        .loaded()
        .map_err(|_| refused("java_package_load"))?;
    if !loads(&package.direct_load_roots, &package.reachable_loads) {
        return Err(refused("wrong_java_proxy_load"));
    }
    Ok(())
}

fn unique<'a>(modules: &'a [BzlModuleIdentity], label: &str) -> Option<&'a BzlModuleIdentity> {
    let label = CanonicalLabel::parse(label).unwrap();
    let mut matching = modules.iter().filter(|m| m.label == label);
    let module = matching.next()?;
    matching.next().is_none().then_some(module)
}

fn loads(direct: &[BzlModuleIdentity], reachable: &[BzlModuleIdentity]) -> bool {
    // Both pinned importers have a single load. The package closure is
    // deduplicated, so another root can have reached java_common first.
    let alias = "@@rules_java+//toolchains:java_toolchain_alias.bzl";
    let Some(root) = unique(direct, alias) else {
        return false;
    };
    let Some(common) = unique(reachable, "@@rules_java+//java/common:java_common.bzl") else {
        return false;
    };
    let Some(proxy) = unique(
        reachable,
        "@@rules_java++compatibility_proxy+compatibility_proxy//:proxy.bzl",
    ) else {
        return false;
    };
    let java = root.label.package().repo();
    let generated = proxy.label.package().repo();
    unique(reachable, alias) == Some(root)
        && root.source.archive_coordinate() == Some((java, Path::new(ALIAS.path)))
        && common.source.archive_coordinate() == Some((java, Path::new(COMMON.path)))
        && proxy.source.generated_file_coordinate() == Some((generated, Path::new(PROXY)))
        && common
            .repository_mapping
            .iter()
            .any(|(name, repo)| name.as_str() == "compatibility_proxy" && repo == generated)
        && proxy
            .repository_mapping
            .iter()
            .any(|(name, repo)| name.as_str() == "rules_java" && repo == java)
}

#[test]
fn locked_java_proxy_load_requires_the_archive_imports_and_both_mappings() {
    use slug_build_api_v2::ModuleSourceOrigin;
    use slug_identity_v2::ApparentRepoName;
    use slug_identity_v2::CanonicalRepoName;

    let java = CanonicalRepoName::new("rules_java+").unwrap();
    let generated = CanonicalRepoName::new(JAVA_PROXY_REPO).unwrap();
    let archive = |label, file: BaseFile| BzlModuleIdentity {
        label: CanonicalLabel::parse(label).unwrap(),
        source: ModuleSourceOrigin::registry_archive(java.clone(), Arc::new(file.path.into()))
            .unwrap(),
        repository_mapping: Arc::from([(
            ApparentRepoName::new("compatibility_proxy").unwrap(),
            generated.clone(),
        )]),
    };
    let root = archive("@@rules_java+//toolchains:java_toolchain_alias.bzl", ALIAS);
    let common = archive("@@rules_java+//java/common:java_common.bzl", COMMON);
    let proxy = BzlModuleIdentity {
        label: CanonicalLabel::parse(
            "@@rules_java++compatibility_proxy+compatibility_proxy//:proxy.bzl",
        )
        .unwrap(),
        source: ModuleSourceOrigin::generated_repository_file(
            generated.clone(),
            Arc::new(PROXY.into()),
        )
        .unwrap(),
        repository_mapping: Arc::from([(ApparentRepoName::new("rules_java").unwrap(), java)]),
    };
    let direct = std::slice::from_ref(&root);
    let all = [common, proxy, root.clone()];
    assert!(loads(direct, &all));
    assert!(!loads(&[], &all));
    assert!(!loads(direct, &all[1..]));
    assert!(!loads(direct, &[all[0].clone(), root.clone()]));
    for index in [0, 1] {
        let mut changed = all.clone();
        changed[index].repository_mapping = Arc::from([]);
        assert!(!loads(direct, &changed));
        let mut stale = all.clone();
        stale[index].source = ModuleSourceOrigin::Workspace("/stale/proxy.bzl".into());
        assert!(!loads(direct, &stale));
    }
    let mut duplicate = all.to_vec();
    duplicate.push(all[1].clone());
    assert!(!loads(direct, &duplicate));
}
