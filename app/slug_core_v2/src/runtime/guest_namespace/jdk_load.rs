//! The no-JDK package declares a rule that fails during analysis. Loading
//! its declarations must neither analyze that target nor run a Java process.
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_identity_v2::ApparentRepoName;
use slug_loading_v2::AttributeProvenance::Default;
use slug_loading_v2::AttributeProvenance::Explicit;
use slug_loading_v2::AttributeValue;
use slug_loading_v2::CoercedAttributeValue;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::package::NativeToolchainTarget;

use super::registry_read::BaseFile;
use super::*;
use crate::runtime::dice::source_preparation::locked_query::JDK_REPO;

const BUILD: &str = "BUILD.bazel";
const FAIL_RULE: BaseFile = BaseFile {
    path: "toolchains/fail_rule.bzl",
    len: 1124,
    sha256: "6d188d5a35a22fe7ff88d4fb15fae59b1ad59b0bd530af0d17e64de8fb33d721",
};

pub(super) fn pending(
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
) -> Result<PathObservationDemand, NativeDemandSessionError> {
    let slot = demand
        .find_in(command.current_workspace_epoch())
        .ok()
        .flatten()
        .ok_or_else(|| refused("missing_jdk_slot"))?
        .reservation();
    if slot.repository().as_str() != JDK_REPO || slot.ordinal() != 6 {
        return Err(refused("foreign_jdk_slot"));
    }
    let build = PathObservationDemand::new(
        PathObservationNamespace::Materialization(slot.instance()),
        NormalizedAbsolutePath::new(slot.display_root().as_path().join(BUILD))
            .map_err(|_| refused("invalid_jdk_build_path"))?,
        PathObservationOperation::FileBytes,
    );
    let module = Profile::RulesJava
        .issued_file(command, FAIL_RULE.path)
        .map_err(refused)?;
    if command.path_observations.get(&build).is_some()
        || command.path_observations.get(&module).is_some()
    {
        return Err(refused("reused_jdk_input"));
    }
    Ok(module)
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    reservation: &RepositoryWorkspaceReservationDemand,
    pending: &PathObservationDemand,
) -> Result<(), NativeDemandSessionError> {
    if &Profile::RulesJava
        .issued_file(command, FAIL_RULE.path)
        .map_err(refused)?
        != pending
    {
        return Err(refused("changed_jdk_archive"));
    }
    FAIL_RULE.verify(&command.path_observations, pending)?;
    let entry = command
        .repository_results
        .entry_for_repository(reservation.key().repository())
        .ok_or_else(|| refused("missing_jdk_generation"))?;
    let RepositoryMaterializationKind::GeneralWorkspace(realization) = &entry.request.kind else {
        return Err(refused("wrong_jdk_generation"));
    };
    // registered_package checks the same sealed slot and original BUILD
    // read before either the registration or package witness can run.
    let root = realization.reservation().display_root().as_path();
    let inventory = toolchain_load::registered_package(
        tx,
        command,
        reservation,
        BUILD,
        |bytes| locked_query::verify_jdk_build(bytes, root),
        |selected| {
            let local = ApparentRepoName::new("local_jdk").unwrap();
            let java = ApparentRepoName::new("rules_java").unwrap();
            let rows = selected
                .toolchains()
                .filter(|row| {
                    row.mapping_context().as_str() == "rules_java+"
                        && row.raw_pattern().starts_with("@local_jdk//")
                })
                .map(|row| {
                    (
                        row.raw_pattern(),
                        row.mapping_target(&local).map(|r| r.as_str()),
                        row.mapping_target(&java).map(|r| r.as_str()),
                    )
                });
            registrations(rows)
                .then_some(())
                .ok_or("wrong_jdk_registrations")
        },
    )
    .await?;
    if inventory.observations().get(pending) != command.path_observations.get(pending) {
        return Err(refused("foreign_jdk_fail_rule"));
    }
    let loaded = inventory
        .result()
        .loaded()
        .map_err(|_| refused("jdk_load"))?;
    let [module] = loaded.direct_load_roots.as_ref() else {
        return Err(refused("unexpected_jdk_load_count"));
    };
    let [jdk, setting, runtime, bootstrap] = loaded.targets.as_slice() else {
        return Err(refused("unexpected_jdk_target_count"));
    };
    let PackageTargetKind::StarlarkRule(rule) = &jdk.kind else {
        return Err(refused("missing_jdk_fail_rule"));
    };
    if loaded.direct_load_roots != loaded.reachable_loads
        || module.label != CanonicalLabel::parse("@@rules_java+//toolchains:fail_rule.bzl").unwrap()
        || module.source.archive_coordinate()
            != Some((module.label.package().repo(), Path::new(FAIL_RULE.path)))
        || rule.definition_source().as_ref() != module
        || jdk.name != "jdk"
        || !jdk
            .rule_capability()
            .is_some_and(|cap| cap.rule_class == "fail_rule")
        || !diagnostic(
            rule.values(),
            &locked_query::jdk_message(root).map_err(refused)?,
        )
    {
        return Err(refused("changed_jdk_diagnostic"));
    }
    let PackageTargetKind::ConfigSetting { declaration } = &setting.kind else {
        return Err(refused("missing_localjdk_setting"));
    };
    if setting.name != "localjdk_setting"
        || !setting.visibility_explicit()
        || !loaded
            .effective_visibility(setting)
            .is_some_and(|v| v.is_private())
        || declaration.values().provenance() != Explicit
        || !matches!(declaration.values().value().as_ref(), [(key, value)]
            if key.as_str() == "java_runtime_version" && value.as_str() == "local_jdk")
        || !declaration.define_values().value().is_empty()
        || !declaration.flag_values().value().is_empty()
        || !declaration.constraint_values().value().is_empty()
    {
        return Err(refused("changed_localjdk_setting"));
    }
    for (target, (name, ty)) in [runtime, bootstrap].into_iter().zip(DECLARATIONS) {
        let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
            toolchain_type,
            implementation,
            exec_compatible_with,
            target_compatible_with,
            use_target_platform_constraints,
            target_settings,
        }) = &target.kind
        else {
            return Err(refused("wrong_jdk_target_kind"));
        };
        if target.name != name
            || toolchain_type != &CanonicalLabel::parse(ty).unwrap()
            || exec_compatible_with.provenance() != Default
            || !exec_compatible_with.value().is_empty()
            || target_compatible_with.provenance() != Default
            || !target_compatible_with.value().is_empty()
            || use_target_platform_constraints.provenance() != Default
            || *use_target_platform_constraints.value()
            || target_settings.provenance() != Explicit
            || !binding(implementation, target_settings.value())
        {
            return Err(refused("changed_jdk_toolchain"));
        }
    }
    Ok(())
}

// rules_java 9.1.0 MODULE.bazel:50–53 selects both targets explicitly.
const DECLARATIONS: [(&str, &str); 2] = [
    (
        "runtime_toolchain_definition",
        "@@bazel_tools//tools/jdk:runtime_toolchain_type",
    ),
    (
        "bootstrap_runtime_toolchain_definition",
        "@@bazel_tools//tools/jdk:bootstrap_runtime_toolchain_type",
    ),
];

fn registrations<'a>(
    rows: impl Iterator<Item = (&'a str, Option<&'a str>, Option<&'a str>)>,
) -> bool {
    rows.map(|(pattern, jdk, java)| (pattern.strip_prefix("@local_jdk//:"), jdk, java))
        .eq(DECLARATIONS.map(|(name, _)| (Some(name), Some(JDK_REPO), Some("rules_java+"))))
}

fn diagnostic(values: &[AttributeValue], message: &str) -> bool {
    let explicit = |key: &str, expected: &str| {
        let mut attrs = values.iter().filter(|attr| attr.declaration_name == key);
        let Some(attr) = attrs.next() else {
            return false;
        };
        attrs.next().is_none()
            && attr.provenance == Explicit
            && matches!(attr.value.as_ref(), CoercedAttributeValue::String(value) if value.as_str() == expected)
    };
    explicit("header", "Auto-Configuration Error:") && explicit("message", message)
}

fn binding(implementation: &CanonicalLabel, settings: &CoercedAttributeValue) -> bool {
    implementation == &CanonicalLabel::parse("@@rules_java++toolchains+local_jdk//:jdk").unwrap()
        && settings
            == &CoercedAttributeValue::label_list([CanonicalLabel::parse(
                "@@rules_java++toolchains+local_jdk//:localjdk_setting",
            )
            .unwrap()])
}

#[test]
fn locked_jdk_load_requires_both_explicit_registrations_in_order() {
    let row = |name| (name, Some(JDK_REPO), Some("rules_java+"));
    let first = row("@local_jdk//:runtime_toolchain_definition");
    let second = row("@local_jdk//:bootstrap_runtime_toolchain_definition");
    assert!(registrations([first, second].into_iter()));
    assert!(!registrations([first].into_iter()));
    assert!(!registrations([second, first].into_iter()));
    assert!(!registrations([first, first, second].into_iter()));
    for wrong in [
        row("@local_jdk//:all"),
        (first.0, Some("rules_java+"), first.2),
        (first.0, first.1, None),
    ] {
        assert!(!registrations([wrong, second].into_iter()));
    }
}

#[test]
fn locked_jdk_load_binds_the_active_diagnostic_and_local_setting() {
    let message = locked_query::jdk_message(Path::new("/issued")).unwrap();
    let string = |name: &str, text: &str| AttributeValue {
        declaration_name: name.into(),
        provenance: Explicit,
        value: Arc::new(CoercedAttributeValue::String(text.into())),
    };
    let mut attrs = [
        string("header", "Auto-Configuration Error:"),
        string("message", &message),
    ];
    assert!(diagnostic(&attrs, &message));
    assert!(!diagnostic(&attrs[..1], &message));
    assert!(!diagnostic(
        &attrs,
        &locked_query::jdk_message(Path::new("/other")).unwrap()
    ));
    attrs[0].provenance = Default;
    assert!(!diagnostic(&attrs, &message));
    let jdk = CanonicalLabel::parse("@@rules_java++toolchains+local_jdk//:jdk").unwrap();
    let setting =
        CanonicalLabel::parse("@@rules_java++toolchains+local_jdk//:localjdk_setting").unwrap();
    let exact = CoercedAttributeValue::label_list([setting.clone()]);
    assert!(binding(&jdk, &exact));
    assert!(!binding(&setting, &exact));
    assert!(!binding(&jdk, &CoercedAttributeValue::label_list([])));
    assert!(!binding(
        &jdk,
        &CoercedAttributeValue::label_list([setting.clone(), setting])
    ));
}
