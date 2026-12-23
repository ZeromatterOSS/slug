//! The swiftc.exe and swiftc misses leave only an Xcode implementation
//! and one macOS-executed registration per Apple platform. Inspect Loading
//! declarations and their original inputs without configuring the toolchain.
use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_loading_v2::AttributeProvenance::Default;
use slug_loading_v2::AttributeProvenance::Explicit;
use slug_loading_v2::AttributeValue;
use slug_loading_v2::BzlModuleIdentity;
use slug_loading_v2::CoercedAttributeValue as Value;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::package::NativeToolchainTarget;

use super::registry_read::BaseFile;
use super::*;
use crate::runtime::dice::source_preparation::locked_query::SWIFT_REPO;

const SOURCES: [(&str, Profile, BaseFile); 3] = [
    (
        "@@apple_support+//configs:platforms.bzl",
        Profile::Apple,
        apple_load::PLATFORMS,
    ),
    (
        "@@rules_swift+//swift/toolchains:swift_toolchain.bzl",
        Profile::RulesSwift,
        BaseFile {
            path: "swift/toolchains/swift_toolchain.bzl",
            len: 25_189,
            sha256: "d9dd1e17322a23d1cb7917a0751e5eeddf3060fb258da120cfdd31858e344ea0",
        },
    ),
    (
        "@@rules_swift+//swift/toolchains:xcode_swift_toolchain.bzl",
        Profile::RulesSwift,
        BaseFile {
            path: "swift/toolchains/xcode_swift_toolchain.bzl",
            len: 36_619,
            sha256: "3d1e1ec71dbce9262ce75bf456fbf62c1625ad4005b0efa354df6f93bfe5ed30",
        },
    ),
];

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
    pending: &PathObservationDemand,
) -> Result<(), NativeDemandSessionError> {
    if demand.key().repository().as_str() != SWIFT_REPO || demand.key().ordinal() != 14 {
        return Err(refused("foreign_swift_slot"));
    }
    // The platform table may already have been read by the Apple wildcard.
    // All three loads must be present in the original issued generations.
    let reads = SOURCES.map(|(_, profile, file)| {
        let key = profile.issued_file(command, file.path).map_err(refused)?;
        file.verify(&command.path_observations, &key)?;
        Ok::<_, NativeDemandSessionError>(key)
    });
    let [apple, swift, xcode] = reads;
    let sources = [apple?, swift?, xcode?];
    let inventory = toolchain_load::registered_package_with_read(
        tx,
        command,
        demand,
        "BUILD",
        |file, bytes| {
            if file != pending {
                return Err("changed_swift_build");
            }
            locked_query::verify_swift_build(bytes)
        },
        host_reservation::swift::registration,
    )
    .await?;
    if sources
        .iter()
        .any(|key| inventory.observations().get(key) != command.path_observations.get(key))
    {
        return Err(refused("foreign_swift_module"));
    }
    let loaded = inventory
        .result()
        .loaded()
        .map_err(|_| refused("swift_package_load"))?;
    let xcode = loads(&loaded.direct_load_roots, &loaded.reachable_loads)
        .ok_or_else(|| refused("wrong_swift_load"))?;

    let [local, rows @ ..] = loaded.targets.as_slice() else {
        return Err(refused("empty_swift_inventory"));
    };
    let PackageTargetKind::StarlarkRule(rule) = &local.kind else {
        return Err(refused("wrong_swift_implementation"));
    };
    if rows.len() != apple_load::TARGETS.len()
        || local.name != "xcode-toolchain"
        || local.visibility_explicit()
        || !loaded
            .effective_visibility(local)
            .is_some_and(|v| v.is_public())
        || rule.definition_source().as_ref() != xcode
        || !local
            .rule_capability()
            .is_some_and(|cap| cap.rule_class == "xcode_swift_toolchain")
        || !feature(rule.values())
    {
        return Err(refused("changed_swift_inventory"));
    }
    let ty = label("@@rules_swift+//toolchains:toolchain_type");
    let implementation_label = label(&format!("@@{SWIFT_REPO}//:xcode-toolchain"));
    let empty = Value::label_list([]);
    for (index, row) in rows.iter().enumerate() {
        let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
            toolchain_type,
            implementation,
            exec_compatible_with,
            target_compatible_with,
            use_target_platform_constraints,
            target_settings,
        }) = &row.kind
        else {
            return Err(refused("wrong_swift_target_kind"));
        };
        if toolchain_type != &ty
            || implementation != &implementation_label
            || !row.visibility_explicit()
            || !loaded
                .effective_visibility(row)
                .is_some_and(|v| v.is_public())
            || exec_compatible_with.provenance() != Explicit
            || target_compatible_with.provenance() != Explicit
            || use_target_platform_constraints.provenance() != Default
            || *use_target_platform_constraints.value()
            || target_settings.provenance() != Default
            || target_settings.value() != &empty
            || !declaration(
                index,
                &row.name,
                exec_compatible_with.value(),
                target_compatible_with.value(),
            )
        {
            return Err(refused("changed_swift_declaration"));
        }
    }
    Ok(())
}

fn label(text: &str) -> CanonicalLabel {
    CanonicalLabel::parse(text).unwrap()
}

fn loads<'a>(
    direct: &'a [BzlModuleIdentity],
    reachable: &[BzlModuleIdentity],
) -> Option<&'a BzlModuleIdentity> {
    let [_, _, xcode] = direct else { return None };
    direct
        .iter()
        .zip(SOURCES)
        .all(|(module, (expected, _, file))| {
            module.label == label(expected)
                && module.source.archive_coordinate()
                    == Some((module.label.package().repo(), Path::new(file.path)))
                && reachable.contains(module)
        })
        .then_some(xcode)
}

fn feature(values: &[AttributeValue]) -> bool {
    let mut attrs = values
        .iter()
        .filter(|attr| attr.declaration_name == "features");
    let Some(attr) = attrs.next() else {
        return false;
    };
    attrs.next().is_none()
        && attr.provenance == Explicit
        && matches!(attr.value.as_ref(), Value::StringList(names)
            if matches!(names.as_ref(), [name] if name == "swift.module_map_no_private_headers"))
}

fn declaration(
    index: usize,
    name: &str,
    exec: &[CanonicalLabel],
    target: &[CanonicalLabel],
) -> bool {
    exec == [label("@@platforms//os:macos")]
        && apple_load::target_arch(index, target)
            .is_some_and(|arch| name.strip_prefix("xcode-toolchain-") == Some(arch))
}

#[test]
fn locked_swift_load_requires_three_ordered_archive_modules() {
    use slug_build_api_v2::ModuleSourceOrigin;

    let direct = SOURCES.map(|(name, _, file)| {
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
    });
    assert_eq!(loads(&direct, &direct), Some(&direct[2]));
    assert!(loads(&direct, &direct[..2]).is_none());
    assert!(loads(&direct[1..], &direct).is_none());
    let mut changed = direct.clone();
    changed.swap(1, 2);
    assert!(loads(&changed, &direct).is_none());
    for i in 0..3 {
        let mut stale = direct.clone();
        stale[i].source = ModuleSourceOrigin::Workspace(SOURCES[i].2.path.into());
        assert!(loads(&stale, &stale).is_none());
    }
}

#[test]
fn locked_swift_load_binds_the_explicit_xcode_feature() {
    let mut attr = AttributeValue {
        declaration_name: "features".into(),
        provenance: Explicit,
        value: Arc::new(Value::StringList(Arc::from([
            "swift.module_map_no_private_headers".into(),
        ]))),
    };
    assert!(feature(std::slice::from_ref(&attr)));
    assert!(!feature(&[attr.clone(), attr.clone()]));
    attr.provenance = Default;
    assert!(!feature(std::slice::from_ref(&attr)));
    attr.provenance = Explicit;
    attr.value = Arc::new(Value::StringList(Arc::from([])));
    assert!(!feature(&[attr]));
}

#[test]
fn locked_swift_load_requires_ordered_apple_targets_and_only_macos_execution() {
    let exec = [label("@@platforms//os:macos")];
    let mut target = [
        label("@@platforms//os:ios"),
        label("@@platforms//cpu:arm64"),
        label("@@apple_support+//constraints:apple"),
        label("@@apple_support+//constraints:simulator"),
    ];
    let sim = "xcode-toolchain-ios_sim_arm64";
    assert!(declaration(6, sim, &exec, &target));
    assert!(!declaration(3, sim, &exec, &target));
    assert!(!declaration(
        6,
        sim,
        &[label("@@platforms//os:linux")],
        &target
    ));
    assert!(!declaration(
        6,
        sim,
        &[exec[0].clone(), label("@@platforms//cpu:arm64")],
        &target
    ));
    target[3] = label("@@apple_support+//constraints:device");
    assert!(!declaration(6, sim, &exec, &target));
    assert!(declaration(3, "xcode-toolchain-ios_arm64", &exec, &target));
    assert!(!declaration(3, sim, &exec, &target));
}
