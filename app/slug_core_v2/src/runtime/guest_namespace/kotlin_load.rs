//! Bind the original kotlin/internal registration load to its generated
//! options input. The compiler repository is not needed for these declarations.
use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_loading_v2::AttributeProvenance::Default;
use slug_loading_v2::BzlModuleIdentity;
use slug_loading_v2::CoercedAttributeValue as Value;
use slug_loading_v2::HostPackageInventoryObservationKey;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::package::NativeToolchainTarget;

use super::registry_read::BaseFile;
use super::registry_read::KOTLIN_FILES;
use super::*;
use crate::runtime::dice::source_preparation::locked_query::KOTLIN_REPO;

const CAPABILITIES: &str = "capabilities.bzl";
const TOOLCHAINS: &str = "@@rules_kotlin+//kotlin/internal:toolchains.bzl";
const OPTS: BaseFile = BaseFile {
    path: "kotlin/internal/opts.bzl",
    len: 1259,
    sha256: "8297c71a1169500628c7ca1bede89dde729ead40040771012410e2756fa2cfd4",
};
const KOTLINC: BaseFile = BaseFile {
    path: "src/main/starlark/core/options/opts.kotlinc.bzl",
    len: 13_926,
    sha256: "df80dfdadcc9e8739e92b180741976a6b88c2268da974c0016f30cfae1560397",
};

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
    pending: &PathObservationDemand,
) -> Result<(), NativeDemandSessionError> {
    let key = demand.key();
    if key.repository().as_str() != KOTLIN_REPO || key.ordinal() != 1 {
        return Err(refused("foreign_kotlin_slot"));
    }
    let file = file_writer::issued_file(command, demand, CAPABILITIES)?;
    if &file != pending {
        return Err(refused("changed_kotlin_slot"));
    }
    let Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) =
        command.path_observations.get(&file).map(Arc::as_ref)
    else {
        return Err(refused("missing_capabilities_read"));
    };
    locked_query::verify_kotlin_source(2, bytes).map_err(refused)?;

    // All leaves must already be present before asking for the package.
    let archive = |file: &BaseFile| -> Result<_, NativeDemandSessionError> {
        let path = Profile::RulesKotlin
            .issued_file(command, file.path)
            .map_err(refused)?;
        file.verify(&command.path_observations, &path)?;
        Ok(path)
    };
    let [build, tools] = KOTLIN_FILES else {
        return Err(refused("unexpected_kotlin_inputs"));
    };
    let reads = [
        archive(build)?,
        archive(tools)?,
        archive(&OPTS)?,
        archive(&KOTLINC)?,
        file,
    ];
    let package = HostPackageInventoryObservationKey::new(
        key.workspace().clone(),
        label(TOOLCHAINS).package().clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(observed))) = tx.compute(&package).await else {
        return Err(refused("kotlin_package_observation"));
    };
    if reads
        .iter()
        .any(|key| observed.observations().get(key) != command.path_observations.get(key))
    {
        return Err(refused("foreign_kotlin_read"));
    }
    let loaded = observed
        .result()
        .loaded()
        .map_err(|_| refused("kotlin_package_load"))?;
    let module = loads(
        &loaded.direct_load_roots,
        &loaded.reachable_loads,
        pending.path().as_path(),
    )
    .ok_or_else(|| refused("wrong_kotlin_load"))?;

    // toolchains.bzl:319–345,395–402 defines a type, a Starlark rule
    // instance and a native declaration. No configured analysis is needed.
    let find = |name: &str| loaded.targets.iter().find(|t| t.name == name);
    let Some(implementation) = find("default_toolchain_impl") else {
        return Err(refused("missing_kotlin_implementation"));
    };
    if !matches!(
        find("kt_toolchain_type").map(|t| &t.kind),
        Some(PackageTargetKind::NativeToolchain(
            NativeToolchainTarget::ToolchainType
        ))
    ) || !matches!(&implementation.kind,
        PackageTargetKind::StarlarkRule(rule) if rule.definition_source().as_ref() == module)
        || !implementation
            .rule_capability()
            .is_some_and(|cap| cap.rule_class == "_kt_toolchain")
    {
        return Err(refused("wrong_kotlin_implementation"));
    }
    let Some(PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
        toolchain_type,
        implementation,
        exec_compatible_with,
        target_compatible_with,
        use_target_platform_constraints,
        target_settings,
    })) = find("default_toolchain").map(|t| &t.kind)
    else {
        return Err(refused("missing_kotlin_toolchain"));
    };
    if exec_compatible_with.provenance() != Default
        || !exec_compatible_with.value().is_empty()
        || target_compatible_with.provenance() != Default
        || !target_compatible_with.value().is_empty()
        || use_target_platform_constraints.provenance() != Default
        || *use_target_platform_constraints.value()
        || target_settings.provenance() != Default
        || !binding(toolchain_type, implementation, target_settings.value())
    {
        return Err(refused("changed_kotlin_toolchain"));
    }
    Ok(())
}

fn label(text: &str) -> CanonicalLabel {
    CanonicalLabel::parse(text).unwrap()
}

fn binding(ty: &CanonicalLabel, implementation: &CanonicalLabel, settings: &Value) -> bool {
    ty == &label("@@rules_kotlin+//kotlin/internal:kt_toolchain_type")
        && implementation == &label("@@rules_kotlin+//kotlin/internal:default_toolchain_impl")
        && settings == &Value::label_list([])
}

fn loads<'a>(
    direct: &'a [BzlModuleIdentity],
    reachable: &[BzlModuleIdentity],
    issued: &Path,
) -> Option<&'a BzlModuleIdentity> {
    let [library, tools] = direct else {
        return None;
    };
    let unique = |name: &str| {
        let expected = label(name);
        let mut found = reachable.iter().filter(|m| m.label == expected);
        let first = found.next()?;
        found.next().is_none().then_some(first)
    };
    let opts = unique("@@rules_kotlin+//kotlin/internal:opts.bzl")?;
    let importer = unique("@@rules_kotlin+//src/main/starlark/core/options:opts.kotlinc.bzl")?;
    let capabilities = unique(&format!("@@{KOTLIN_REPO}//:{CAPABILITIES}"))?;
    let repo = tools.label.package().repo();
    let generated = capabilities.label.package().repo();
    (library.label == label("@@bazel_skylib+//:bzl_library.bzl")
        && reachable.contains(library)
        && unique(TOOLCHAINS)? == tools
        && tools.source.archive_coordinate() == Some((repo, Path::new(KOTLIN_FILES[1].path)))
        && opts.source.archive_coordinate() == Some((repo, Path::new(OPTS.path)))
        && importer.source.archive_coordinate() == Some((repo, Path::new(KOTLINC.path)))
        // The generated-file coordinate requires a File-only transcript.
        // Templates retain the issued generation's logical path instead.
        && capabilities.source.workspace_path()?.as_os_str() == issued.as_os_str()
        && importer.repository_mapping.iter().any(|(alias, target)| {
            alias.as_str() == "com_github_jetbrains_kotlin" && target == generated
        }))
    .then_some(tools)
}

#[test]
fn locked_kotlin_load_requires_the_generated_source_and_importer_mapping() {
    use slug_build_api_v2::ModuleSourceOrigin;
    use slug_identity_v2::ApparentRepoName;
    use slug_identity_v2::CanonicalRepoName;

    let archive = |name: &str, path: &str| {
        let label = label(name);
        let source = ModuleSourceOrigin::registry_archive(
            label.package().repo().clone(),
            Arc::new(path.into()),
        )
        .unwrap();
        BzlModuleIdentity {
            label,
            source,
            repository_mapping: Arc::from([]),
        }
    };
    let direct = [
        archive("@@bazel_skylib+//:bzl_library.bzl", "bzl_library.bzl"),
        archive(TOOLCHAINS, KOTLIN_FILES[1].path),
    ];
    let generated = CanonicalRepoName::new(KOTLIN_REPO).unwrap();
    let mut importer = archive(
        "@@rules_kotlin+//src/main/starlark/core/options:opts.kotlinc.bzl",
        KOTLINC.path,
    );
    importer.repository_mapping = Arc::from([(
        ApparentRepoName::new("com_github_jetbrains_kotlin").unwrap(),
        generated.clone(),
    )]);
    let issued = Path::new("/issued/capabilities.bzl");
    let mut all = [
        direct[0].clone(),
        direct[1].clone(),
        archive("@@rules_kotlin+//kotlin/internal:opts.bzl", OPTS.path),
        importer,
        BzlModuleIdentity {
            label: label(&format!("@@{KOTLIN_REPO}//:{CAPABILITIES}")),
            source: ModuleSourceOrigin::Workspace(issued.to_path_buf()),
            repository_mapping: Arc::from([]),
        },
    ];
    assert_eq!(loads(&direct, &all, issued), Some(&direct[1]));
    assert!(loads(&direct, &all[..4], issued).is_none());
    assert!(loads(&direct[1..], &all, issued).is_none());
    assert!(loads(&direct, &all, Path::new("/stale/capabilities.bzl")).is_none());
    assert!(loads(&direct, &all, Path::new("/issued/./capabilities.bzl")).is_none());
    let mut unmapped = all.clone();
    unmapped[3].repository_mapping = Arc::from([]);
    assert!(loads(&direct, &unmapped, issued).is_none());
    all[4].source =
        ModuleSourceOrigin::generated_repository_file(generated, Arc::new(CAPABILITIES.into()))
            .unwrap();
    assert!(loads(&direct, &all, issued).is_none());
}

#[test]
fn locked_kotlin_default_binds_local_type_and_implementation_without_settings() {
    let ty = label("@@rules_kotlin+//kotlin/internal:kt_toolchain_type");
    let implementation = label("@@rules_kotlin+//kotlin/internal:default_toolchain_impl");
    let empty = Value::label_list([]);
    assert!(binding(&ty, &implementation, &empty));
    assert!(!binding(&implementation, &ty, &empty));
    assert!(!binding(
        &ty,
        &label("@@rules_kotlin+//kotlin:default_toolchain_impl"),
        &empty
    ));
    assert!(!binding(
        &ty,
        &implementation,
        &Value::label_list([ty.clone()])
    ));
}
