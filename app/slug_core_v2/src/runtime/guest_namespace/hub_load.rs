//! Prove the CLI BUILD consumed the hub issued in this command. The package
//! observation cannot supply new inputs to the configured query.
use slug_build_api_v2::ModuleSourceOrigin;
use slug_bzlmod_v2::OverrideAttributeKey;
use slug_bzlmod_v2::OverrideAttributeValue;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_loading_v2::BzlModuleIdentity;

use super::*;

const DEFS: &str = "defs.bzl";
const LABEL: &str = "@@rules_rust++crate+slug_crates//:defs.bzl";

fn invalid(reason: impl Into<String>) -> NativeDemandSessionError {
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 2,
        stage: "locked_hub_load",
        reason: reason.into(),
    }
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    hub: &RepositoryWorkspaceReservationDemand,
) -> Result<(), NativeDemandSessionError> {
    let key = hub.key();
    let Some(OverrideAttributeValue::Map(contents)) = hub.repo_spec().attributes.get("contents")
    else {
        return Err(invalid("missing_hub_contents"));
    };
    let Some(OverrideAttributeValue::String(defs)) =
        contents.get(&OverrideAttributeKey::String(DEFS.into()))
    else {
        return Err(invalid("missing_hub_defs"));
    };
    let bytes = defs.as_bytes();
    let demand = file_writer::issued_file(command, hub, DEFS)?;
    if !has_bytes(&command.path_observations, &demand, bytes) {
        return Err(invalid("missing_configured_hub_bytes"));
    }
    let package = RootPackageLoadObservationKey::new(
        key.workspace().clone(),
        PackagePath::parse("app/slug_cli_v2").unwrap(),
    );
    let observed = match tx
        .compute(&package)
        .await
        .map_err(|_| invalid("cli_package_compute"))?
    {
        SourcePreparationOutcome::Need(need) => {
            return Err(invalid(format!(
                "cli_package_need paths={} reservations={} operations={} materializations={}",
                need.path_observations().map_or(0, |p| p.demands().len()),
                need.workspace_reservations().len(),
                need.workspace_operations().len(),
                need.repository_materializations().len(),
            )));
        }
        SourcePreparationOutcome::Complete(value) => {
            value.map_err(|_| invalid("cli_package_observation"))?
        }
    };
    let loaded = observed
        .result()
        .as_ref()
        .as_ref()
        .map_err(|error| invalid(format!("cli_package_{}", error.diagnostic_stage())))?;
    if !loaded.targets.iter().any(|target| target.name == "slug") {
        return Err(invalid("missing_cli_target"));
    }
    check_load(
        &loaded.direct_load_roots,
        observed.observations(),
        &demand,
        bytes,
    )
    .map_err(invalid)
}

fn has_bytes(
    epoch: &PathObservationEpoch,
    demand: &PathObservationDemand,
    expected: &[u8],
) -> bool {
    matches!(epoch.get(demand).map(Arc::as_ref),
        Some(PathObservationResult::FileBytes(PathOperationResult::Present(actual))) if actual.as_ref() == expected)
}

fn check_load(
    direct: &[BzlModuleIdentity],
    epoch: &PathObservationEpoch,
    demand: &PathObservationDemand,
    expected: &[u8],
) -> Result<(), &'static str> {
    let label = CanonicalLabel::parse(LABEL).unwrap();
    let mut matches = direct.iter().filter(|module| module.label == label);
    let module = matches.next().ok_or("missing_direct_hub_load")?;
    if matches.next().is_some() {
        return Err("ambiguous_direct_hub_load");
    }
    // This multi-file hub exceeds the small generated-file origin envelope.
    // Its ordinary source reader retains the generation's logical path.
    if !matches!(&module.source, ModuleSourceOrigin::Workspace(path)
        if path.as_os_str() == demand.path().as_path().as_os_str())
    {
        return Err("foreign_direct_hub_origin");
    }
    if !module
        .repository_mapping
        .iter()
        .any(|(alias, target)| alias.as_str() == "slug_crates" && target == label.package().repo())
    {
        return Err("foreign_direct_hub_mapping");
    }
    has_bytes(epoch, demand, expected)
        .then_some(())
        .ok_or("changed_direct_hub_bytes")
}

#[test]
fn locked_hub_load_requires_the_direct_label_path_and_issued_bytes() {
    use slug_identity_v2::ApparentRepoName;
    use slug_workspace_v2::PathObservationInstanceId;

    let file = NormalizedAbsolutePath::new("/hub/defs.bzl").unwrap();
    let demand = |id| {
        PathObservationDemand::new(
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(id)),
            file.clone(),
            PathObservationOperation::FileBytes,
        )
    };
    let bytes = b"generated";
    let epoch = PathObservationEpoch::from_shared([(
        demand(1),
        Arc::new(PathObservationResult::FileBytes(
            PathOperationResult::Present(Arc::from(bytes.as_slice())),
        )),
    )])
    .unwrap();
    let label = CanonicalLabel::parse(LABEL).unwrap();
    let mut module = BzlModuleIdentity {
        repository_mapping: Arc::from([(
            ApparentRepoName::new("slug_crates").unwrap(),
            label.package().repo().clone(),
        )]),
        label,
        source: ModuleSourceOrigin::Workspace(file.as_path().to_owned()),
    };
    let check = |roots: &[BzlModuleIdentity], id, expected: &[u8]| {
        check_load(roots, &epoch, &demand(id), expected)
    };
    assert_eq!(check(std::slice::from_ref(&module), 1, bytes), Ok(()));
    assert!(check(&[], 1, bytes).is_err());
    assert!(check(&[module.clone(), module.clone()], 1, bytes).is_err());
    assert!(check(std::slice::from_ref(&module), 2, bytes).is_err());
    assert!(check(std::slice::from_ref(&module), 1, b"changed").is_err());
    module.source = ModuleSourceOrigin::Workspace("/old/defs.bzl".into());
    assert!(check(&[module], 1, bytes).is_err());
}
