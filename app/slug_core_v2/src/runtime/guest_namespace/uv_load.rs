//! The no-version UV hub registers a single incompatible toolchain. Only
//! inspect the package and source observations of the original configured root.
use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_loading_v2::AttributeProvenance::Default;
use slug_loading_v2::AttributeProvenance::Explicit;
use slug_loading_v2::BzlModuleIdentity;
use slug_loading_v2::CoercedAttributeValue as Value;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::package::NativeToolchainTarget;

use super::registry_read::BaseFile;
use super::*;
use crate::runtime::dice::source_preparation::locked_query::UV_BUILD;
use crate::runtime::dice::source_preparation::locked_query::UV_REPO;

// rules_python 1.7.0 python/uv/private/uv.bzl:285–299. The generated
// BUILD loads this macro, whose sole load defines UV_TOOLCHAIN_TYPE.
const HUB: BaseFile = BaseFile {
    path: "python/uv/private/toolchains_hub.bzl",
    len: 2791,
    sha256: "f6a32094b6c3ad199413d776049becfe0f5b3116b7ade57f05f69ea6f83420ff",
};
const TYPES: BaseFile = BaseFile {
    path: "python/uv/private/toolchain_types.bzl",
    len: 885,
    sha256: "af3f8e8d4d8d1724495a54e85f5c89bc9c64b3f29ee30a6ad5bbea3d010a40e0",
};

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
    pending: &PathObservationDemand,
) -> Result<(), NativeDemandSessionError> {
    if demand.key().repository().as_str() != UV_REPO || demand.key().ordinal() != 0 {
        return Err(refused("foreign_uv_slot"));
    }
    let read = |file: &BaseFile| -> Result<_, NativeDemandSessionError> {
        let key = Profile::RulesPython
            .issued_file(command, file.path)
            .map_err(refused)?;
        file.verify(&command.path_observations, &key)?;
        Ok(key)
    };
    let sources = [read(&HUB)?, read(&TYPES)?];
    let inventory = toolchain_load::registered_package_with_read(
        tx,
        command,
        demand,
        "BUILD.bazel",
        |file, bytes| {
            if file != pending || bytes != UV_BUILD {
                return Err("changed_uv_build");
            }
            Ok(())
        },
        host_reservation::python::uv_registration,
    )
    .await?;
    let loaded = inventory
        .result()
        .loaded()
        .map_err(|_| refused("uv_package_load"))?;
    if sources
        .iter()
        .any(|key| inventory.observations().get(key) != command.path_observations.get(key))
        || !loads(&loaded.direct_load_roots, &loaded.reachable_loads)
    {
        return Err(refused("wrong_uv_load"));
    }

    let [row] = loaded.targets.as_slice() else {
        return Err(refused("unexpected_uv_inventory"));
    };
    let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
        toolchain_type,
        implementation,
        exec_compatible_with,
        target_compatible_with,
        use_target_platform_constraints,
        target_settings,
    }) = &row.kind
    else {
        return Err(refused("wrong_uv_target_kind"));
    };
    if exec_compatible_with.provenance() != Default
        || !exec_compatible_with.value().is_empty()
        || use_target_platform_constraints.provenance() != Default
        || *use_target_platform_constraints.value()
        || target_compatible_with.provenance() != Explicit
        || target_settings.provenance() != Explicit
        || !declaration(
            &row.name,
            toolchain_type,
            implementation,
            target_compatible_with.value(),
            target_settings.value(),
        )
    {
        return Err(refused("changed_uv_declaration"));
    }
    Ok(())
}

fn label(text: &str) -> CanonicalLabel {
    CanonicalLabel::parse(text).unwrap()
}

fn loads(direct: &[BzlModuleIdentity], reachable: &[BzlModuleIdentity]) -> bool {
    let ([root], [hub, types]) = (direct, reachable) else {
        return false;
    };
    root == hub
        && hub.label == label("@@rules_python+//python/uv/private:toolchains_hub.bzl")
        && types.label == label("@@rules_python+//python/uv/private:toolchain_types.bzl")
        && hub.source.archive_coordinate()
            == Some((hub.label.package().repo(), Path::new(HUB.path)))
        && types.source.archive_coordinate()
            == Some((types.label.package().repo(), Path::new(TYPES.path)))
}

fn declaration(
    name: &str,
    ty: &CanonicalLabel,
    implementation: &CanonicalLabel,
    target: &[CanonicalLabel],
    settings: &Value,
) -> bool {
    name == "00_uv_toolchain_none"
        && ty == &label("@@rules_python+//python/uv:uv_toolchain_type")
        && implementation == &label("@@rules_python+//python:none")
        && target == [label("@@platforms//:incompatible")]
        && settings == &Value::label_list([])
}

#[test]
fn locked_uv_load_requires_the_direct_macro_and_its_archive_type() {
    use slug_build_api_v2::ModuleSourceOrigin;

    let module = |name: &str, file: BaseFile| {
        let label = label(name);
        let source = ModuleSourceOrigin::registry_archive(
            label.package().repo().clone(),
            Arc::new(file.path.into()),
        )
        .unwrap();
        BzlModuleIdentity {
            label,
            source,
            repository_mapping: Arc::from([]),
        }
    };
    let closure = [
        module("@@rules_python+//python/uv/private:toolchains_hub.bzl", HUB),
        module(
            "@@rules_python+//python/uv/private:toolchain_types.bzl",
            TYPES,
        ),
    ];
    let root = &closure[..1];
    assert!(loads(root, &closure));
    assert!(!loads(&closure, &closure));
    assert!(!loads(root, root));
    let mut changed = closure.clone();
    changed[1].source = changed[0].source.clone();
    assert!(!loads(root, &changed));
}

#[test]
fn locked_uv_declaration_requires_incompatible_none_with_empty_settings() {
    let ty = label("@@rules_python+//python/uv:uv_toolchain_type");
    let none = label("@@rules_python+//python:none");
    let incompatible = [label("@@platforms//:incompatible")];
    let empty = Value::label_list([]);
    let check = |implementation, target: &[CanonicalLabel], settings| {
        declaration(
            "00_uv_toolchain_none",
            &ty,
            implementation,
            target,
            settings,
        )
    };
    assert!(check(&none, &incompatible, &empty));
    assert!(!check(&ty, &incompatible, &empty));
    assert!(!check(&none, &[], &empty));
    assert!(!check(&none, &[label("@@platforms//os:linux")], &empty));
    assert!(!check(
        &none,
        &incompatible,
        &Value::label_list(incompatible.clone())
    ));
}
