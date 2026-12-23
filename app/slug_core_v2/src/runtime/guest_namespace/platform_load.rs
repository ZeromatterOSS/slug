//! The configured root asks for three metadata providers in the same
//! turn as the Python config reservation. Neither request is serviced here.
use slug_bzlmod_v2::HostSelectedExtensionOwnerKind;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RepoSpec;
use slug_workspace_v2::NeedPathObservations;

use super::registry_read::PLATFORMS_BUILD;
use super::*;

// The two direct .bzl reads are tracked separately by registry_read::Issued.
const PROVIDERS: [&str; 3] = [
    "licenses/providers/license_kind_info.bzl",
    "providers/package_attribute_info.bzl",
    "providers/package_metadata_info.bzl",
];
const CONFIG: &str = "@@rules_python+//python/private:internal_config_repo.bzl";

pub(super) fn build(command: &NativeDemandCommand<'_>) -> Result<(), NativeDemandSessionError> {
    let file = host_load::platform_file(command, PLATFORMS_BUILD.path)?;
    PLATFORMS_BUILD.verify(&command.path_observations, &file)
}

// MODULE.bazel.lock, @@rules_python+//python/extensions:config.bzl%config.
// This first call precedes all pypi_deps declarations.
fn config(spec: &RepoSpec) -> bool {
    spec.rule_id.bzl_file == CanonicalLabel::parse(CONFIG).unwrap()
        && spec.rule_id.rule_name == "internal_config_repo"
        && spec.attributes.len() == 2
        && matches!(spec.attributes.get("transition_setting_generators"), Some(Value::Map(m)) if m.is_empty())
        && matches!(spec.attributes.get("transition_settings"), Some(Value::Iterable(l)) if l.is_empty())
}

fn missing(
    epoch: &PathObservationEpoch,
    paths: &NeedPathObservations,
    key: &PathObservationDemand,
) -> bool {
    epoch.get(key).is_none() && paths.demands().binary_search(key).is_ok()
}

pub(super) fn pending(
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    let paths = need
        .path_observations()
        .ok_or_else(|| refused("missing_provider_paths"))?;
    let request = need
        .workspace_reservations()
        .values()
        .next()
        .ok_or_else(|| refused("missing_python_config"))?;
    let key = request.key();
    let expected = SourcePreparationNeeds::repository_workspace_reservation(request.clone())
        .try_union(&SourcePreparationNeeds::path(paths.clone()))
        .map_err(|_| refused("invalid_metadata_frontier"))?;
    if need != &expected
        || key.workspace() != command.runtime.repository_materializer.workspace()
        || key.owner().kind() != HostSelectedExtensionOwnerKind::ModuleExtension
        || key.owner().unique_name().as_str() != "rules_python++config"
        || key.repository().as_str() != "rules_python++config+rules_python_internal"
        || key.ordinal() != 0
        || !config(request.repo_spec())
    {
        return Err(refused("changed_python_config"));
    }
    for path in PROVIDERS {
        let key = Profile::PackageMetadata
            .issued_file(command, path)
            .map_err(refused)?;
        if !missing(&command.path_observations, paths, &key) {
            return Err(refused("unexpected_metadata_provider"));
        }
    }
    Ok(())
}

#[test]
fn locked_platform_metadata_stop_preserves_the_empty_transition_settings() {
    use slug_bzlmod_v2::RepoRuleId;
    use starlark_map::small_map::SmallMap;
    let mut spec = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse(CONFIG).unwrap(),
            rule_name: "internal_config_repo".into(),
        },
        attributes: Arc::new(SmallMap::from_iter([
            (
                compact_str::CompactString::new("transition_setting_generators"),
                Value::Map(Arc::default()),
            ),
            ("transition_settings".into(), Value::Iterable(Arc::from([]))),
        ])),
    };
    assert!(config(&spec));
    let mut other = spec.clone();
    other.rule_id.rule_name = "http_archive".into();
    assert!(!config(&other));
    Arc::make_mut(&mut spec.attributes).insert(
        "transition_settings".into(),
        Value::Iterable(Arc::new([Value::String("//:other".into())])),
    );
    assert!(!config(&spec));
}

#[test]
fn locked_platform_metadata_pending_provider_requires_a_fresh_same_generation_demand() {
    use slug_workspace_v2::PathObservationInstanceId;
    let demand = |id| {
        PathObservationDemand::new(
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(id)),
            NormalizedAbsolutePath::new("/repo/providers/package_attribute_info.bzl").unwrap(),
            PathObservationOperation::FileBytes,
        )
    };
    let key = demand(7);
    let paths = NeedPathObservations::singleton(key.clone());
    assert!(missing(&PathObservationEpoch::empty(), &paths, &key));
    assert!(!missing(&PathObservationEpoch::empty(), &paths, &demand(8)));
    let prior = PathObservationEpoch::new([(
        key.clone(),
        PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(&b"old"[..]))),
    )])
    .unwrap();
    assert!(!missing(&prior, &paths, &key));
}
