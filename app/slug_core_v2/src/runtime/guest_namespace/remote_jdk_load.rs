//! rules_java 9.1.0 registers generated configuration packages. The JDK
//! itself is only the implementation label, never a load or analysis root.
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_identity_v2::ApparentRepoName;
use slug_loading_v2::AliasActual;
use slug_loading_v2::AttributeProvenance::Default;
use slug_loading_v2::AttributeProvenance::Explicit;
use slug_loading_v2::CoercedAttributeValue as Value;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::package::NativeToolchainTarget;

use super::*;
use crate::runtime::dice::source_preparation::locked_query::REMOTE_JDKS;
use crate::runtime::dice::source_preparation::locked_query::RemoteJdk;

const BUILD: &str = "BUILD.bazel";
const PREFIXED: &str = "prefix_version_setting";
const VERSION: &str = "version_setting";
const ALIAS: &str = "version_or_prefix_version_setting";

pub(super) fn pending(
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
    config: RemoteJdk,
) -> Result<PathObservationDemand, NativeDemandSessionError> {
    let slot = demand
        .find_in(command.current_workspace_epoch())
        .ok()
        .flatten()
        .ok_or_else(|| refused("missing_remote_jdk_slot"))?
        .reservation();
    if slot.repository().as_str() != config.repo || slot.ordinal() != config.ordinal {
        return Err(refused("foreign_remote_jdk_slot"));
    }
    let file = PathObservationDemand::new(
        PathObservationNamespace::Materialization(slot.instance()),
        NormalizedAbsolutePath::new(slot.display_root().as_path().join(BUILD))
            .map_err(|_| refused("invalid_remote_jdk_build_path"))?,
        PathObservationOperation::FileBytes,
    );
    if command.path_observations.get(&file).is_some() {
        return Err(refused("reused_remote_jdk_build"));
    }
    Ok(file)
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
    pending: &PathObservationDemand,
    config: RemoteJdk,
) -> Result<(), NativeDemandSessionError> {
    if demand.key().repository().as_str() != config.repo || demand.key().ordinal() != config.ordinal
    {
        return Err(refused("changed_remote_jdk_slot"));
    }
    let inventory = toolchain_load::registered_package_with_read(
        tx,
        command,
        demand,
        BUILD,
        |file, bytes| {
            if file != pending {
                return Err("changed_remote_jdk_build");
            }
            config.verify_build(bytes)
        },
        |selected| {
            let mut rows = selected
                .toolchains()
                .filter(|row| row.mapping_context().as_str() == "rules_java+");
            // MODULE.bazel:35-117. Registration order differs from extension call order.
            if !rows.by_ref().take(3).map(|row| row.raw_pattern()).eq([
                "//toolchains:all",
                "@local_jdk//:runtime_toolchain_definition",
                "@local_jdk//:bootstrap_runtime_toolchain_definition",
            ]) {
                return Err("changed_java_registration_prefix");
            }
            let remote = rows.enumerate().map(|(index, row)| {
                let target = REMOTE_JDKS.get(index).and_then(|expected| {
                    let alias = ApparentRepoName::new(expected.name).unwrap();
                    row.mapping_target(&alias).map(|repo| repo.as_str())
                });
                (row.raw_pattern(), target)
            });
            registrations(remote)
                .then_some(())
                .ok_or("changed_remote_jdk_registrations")
        },
    )
    .await?;
    let loaded = inventory
        .result()
        .loaded()
        .map_err(|_| refused("remote_jdk_load"))?;
    let [prefixed, version, alias, runtime, bootstrap] = loaded.targets.as_slice() else {
        return Err(refused("wrong_remote_jdk_inventory"));
    };
    if !loaded.direct_load_roots.is_empty()
        || !loaded.reachable_loads.is_empty()
        || [prefixed, version, alias].iter().any(|target| {
            !target.visibility_explicit()
                || !loaded
                    .effective_visibility(target)
                    .is_some_and(|v| v.is_private())
        })
    {
        return Err(refused("changed_remote_jdk_package"));
    }
    let prefix = format!("remotejdk_{}", config.version);
    for (setting, name, flag) in [
        (prefixed, PREFIXED, prefix.as_str()),
        (version, VERSION, config.version),
    ] {
        let PackageTargetKind::ConfigSetting { declaration } = &setting.kind else {
            return Err(refused("missing_remote_jdk_setting"));
        };
        if setting.name != name
            || declaration.values().provenance() != Explicit
            || !matches!(declaration.values().value().as_ref(), [(key, value)]
                if key.as_str() == "java_runtime_version" && value.as_str() == flag)
            || !declaration.define_values().value().is_empty()
            || !declaration.flag_values().value().is_empty()
            || !declaration.constraint_values().value().is_empty()
        {
            return Err(refused("changed_remote_jdk_setting"));
        }
    }
    if alias.name != ALIAS
        || !matches!(&alias.kind,
        PackageTargetKind::Alias { actual: AliasActual::Visible(actual) }
            if selector(config, actual))
    {
        return Err(refused("changed_remote_jdk_alias"));
    }
    for (target, name, ty, is_bootstrap) in [
        (runtime, "toolchain", "runtime_toolchain_type", false),
        (
            bootstrap,
            "bootstrap_runtime_toolchain",
            "bootstrap_runtime_toolchain_type",
            true,
        ),
    ] {
        let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
            toolchain_type,
            implementation,
            exec_compatible_with,
            target_compatible_with,
            use_target_platform_constraints,
            target_settings,
        }) = &target.kind
        else {
            return Err(refused("missing_remote_jdk_toolchain"));
        };
        if target.name != name
            || !label(toolchain_type, "bazel_tools", "tools/jdk", ty)
            || implementation
                .package()
                .repo()
                .as_str()
                .strip_prefix("rules_java++toolchains+")
                != Some(config.archive)
            || !implementation.package().package().as_str().is_empty()
            || implementation.target().as_str() != "jdk"
            || use_target_platform_constraints.provenance() != Default
            || *use_target_platform_constraints.value()
            || target_settings.provenance() != Explicit
            || !matches!(target_settings.value(), Value::LabelList(settings)
                if matches!(settings.as_ref(), [setting] if label(setting, config.repo, "", ALIAS)))
            || exec_compatible_with.provenance() != if is_bootstrap { Explicit } else { Default }
            || target_compatible_with.provenance() != if is_bootstrap { Default } else { Explicit }
            || !constraints(
                config,
                is_bootstrap,
                exec_compatible_with.value(),
                target_compatible_with.value(),
            )
        {
            return Err(refused("changed_remote_jdk_toolchain"));
        }
    }
    Ok(())
}

fn registrations<'a>(rows: impl Iterator<Item = (&'a str, Option<&'a str>)>) -> bool {
    rows.map(|(pattern, repo)| {
        (
            pattern
                .strip_prefix('@')
                .and_then(|p| p.strip_suffix("//:all")),
            repo,
        )
    })
    .eq(REMOTE_JDKS
        .iter()
        .map(|config| (Some(config.name), Some(config.repo))))
}

fn label(value: &CanonicalLabel, repo: &str, package: &str, target: &str) -> bool {
    value.package().repo().as_str() == repo
        && value.package().package().as_str() == package
        && value.target().as_str() == target
}

fn selector(config: RemoteJdk, actual: &Value) -> bool {
    let Value::Selector {
        branches,
        default: Some(default),
        no_match_error: None,
    } = actual
    else {
        return false;
    };
    let local = |value: &Value, name: &str| matches!(value, Value::Label(l) if label(l, config.repo, "", name));
    matches!(branches.as_ref(), [(key, matched)] if label(key, config.repo, "", VERSION)
        && local(matched, VERSION) && local(default, PREFIXED))
}

// toolchains/remote_java_repository.bzl:75-100 constrains different axes.
// A bootstrap runtime must match the execution platform, not the target.
fn constraints(
    config: RemoteJdk,
    bootstrap: bool,
    exec: &[CanonicalLabel],
    target: &[CanonicalLabel],
) -> bool {
    let (platform, empty) = if bootstrap {
        (exec, target)
    } else {
        (target, exec)
    };
    empty.is_empty()
        && matches!(platform, [os, cpu]
        if label(os, "platforms", "os", config.os) && label(cpu, "platforms", "cpu", config.cpu))
}

#[test]
fn locked_remote_jdk_load_requires_module_order_and_exact_wildcards() {
    let mut rows = REMOTE_JDKS.map(|row| (format!("@{}//:all", row.name), Some(row.repo)));
    let valid = |rows: &[(String, Option<&str>)]| {
        registrations(rows.iter().map(|(pattern, repo)| (pattern.as_str(), *repo)))
    };
    assert!(valid(&rows));
    assert!(!valid(&rows[..36]));
    rows.swap(0, 1); // Extension call order is not registration order.
    assert!(!valid(&rows));
    rows.swap(0, 1);
    rows[1].1 = rows[0].1;
    assert!(!valid(&rows));
    rows[1].1 = Some(REMOTE_JDKS[1].repo);
    rows[0].0 = format!("@{}//:*", REMOTE_JDKS[0].name);
    assert!(!valid(&rows));
}

#[test]
fn locked_remote_jdk_load_keeps_version_and_default_in_the_same_package() {
    let config = REMOTE_JDKS[0];
    let local = |name| CanonicalLabel::parse(&format!("@@{}//:{name}", config.repo)).unwrap();
    let actual = |key, matched, default| Value::Selector {
        branches: Arc::from([(local(key), Arc::new(Value::label(local(matched))))]),
        default: Some(Arc::new(Value::label(local(default)))),
        no_match_error: None,
    };
    let good = actual(VERSION, VERSION, PREFIXED);
    assert!(selector(config, &good));
    assert!(!selector(REMOTE_JDKS[1], &good));
    assert!(!selector(config, &actual(PREFIXED, VERSION, PREFIXED)));
    assert!(!selector(config, &actual(VERSION, PREFIXED, VERSION)));
    assert!(!selector(config, &actual(VERSION, VERSION, VERSION)));
}

#[test]
fn locked_remote_jdk_load_distinguishes_the_two_platform_axes() {
    let row = REMOTE_JDKS[0];
    let linux = [
        CanonicalLabel::parse("@@platforms//os:linux").unwrap(),
        CanonicalLabel::parse("@@platforms//cpu:x86_64").unwrap(),
    ];
    assert!(constraints(row, false, &[], &linux));
    assert!(constraints(row, true, &linux, &[]));
    assert!(!constraints(row, false, &linux, &[]));
    assert!(!constraints(row, true, &[], &linux));
    assert!(!constraints(row, true, &linux, &linux));
    assert!(!constraints(REMOTE_JDKS[1], true, &linux, &[]));
    let reversed = [linux[1].clone(), linux[0].clone()];
    assert!(!constraints(row, false, &[], &reversed));
}
