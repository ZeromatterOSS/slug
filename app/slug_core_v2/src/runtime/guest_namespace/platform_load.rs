//! The configured root asks for three metadata providers in the same
//! turn as the Python config reservation. Verify the path turn without
//! taking ownership of the workspace.
use slug_bzlmod_v2::HostSelectedExtensionOwnerKind;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RepoSpec;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_workspace_v2::NeedPathObservations;

use super::registry_read::BaseFile;
use super::registry_read::PLATFORMS_BUILD;
use super::*;

// package_metadata 0.0.3, after stripping supply-chain-0.0.3/metadata.
// Both direct modules load the same package_attribute_info.bzl.
const PROVIDERS: &[BaseFile; 3] = &[
    BaseFile {
        path: "licenses/providers/license_kind_info.bzl",
        len: 849,
        sha256: "68d2d4904cdcbf58d9da68ebf973f86921da1c17459186253a73e53158c43e54",
    },
    BaseFile {
        path: "providers/package_attribute_info.bzl",
        len: 1_130,
        sha256: "49f45f6fd77af89b35d6128fb2cfc86536b78f6210a917b1fd19f6997348e9f7",
    },
    BaseFile {
        path: "providers/package_metadata_info.bzl",
        len: 900,
        sha256: "9837cc4fd540a2a228a5065e9df5aa13089aac4aa744f75b15bbcc8e253fa190",
    },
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

pub(super) fn pending<'a>(
    command: &NativeDemandCommand<'_>,
    need: &'a SourcePreparationNeeds,
) -> Result<&'a Arc<RepositoryWorkspaceReservationDemand>, NativeDemandSessionError> {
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
    for file in PROVIDERS {
        let key = provider_key(command, file)?;
        if !missing(&command.path_observations, paths, &key) {
            return Err(refused("unexpected_metadata_provider"));
        }
    }
    Ok(request)
}

fn provider_key(
    command: &NativeDemandCommand<'_>,
    file: &BaseFile,
) -> Result<PathObservationDemand, NativeDemandSessionError> {
    Profile::PackageMetadata
        .issued_file(command, file.path)
        .map_err(refused)
}

pub(super) struct Providers {
    request: Arc<RepositoryWorkspaceReservationDemand>,
    namespace: PathObservationNamespace,
}

pub(super) async fn prepare(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<Providers, NativeDemandSessionError> {
    let request = pending(command, need)?;
    host_reservation::verify_python_slot(tx, command, request).await?;
    Ok(Providers {
        request: request.clone(),
        namespace: provider_key(command, &PROVIDERS[0])?.namespace(),
    })
}

impl Providers {
    pub(super) fn reservation(&self) -> &Arc<RepositoryWorkspaceReservationDemand> {
        &self.request
    }

    pub(super) fn verify(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<(), NativeDemandSessionError> {
        if !host_reservation::unused(command, &self.request) {
            return Err(refused("used_python_config"));
        }
        build(command)?;
        // The retained Issued witness separately rechecks the archive root
        // and both direct modules. Each pending key was absent at prepare.
        for file in PROVIDERS {
            let key = provider_key(command, file)?;
            fulfilled(self.namespace, &command.path_observations, &key, file)?;
        }
        Ok(())
    }
}

fn fulfilled(
    namespace: PathObservationNamespace,
    epoch: &PathObservationEpoch,
    key: &PathObservationDemand,
    file: &BaseFile,
) -> Result<(), NativeDemandSessionError> {
    if key.namespace() != namespace {
        return Err(refused("changed_metadata_generation"));
    }
    file.verify(epoch, key)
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

#[test]
fn locked_metadata_providers_require_present_pinned_bytes_in_the_pending_generation() {
    use slug_workspace_v2::PathObservationInstanceId;

    let file = BaseFile {
        path: "providers/package_attribute_info.bzl",
        len: 3,
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    };
    let namespace =
        |id| PathObservationNamespace::Materialization(PathObservationInstanceId::new(id));
    let key = PathObservationDemand::new(
        namespace(7),
        NormalizedAbsolutePath::new(format!("/repo/{}", file.path)).unwrap(),
        PathObservationOperation::FileBytes,
    );
    let epoch = |bytes: &[u8]| {
        PathObservationEpoch::new([(
            key.clone(),
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(bytes))),
        )])
        .unwrap()
    };
    let valid = epoch(b"abc");
    assert!(fulfilled(namespace(7), &valid, &key, &file).is_ok());
    assert!(fulfilled(namespace(8), &valid, &key, &file).is_err());
    assert!(fulfilled(namespace(7), &epoch(b"abd"), &key, &file).is_err());
    assert!(fulfilled(namespace(7), &PathObservationEpoch::empty(), &key, &file).is_err());
}
