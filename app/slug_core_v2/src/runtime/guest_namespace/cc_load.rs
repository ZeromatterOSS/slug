//! The rules_cc wildcard declares two toolchains. Their implementation
//! labels must resolve, but this check never loads the compiler repository.
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;
use slug_loading_v2::AttributeProvenance;
use slug_loading_v2::BzlModuleIdentity;
use slug_loading_v2::CoercedAttributeValue;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::package::NativeToolchainTarget;

use super::*;
use crate::runtime::dice::source_preparation::locked_query::CC_REPO;
use crate::runtime::dice::source_preparation::locked_query::HOST_REPO;

const WILDCARD: &str = "@local_config_cc_toolchains//:all";
const COMPILERS: &str = "rules_cc++cc_configure_extension+local_config_cc";
const CONSTRAINTS: &str = "host/constraints.bzl";
// platforms 1.1.0, including the final blank line.
const REEXPORT: &[u8] =
    br#"load("@host_platform//:constraints.bzl", _host_constraints = "HOST_CONSTRAINTS")

HOST_CONSTRAINTS = _host_constraints

"#;

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    reservation: &RepositoryWorkspaceReservationDemand,
) -> Result<(), NativeDemandSessionError> {
    if reservation.key().repository().as_str() != CC_REPO || reservation.key().ordinal() != 0 {
        return Err(refused("foreign_cc_slot"));
    }
    // The archive re-export and generated module must both be present in
    // the original configured command before either witness runs.
    let archive = host_load::platform_file(command, CONSTRAINTS)?;
    let host = file_writer::sealed_file(
        command,
        &CanonicalRepoName::new(HOST_REPO).unwrap(),
        "constraints.bzl",
        |slot| {
            slot.ordinal() == 0
                && slot.owner().unique_name().as_str() == "platforms+host_platform"
                && locked_query::verify_host_spec(slot.expected_repo_spec()).is_ok()
        },
    )?;
    if host_load::host_inputs(&command.path_observations, &archive, &host) != Ok(REEXPORT) {
        return Err(refused("missing_configured_cc_constraints"));
    }
    let inventory = toolchain_load::registered_package(
        tx,
        command,
        reservation,
        "BUILD",
        locked_query::verify_cc_build,
        |selected| {
            let hub = ApparentRepoName::new("local_config_cc_toolchains").unwrap();
            let sibling = ApparentRepoName::new("local_config_cc").unwrap();
            registration(selected.toolchains().map(|row| {
                (
                    row.mapping_context().as_str(),
                    row.raw_pattern(),
                    row.mapping_target(&hub).map(|repo| repo.as_str()),
                    row.mapping_target(&sibling).map(|repo| repo.as_str()),
                )
            }))
            .then_some(())
            .ok_or("wrong_cc_registration")
        },
    )
    .await?;
    if host_load::host_inputs(inventory.observations(), &archive, &host) != Ok(REEXPORT) {
        return Err(refused("foreign_cc_constraints"));
    }
    let loaded = inventory
        .result()
        .loaded()
        .map_err(|_| refused("cc_package_load"))?;
    if !loads(&loaded.direct_load_roots, &loaded.reachable_loads) {
        return Err(refused("wrong_cc_constraints_load"));
    }
    if loaded.targets.len() != 2 {
        return Err(refused("unexpected_cc_inventory"));
    }
    for (index, target) in loaded.targets.iter().enumerate() {
        let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
            toolchain_type,
            implementation,
            exec_compatible_with,
            target_compatible_with,
            use_target_platform_constraints,
            target_settings,
        }) = &target.kind
        else {
            return Err(refused("wrong_cc_target_kind"));
        };
        if exec_compatible_with.provenance() != AttributeProvenance::Explicit
            || target_compatible_with.provenance() != AttributeProvenance::Explicit
            || *use_target_platform_constraints.value()
            || use_target_platform_constraints.provenance() != AttributeProvenance::Default
            || target_settings.provenance() != AttributeProvenance::Default
            || target_settings.value() != &CoercedAttributeValue::label_list([])
            || !declaration(
                index,
                &target.name,
                toolchain_type,
                implementation,
                exec_compatible_with.value(),
                target_compatible_with.value(),
            )
        {
            return Err(refused("changed_cc_declaration"));
        }
    }
    Ok(())
}

fn registration<'a>(
    rows: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>, Option<&'a str>)>,
) -> bool {
    rows.filter(|(owner, pattern, ..)| *owner == "rules_cc+" && *pattern == WILDCARD)
        .map(|(_, _, hub, sibling)| (hub, sibling))
        .eq([(Some(CC_REPO), Some(COMPILERS))])
}

fn loads(direct: &[BzlModuleIdentity], reachable: &[BzlModuleIdentity]) -> bool {
    let ([root], [first, generated]) = (direct, reachable) else {
        return false;
    };
    root == first
        && root.label == label("@@platforms//host:constraints.bzl")
        && root.source.archive_coordinate()
            == Some((root.label.package().repo(), Path::new(CONSTRAINTS)))
        && host_load::host_module(generated)
}

fn label(text: &str) -> CanonicalLabel {
    CanonicalLabel::parse(text).unwrap()
}

fn declaration(
    index: usize,
    name: &str,
    ty: &CanonicalLabel,
    implementation: &CanonicalLabel,
    exec: &[CanonicalLabel],
    target: &[CanonicalLabel],
) -> bool {
    let linux = [
        label("@@platforms//cpu:x86_64"),
        label("@@platforms//os:linux"),
    ];
    if ty != &label("@@bazel_tools//tools/cpp:toolchain_type") || exec != linux {
        return false;
    }
    match (index, name) {
        (0, "cc-toolchain-k8") => {
            implementation
                == &label("@@rules_cc++cc_configure_extension+local_config_cc//:cc-compiler-k8")
                && target == linux
        }
        (1, "cc-toolchain-armeabi-v7a") => {
            implementation
                == &label(
                    "@@rules_cc++cc_configure_extension+local_config_cc//:cc-compiler-armeabi-v7a",
                )
                && target
                    == [
                        label("@@platforms//cpu:armv7"),
                        label("@@platforms//os:android"),
                    ]
        }
        _ => false,
    }
}

#[test]
fn locked_cc_wildcard_binds_both_extension_repositories() {
    let row = ("rules_cc+", WILDCARD, Some(CC_REPO), Some(COMPILERS));
    let other = ("", WILDCARD, Some(CC_REPO), Some(COMPILERS));
    assert!(registration([other, row].into_iter()));
    assert!(!registration([other].into_iter()));
    assert!(!registration([row, row].into_iter()));
    for (raw, hub, sibling) in [
        (
            "@local_config_cc_toolchains//:*",
            Some(CC_REPO),
            Some(COMPILERS),
        ),
        (WILDCARD, Some(COMPILERS), Some(CC_REPO)),
        (WILDCARD, Some(CC_REPO), None),
    ] {
        assert!(!registration(
            [("rules_cc+", raw, hub, sibling)].into_iter()
        ));
    }
}

#[test]
fn locked_cc_constraints_require_archive_then_generated_origin() {
    use slug_build_api_v2::ModuleSourceOrigin;

    let root = BzlModuleIdentity {
        label: label("@@platforms//host:constraints.bzl"),
        source: ModuleSourceOrigin::registry_archive(
            CanonicalRepoName::new("platforms").unwrap(),
            Arc::new(CONSTRAINTS.into()),
        )
        .unwrap(),
        repository_mapping: Arc::from([]),
    };
    let host = BzlModuleIdentity {
        label: label("@@platforms+host_platform+host_platform//:constraints.bzl"),
        source: ModuleSourceOrigin::generated_repository_file(
            CanonicalRepoName::new(HOST_REPO).unwrap(),
            Arc::new("constraints.bzl".into()),
        )
        .unwrap(),
        repository_mapping: Arc::from([]),
    };
    let direct = std::slice::from_ref(&root);
    assert!(loads(direct, &[root.clone(), host.clone()]));
    assert!(!loads(direct, direct));
    assert!(!loads(direct, &[host.clone(), root.clone()]));
    let stale = BzlModuleIdentity {
        source: ModuleSourceOrigin::Workspace("/other/constraints.bzl".into()),
        ..root.clone()
    };
    assert!(!loads(std::slice::from_ref(&stale), &[stale.clone(), host]));
}

#[test]
fn locked_cc_declarations_distinguish_host_and_android_implementations() {
    let cpu = label("@@platforms//cpu:x86_64");
    let linux = [cpu, label("@@platforms//os:linux")];
    let android = [
        label("@@platforms//cpu:armv7"),
        label("@@platforms//os:android"),
    ];
    let ty = label("@@bazel_tools//tools/cpp:toolchain_type");
    let k8 = label(&format!("@@{COMPILERS}//:cc-compiler-k8"));
    let arm = label(&format!("@@{COMPILERS}//:cc-compiler-armeabi-v7a"));
    for (index, name, implementation, other, target, wrong) in [
        (0, "cc-toolchain-k8", &k8, &arm, &linux, &android),
        (1, "cc-toolchain-armeabi-v7a", &arm, &k8, &android, &linux),
    ] {
        assert!(declaration(
            index,
            name,
            &ty,
            implementation,
            &linux,
            target
        ));
        assert!(!declaration(index, name, &ty, other, &linux, target));
        assert!(!declaration(
            index,
            name,
            &ty,
            implementation,
            &linux,
            wrong
        ));
        assert!(!declaration(
            index,
            name,
            &ty,
            implementation,
            &android,
            target
        ));
        assert!(!declaration(
            1 - index,
            name,
            &ty,
            implementation,
            &linux,
            target
        ));
    }
}
