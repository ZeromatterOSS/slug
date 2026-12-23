//! The Apple wildcard expands on Linux too. Its declarations point at a
//! compiler repository, but inspecting them does not configure the compiler.
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_identity_v2::ApparentRepoName;
use slug_loading_v2::AttributeProvenance::Default;
use slug_loading_v2::AttributeProvenance::Explicit;
use slug_loading_v2::BzlModuleIdentity;
use slug_loading_v2::CoercedAttributeValue;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::package::NativeToolchainTarget;

use super::registry_read::BaseFile;
use super::*;
use crate::runtime::dice::source_preparation::locked_query::APPLE_REPO;

pub(super) const PLATFORMS: BaseFile = BaseFile {
    path: "configs/platforms.bzl",
    len: 4_659,
    sha256: "92cefa26d30a39a446627cbead20126a8fb57dedb209a3ed6468d2dc4a64df19",
};
const WILDCARD: &str = "@local_config_apple_cc_toolchains//:all";
const COMPILERS: &str = "apple_support++apple_cc_configure_extension+local_config_apple_cc";
// apple_support 1.24.2 crosstool/BUILD.toolchains expands each entry in
// APPLE_PLATFORMS_CONSTRAINTS in insertion order, once per execution CPU.
const EXEC: [&str; 2] = ["arm64", "x86_64"];
pub(super) const TARGETS: [(&str, &str, &str, &str); 18] = [
    ("darwin_arm64", "macos", "arm64", "device"),
    ("darwin_arm64e", "macos", "arm64e", "device"),
    ("darwin_x86_64", "macos", "x86_64", "device"),
    ("ios_arm64", "ios", "arm64", "device"),
    ("ios_arm64e", "ios", "arm64e", "device"),
    ("ios_x86_64", "ios", "x86_64", "simulator"),
    ("ios_sim_arm64", "ios", "arm64", "simulator"),
    ("tvos_arm64", "tvos", "arm64", "device"),
    ("tvos_x86_64", "tvos", "x86_64", "simulator"),
    ("tvos_sim_arm64", "tvos", "arm64", "simulator"),
    ("visionos_arm64", "visionos", "arm64", "device"),
    ("visionos_sim_arm64", "visionos", "arm64", "simulator"),
    ("watchos_arm64", "watchos", "arm64", "simulator"),
    ("watchos_device_arm64", "watchos", "arm64", "device"),
    ("watchos_device_arm64e", "watchos", "arm64e", "device"),
    ("watchos_arm64_32", "watchos", "arm64_32", "device"),
    ("watchos_armv7k", "watchos", "armv7k", "device"),
    ("watchos_x86_64", "watchos", "x86_64", "simulator"),
];

pub(super) fn pending_module(
    command: &NativeDemandCommand<'_>,
) -> Result<PathObservationDemand, NativeDemandSessionError> {
    let file = Profile::Apple
        .issued_file(command, PLATFORMS.path)
        .map_err(refused)?;
    if command.path_observations.get(&file).is_some() {
        return Err(refused("reused_apple_module"));
    }
    Ok(file)
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    reservation: &RepositoryWorkspaceReservationDemand,
    file: &PathObservationDemand,
) -> Result<(), NativeDemandSessionError> {
    if reservation.key().repository().as_str() != APPLE_REPO || reservation.key().ordinal() != 0 {
        return Err(refused("foreign_apple_slot"));
    }
    // Require the original configured root's first read in the generation
    // selected before the write, before consulting the package observation.
    if &Profile::Apple
        .issued_file(command, PLATFORMS.path)
        .map_err(refused)?
        != file
    {
        return Err(refused("changed_apple_archive"));
    }
    let Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) =
        command.path_observations.get(file).map(Arc::as_ref)
    else {
        return Err(refused("missing_configured_apple_module"));
    };
    if bytes.len() != PLATFORMS.len || hex::encode(Sha256::digest(bytes)) != PLATFORMS.sha256 {
        return Err(refused("changed_apple_module"));
    }
    let inventory = toolchain_load::registered_package(
        tx,
        command,
        reservation,
        "BUILD",
        locked_query::verify_apple_build,
        |selected| {
            let hub = ApparentRepoName::new("local_config_apple_cc_toolchains").unwrap();
            let compiler = ApparentRepoName::new("local_config_apple_cc").unwrap();
            let owner = ApparentRepoName::new("build_bazel_apple_support").unwrap();
            let rows = selected
                .toolchains()
                .filter(|row| {
                    row.mapping_context().as_str() == "apple_support+"
                        && row.raw_pattern() == WILDCARD
                })
                .map(|row| {
                    [&owner, &hub, &compiler]
                        .map(|alias| row.mapping_target(alias).map(|repo| repo.as_str()))
                });
            registration(rows)
                .then_some(())
                .ok_or("wrong_apple_registration")
        },
    )
    .await?;
    if inventory.observations().get(file) != command.path_observations.get(file) {
        return Err(refused("foreign_apple_module"));
    }
    let loaded = inventory
        .result()
        .loaded()
        .map_err(|_| refused("apple_package_load"))?;
    if !loads(&loaded.direct_load_roots, &loaded.reachable_loads) {
        return Err(refused("wrong_apple_load"));
    }
    if loaded.targets.len() != TARGETS.len() * EXEC.len() {
        return Err(refused("unexpected_apple_inventory"));
    }
    let ty = CanonicalLabel::parse("@@bazel_tools//tools/cpp:toolchain_type").unwrap();
    let empty = CoercedAttributeValue::label_list([]);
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
            return Err(refused("wrong_apple_target_kind"));
        };
        if toolchain_type != &ty
            || !target.visibility_explicit()
            || !loaded
                .effective_visibility(target)
                .is_some_and(|v| v.is_public())
            || exec_compatible_with.provenance() != Explicit
            || target_compatible_with.provenance() != Explicit
            || use_target_platform_constraints.provenance() != Default
            || *use_target_platform_constraints.value()
            || target_settings.provenance() != Default
            || target_settings.value() != &empty
            || !declaration(
                index,
                &target.name,
                implementation,
                exec_compatible_with.value(),
                target_compatible_with.value(),
            )
        {
            return Err(refused("changed_apple_declaration"));
        }
    }
    Ok(())
}

fn registration<'a>(rows: impl Iterator<Item = [Option<&'a str>; 3]>) -> bool {
    rows.eq([[Some("apple_support+"), Some(APPLE_REPO), Some(COMPILERS)]])
}

fn loads(direct: &[BzlModuleIdentity], reachable: &[BzlModuleIdentity]) -> bool {
    let [module] = direct else { return false };
    direct == reachable
        && module.label == CanonicalLabel::parse("@@apple_support+//configs:platforms.bzl").unwrap()
        && module.source.archive_coordinate()
            == Some((module.label.package().repo(), Path::new(PLATFORMS.path)))
}

fn declaration(
    index: usize,
    name: &str,
    implementation: &CanonicalLabel,
    exec: &[CanonicalLabel],
    target: &[CanonicalLabel],
) -> bool {
    let [exec_os, exec_cpu] = exec else {
        return false;
    };
    let Some(arch) = target_arch(index / EXEC.len(), target) else {
        return false;
    };
    let host = EXEC[index % EXEC.len()];
    name == format!("cc-toolchain-{arch}-{host}")
        && matches(
            implementation,
            COMPILERS,
            "",
            &format!("cc-compiler-{arch}"),
        )
        && matches(exec_os, "platforms", "os", "macos")
        && matches(exec_cpu, "platforms", "cpu", host)
}

fn matches(label: &CanonicalLabel, repo: &str, package: &str, leaf: &str) -> bool {
    label.package().repo().as_str() == repo
        && label.package().package().as_str() == package
        && label.target().as_str() == leaf
}

// Both the C++ and Swift registrations enumerate this dictionary in order.
pub(super) fn target_arch(index: usize, target: &[CanonicalLabel]) -> Option<&'static str> {
    let [os, cpu, apple, kind] = target else {
        return None;
    };
    let &(arch, system, processor, environment) = TARGETS.get(index)?;
    (matches(os, "platforms", "os", system)
        && matches(cpu, "platforms", "cpu", processor)
        && matches(apple, "apple_support+", "constraints", "apple")
        && matches(kind, "apple_support+", "constraints", environment))
    .then_some(arch)
}

#[test]
fn locked_apple_wildcard_binds_both_siblings_and_archive_alias() {
    use slug_build_api_v2::ModuleSourceOrigin;
    use slug_identity_v2::CanonicalRepoName;

    let row = [Some("apple_support+"), Some(APPLE_REPO), Some(COMPILERS)];
    assert!(registration([row].into_iter()));
    assert!(!registration([row, row].into_iter()));
    for i in 0..3 {
        let mut wrong = row;
        wrong[i] = None;
        assert!(!registration([wrong].into_iter()));
    }
    let mut module = BzlModuleIdentity {
        label: CanonicalLabel::parse("@@apple_support+//configs:platforms.bzl").unwrap(),
        source: ModuleSourceOrigin::registry_archive(
            CanonicalRepoName::new("apple_support+").unwrap(),
            Arc::new(PLATFORMS.path.into()),
        )
        .unwrap(),
        repository_mapping: Arc::from([]),
    };
    let one = std::slice::from_ref(&module);
    assert!(loads(one, one));
    assert!(!loads(one, &[]));
    module.source = ModuleSourceOrigin::Workspace("/other/platforms.bzl".into());
    let stale = std::slice::from_ref(&module);
    assert!(!loads(stale, stale));
}

#[test]
fn locked_apple_declarations_distinguish_execution_order_and_watchos_simulator() {
    let label = |s: &str| CanonicalLabel::parse(s).unwrap();
    let exec = [
        label("@@platforms//os:macos"),
        label("@@platforms//cpu:arm64"),
    ];
    let mut target = [
        label("@@platforms//os:watchos"),
        label("@@platforms//cpu:arm64"),
        label("@@apple_support+//constraints:apple"),
        label("@@apple_support+//constraints:simulator"),
    ];
    let sim = label(&format!("@@{COMPILERS}//:cc-compiler-watchos_arm64"));
    let device = label(&format!("@@{COMPILERS}//:cc-compiler-watchos_device_arm64"));
    let name = "cc-toolchain-watchos_arm64-arm64";
    assert!(declaration(24, name, &sim, &exec, &target));
    assert!(!declaration(25, name, &sim, &exec, &target));
    assert!(!declaration(24, name, &device, &exec, &target));
    let other = [exec[0].clone(), label("@@platforms//cpu:x86_64")];
    let second = "cc-toolchain-watchos_arm64-x86_64";
    assert!(declaration(25, second, &sim, &other, &target));
    assert!(!declaration(25, second, &sim, &exec, &target));
    target[3] = label("@@apple_support+//constraints:device");
    assert!(!declaration(24, name, &sim, &exec, &target));
    assert!(declaration(
        26,
        "cc-toolchain-watchos_device_arm64-arm64",
        &device,
        &exec,
        &target
    ));
    target.swap(2, 3);
    assert!(!declaration(
        26,
        "cc-toolchain-watchos_device_arm64-arm64",
        &device,
        &exec,
        &target
    ));
}
