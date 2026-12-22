//! Bind the generated shell registrations and their Starlark implementations
//! to the configured command's own BUILD and rules_shell archive reads.
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_identity_v2::ApparentRepoName;
use slug_loading_v2::AttributeProvenance::Default;
use slug_loading_v2::AttributeProvenance::Explicit;
use slug_loading_v2::AttributeValue;
use slug_loading_v2::BzlModuleIdentity;
use slug_loading_v2::CoercedAttributeValue as Value;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::package::NativeToolchainTarget;

use super::*;
use crate::runtime::dice::source_preparation::locked_query::SHELL_REPO;

const WILDCARD: &str = "@local_config_shell//:all";
const MODULE: &str = "shell/toolchains/sh_toolchain.bzl";
// rules_shell 0.6.1 sh_config.bzl, in declaration order. Only the
// Linux entry uses the observed host interpreter.
const SHELLS: [(&str, &str); 5] = [
    ("windows", "c:/msys64/usr/bin/bash.exe"),
    ("linux", "/usr/bin/bash"),
    ("osx", "/bin/bash"),
    ("freebsd", "/usr/local/bin/bash"),
    ("openbsd", "/usr/local/bin/bash"),
];

// Keep the exact unseen key across the write. A package witness cannot
// supply the root's first read or substitute a different archive.
pub(super) fn pending_module(
    command: &NativeDemandCommand<'_>,
) -> Result<PathObservationDemand, NativeDemandSessionError> {
    let file = Profile::RulesShell
        .issued_file(command, MODULE)
        .map_err(refused)?;
    if command.path_observations.get(&file).is_some() {
        return Err(refused("reused_shell_module"));
    }
    Ok(file)
}

fn verify_module(
    command: &NativeDemandCommand<'_>,
    file: &PathObservationDemand,
) -> Result<(), NativeDemandSessionError> {
    if &Profile::RulesShell
        .issued_file(command, MODULE)
        .map_err(refused)?
        != file
    {
        return Err(refused("changed_shell_archive"));
    }
    let Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) =
        command.path_observations.get(file).map(Arc::as_ref)
    else {
        return Err(refused("missing_configured_shell_module"));
    };
    if bytes.len() != 1775
        || hex::encode(Sha256::digest(bytes))
            != "22495ba926ec580860d4d56054a16a96ec4c8f844717190c4c35b08ee46e0591"
    {
        return Err(refused("changed_shell_module"));
    }
    Ok(())
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    reservation: &RepositoryWorkspaceReservationDemand,
    file: &PathObservationDemand,
) -> Result<(), NativeDemandSessionError> {
    if reservation.key().repository().as_str() != SHELL_REPO || reservation.key().ordinal() != 0 {
        return Err(refused("foreign_shell_slot"));
    }
    verify_module(command, file)?;
    let inventory = toolchain_load::registered_package(
        tx,
        command,
        reservation,
        "BUILD",
        locked_query::verify_shell_build,
        |selected| {
            let alias = ApparentRepoName::new("local_config_shell").unwrap();
            registration(selected.toolchains().map(|row| {
                (
                    row.mapping_context().as_str(),
                    row.raw_pattern(),
                    row.mapping_target(&alias).map(|repo| repo.as_str()),
                )
            }))
            .then_some(())
            .ok_or("wrong_shell_registration")
        },
    )
    .await?;
    if inventory.observations().get(file) != command.path_observations.get(file) {
        return Err(refused("foreign_shell_module"));
    }
    let loaded = inventory
        .result()
        .loaded()
        .map_err(|_| refused("shell_package_load"))?;
    let module = definition(&loaded.direct_load_roots, &loaded.reachable_loads)
        .ok_or_else(|| refused("wrong_shell_load"))?;
    if loaded.targets.len() != 2 * SHELLS.len() {
        return Err(refused("unexpected_shell_inventory"));
    }
    for (pair, (os, path)) in loaded.targets.chunks_exact(2).zip(SHELLS) {
        let PackageTargetKind::StarlarkRule(rule) = &pair[0].kind else {
            return Err(refused("wrong_shell_implementation_kind"));
        };
        if pair[0].name.strip_suffix("_sh") != Some(os)
            || rule.definition_source().as_ref() != module
            || !attributes(rule.values(), os, path)
        {
            return Err(refused("changed_shell_implementation"));
        }
        let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
            toolchain_type,
            implementation,
            exec_compatible_with,
            target_compatible_with,
            use_target_platform_constraints,
            target_settings,
        }) = &pair[1].kind
        else {
            return Err(refused("wrong_shell_declaration_kind"));
        };
        if pair[1].name.strip_suffix("_sh_toolchain") != Some(os)
            || toolchain_type != &label("@@rules_shell+//shell:toolchain_type")
            || exec_compatible_with.provenance() != Default
            || !exec_compatible_with.value().is_empty()
            || target_compatible_with.provenance() != Explicit
            || !binding(os, implementation, target_compatible_with.value())
            || use_target_platform_constraints.provenance() != Default
            || *use_target_platform_constraints.value()
            || target_settings.provenance() != Default
            || target_settings.value() != &Value::label_list([])
        {
            return Err(refused("changed_shell_declaration"));
        }
    }
    Ok(())
}

fn registration<'a>(rows: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>) -> bool {
    rows.filter(|(owner, pattern, _)| *owner == "rules_shell+" && *pattern == WILDCARD)
        .map(|(_, _, target)| target)
        .eq([Some(SHELL_REPO)])
}

fn label(text: &str) -> CanonicalLabel {
    CanonicalLabel::parse(text).unwrap()
}

fn definition<'a>(
    direct: &'a [BzlModuleIdentity],
    reachable: &[BzlModuleIdentity],
) -> Option<&'a BzlModuleIdentity> {
    let [module] = direct else { return None };
    (direct == reachable
        && module.label == label("@@rules_shell+//shell/toolchains:sh_toolchain.bzl")
        && module.source.archive_coordinate()
            == Some((module.label.package().repo(), Path::new(MODULE))))
    .then_some(module)
}

fn binding(os: &str, implementation: &CanonicalLabel, constraints: &[CanonicalLabel]) -> bool {
    implementation == &label(&format!("@@{SHELL_REPO}//:{os}_sh"))
        && constraints == [label(&format!("@@platforms//os:{os}"))]
}

fn attributes(values: &[AttributeValue], os: &str, path: &str) -> bool {
    let attr = |name: &str| {
        values
            .iter()
            .find(|a| a.declaration_name == name)
            .map(|a| (a.provenance, a.value.as_ref()))
    };
    matches!(attr("path"), Some((Explicit, Value::String(value))) if value.as_str() == path)
        && [
            ("launcher", "@@bazel_tools//tools/launcher:launcher"),
            ("launcher_maker", "@@bazel_tools//tools/launcher:launcher_maker"),
        ].into_iter().all(|(name, expected)| {
            if os == "windows" {
                matches!(attr(name), Some((Explicit, Value::Label(value))) if value.as_ref() == &label(expected))
            } else {
                matches!(attr(name), Some((Default, Value::None)))
            }
        })
}

#[test]
fn locked_shell_registration_requires_sole_mapped_wildcard_and_archive_definition() {
    use slug_build_api_v2::ModuleSourceOrigin;
    use slug_identity_v2::CanonicalRepoName;

    let row = ("rules_shell+", WILDCARD, Some(SHELL_REPO));
    assert!(registration([row].into_iter()));
    assert!(!registration([row, row].into_iter()));
    for wrong in [
        ("", WILDCARD, Some(SHELL_REPO)),
        ("rules_shell+", WILDCARD, None),
        ("rules_shell+", "@local_config_shell//:*", Some(SHELL_REPO)),
    ] {
        assert!(!registration([wrong].into_iter()));
    }
    let mut module = BzlModuleIdentity {
        label: label("@@rules_shell+//shell/toolchains:sh_toolchain.bzl"),
        source: ModuleSourceOrigin::registry_archive(
            CanonicalRepoName::new("rules_shell+").unwrap(),
            Arc::new(MODULE.into()),
        )
        .unwrap(),
        repository_mapping: Arc::from([]),
    };
    let one = std::slice::from_ref(&module);
    assert_eq!(definition(one, one), Some(&module));
    assert!(definition(one, &[]).is_none());
    module.source = ModuleSourceOrigin::Workspace("/other/sh_toolchain.bzl".into());
    let stale = std::slice::from_ref(&module);
    assert!(definition(stale, stale).is_none());
}

#[test]
fn locked_shell_pairs_bind_each_os_implementation_and_only_its_target_constraint() {
    for (os, _) in SHELLS {
        let other = if os == "linux" { "windows" } else { "linux" };
        let implementation = label(&format!("@@{SHELL_REPO}//:{os}_sh"));
        let constraint = label(&format!("@@platforms//os:{os}"));
        let exact = std::slice::from_ref(&constraint);
        assert!(binding(os, &implementation, exact));
        assert!(!binding(other, &implementation, exact));
        assert!(!binding(
            os,
            &implementation,
            &[label(&format!("@@platforms//os:{other}"))]
        ));
        assert!(!binding(
            os,
            &label(&format!("@@{SHELL_REPO}//:{other}_sh")),
            exact
        ));
        assert!(!binding(os, &implementation, &[]));
    }
}

#[test]
fn locked_shell_paths_distinguish_host_lookup_and_windows_launchers() {
    let attr = |name: &str, provenance, value| AttributeValue {
        declaration_name: name.into(),
        provenance,
        value: Arc::new(value),
    };
    let mut values = [
        attr("path", Explicit, Value::String("/usr/bin/bash".into())),
        attr("launcher", Default, Value::None),
        attr("launcher_maker", Default, Value::None),
    ];
    assert!(attributes(&values, "linux", "/usr/bin/bash"));
    for path in ["", "/bin/bash"] {
        values[0].value = Arc::new(Value::String(path.into()));
        assert!(!attributes(&values, "linux", "/usr/bin/bash"));
    }
    let (windows, path) = SHELLS[0];
    values[0].value = Arc::new(Value::String(path.into()));
    assert!(!attributes(&values, windows, path));
    for (index, name) in [(1, "launcher"), (2, "launcher_maker")] {
        values[index] = attr(
            name,
            Explicit,
            Value::Label(Arc::new(label(&format!(
                "@@bazel_tools//tools/launcher:{name}"
            )))),
        );
    }
    assert!(attributes(&values, windows, path));
    values[1].value = values[2].value.clone();
    assert!(!attributes(&values, windows, path));
}
