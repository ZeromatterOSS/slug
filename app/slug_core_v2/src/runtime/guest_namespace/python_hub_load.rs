//! Observe the hub's registrations without resolving a toolchain, selecting
//! an interpreter or requesting any of the implementation repositories.
use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_loading_v2::AttributeProvenance::Default;
use slug_loading_v2::AttributeProvenance::Explicit;
use slug_loading_v2::BzlModuleIdentity;
use slug_loading_v2::CoercedAttributeValue as Value;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::package::NativeToolchainTarget;

use super::python_hub_spec::PLATFORMS;
use super::*;
use crate::runtime::dice::source_preparation::locked_query::PYTHON_HUB_REPO;

// rules_python 1.7.0 python/private/{py_toolchain_suite,toolchain_types}.bzl.
const TYPES: [(&str, &str, &str); 3] = [
    ("toolchain", "python:toolchain_type", "python_runtimes"),
    (
        "py_cc_toolchain",
        "python/cc:toolchain_type",
        "py_cc_toolchain",
    ),
    (
        "py_exec_tools_toolchain",
        "python:exec_tools_toolchain_type",
        "py_exec_tools_toolchain",
    ),
];
const SUITE: registry_read::BaseFile = registry_read::BaseFile {
    path: "python/private/py_toolchain_suite.bzl",
    len: 9_922,
    sha256: "547f60bef82e5308b34b14565932463e46ee946e8dbe11412fb13b9138de79a0",
};
const ENABLED: &str = "@@rules_python+//python/config_settings:is_exec_tools_toolchain_enabled";
const FREETHREADED_NO: &str = "@@rules_python+//python/config_settings:_is_py_freethreaded_no";

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
    pending: &PathObservationDemand,
) -> Result<(), NativeDemandSessionError> {
    if demand.key().repository().as_str() != PYTHON_HUB_REPO {
        return Err(refused("foreign_python_hub"));
    }
    let suite = Profile::RulesPython
        .issued_file(command, SUITE.path)
        .map_err(refused)?;
    SUITE.verify(&command.path_observations, &suite)?;
    let inventory = toolchain_load::registered_package_with_read(
        tx,
        command,
        demand,
        "BUILD.bazel",
        |file, bytes| {
            if file != pending {
                return Err("changed_python_hub_build");
            }
            locked_query::verify_python_hub_build(bytes)
        },
        host_reservation::python::registration,
    )
    .await?;
    let loaded = inventory
        .result()
        .loaded()
        .map_err(|_| refused("python_hub_package_load"))?;
    if inventory.observations().get(&suite) != command.path_observations.get(&suite)
        || !loads(&loaded.direct_load_roots, &loaded.reachable_loads)
    {
        return Err(refused("wrong_python_hub_load"));
    }
    let mut index = 0;
    for row in &loaded.targets {
        // A literal 'all' wins over the registration wildcard. Library,
        // config_setting and alias declarations are not toolchain rows.
        if row.name == "all" {
            return Err(refused("ambiguous_python_wildcard"));
        }
        let PackageTargetKind::NativeToolchain(native) = &row.kind else {
            continue;
        };
        let NativeToolchainTarget::Toolchain {
            toolchain_type,
            implementation,
            exec_compatible_with,
            target_compatible_with,
            use_target_platform_constraints,
            target_settings,
        } = native
        else {
            return Err(refused("unexpected_python_target"));
        };
        let exec_tools = index % TYPES.len() == 2;
        if exec_compatible_with.provenance() != Explicit
            || target_compatible_with.provenance() != if exec_tools { Default } else { Explicit }
            || use_target_platform_constraints.provenance() != Default
            || *use_target_platform_constraints.value()
            || target_settings.provenance() != Explicit
            || !declaration(
                index,
                &row.name,
                toolchain_type,
                implementation,
                exec_compatible_with.value(),
                target_compatible_with.value(),
                target_settings.value(),
            )
        {
            return Err(refused("changed_python_toolchain"));
        }
        index += 1;
    }
    (index == PLATFORMS.len() * TYPES.len())
        .then_some(())
        .ok_or_else(|| refused("missing_python_toolchain"))
}

fn label(text: &str) -> CanonicalLabel {
    CanonicalLabel::parse(text).unwrap()
}

fn loads(direct: &[BzlModuleIdentity], reachable: &[BzlModuleIdentity]) -> bool {
    let [suite, library] = direct else {
        return false;
    };
    suite.label == label("@@rules_python+//python/private:py_toolchain_suite.bzl")
        && suite.source.archive_coordinate()
            == Some((suite.label.package().repo(), Path::new(SUITE.path)))
        && library.label == label("@@bazel_skylib+//:bzl_library.bzl")
        && direct.iter().all(|root| reachable.contains(root))
}

fn declaration(
    index: usize,
    name: &str,
    ty: &CanonicalLabel,
    implementation: &CanonicalLabel,
    exec: &[CanonicalLabel],
    target: &[CanonicalLabel],
    settings: &Value,
) -> bool {
    let suite = index / TYPES.len();
    let Some(&(triple, os, cpu)) = PLATFORMS.get(suite) else {
        return false;
    };
    let kind = index % TYPES.len();
    let (suffix, expected_type, leaf) = TYPES[kind];
    let prefix = format!("_{suite:04}_python_3_11_{triple}");
    let (axis, empty) = if kind == 2 {
        (exec, target)
    } else {
        (target, exec)
    };
    if !empty.is_empty()
        || axis
            != [
                label(&format!("@@platforms//os:{os}")),
                label(&format!("@@platforms//cpu:{cpu}")),
            ]
        || name != format!("{prefix}_{suffix}")
        || ty != &label(&format!("@@rules_python+//{expected_type}"))
        || implementation
            != &label(&format!(
                "@@rules_python++python+python_3_11_{triple}//:{leaf}"
            ))
    {
        return false;
    }

    // Preserve the select expression. The disabled branch deliberately
    // names the enabling condition itself so it can never match.
    let settings = if kind == 2 {
        let Value::Selector {
            branches,
            default: Some(default),
            no_match_error: None,
        } = settings
        else {
            return false;
        };
        let [(key, matched)] = branches.as_ref() else {
            return false;
        };
        if key != &label(ENABLED) || default.as_ref() != &Value::label_list([label(ENABLED)]) {
            return false;
        }
        matched.as_ref()
    } else {
        settings
    };
    let group = label(&format!(
        "@@{PYTHON_HUB_REPO}//:{prefix}_version_setting_3.11.14"
    ));
    let libc = (os == "linux").then(|| {
        let abi = if triple.ends_with("-musl") {
            "musl"
        } else {
            "glibc"
        };
        label(&format!(
            "@@rules_python+//python/config_settings:_is_py_linux_libc_{abi}"
        ))
    });
    settings == &Value::label_list([group, label(FREETHREADED_NO)].into_iter().chain(libc))
}

#[test]
fn locked_python_hub_requires_ordered_runtime_and_cc_implementations() {
    let target = [
        label("@@platforms//os:linux"),
        label("@@platforms//cpu:ppc"),
    ];
    let settings = Value::label_list([
        label(
            "@@rules_python++python+pythons_hub//:_0003_python_3_11_ppc64le-unknown-linux-gnu_version_setting_3.11.14",
        ),
        label(FREETHREADED_NO),
        label("@@rules_python+//python/config_settings:_is_py_linux_libc_glibc"),
    ]);
    let runtime =
        label("@@rules_python++python+python_3_11_ppc64le-unknown-linux-gnu//:python_runtimes");
    let cc =
        label("@@rules_python++python+python_3_11_ppc64le-unknown-linux-gnu//:py_cc_toolchain");
    let ty = label("@@rules_python+//python:toolchain_type");
    let cc_ty = label("@@rules_python+//python/cc:toolchain_type");
    let name = "_0003_python_3_11_ppc64le-unknown-linux-gnu_toolchain";
    let cc_name = "_0003_python_3_11_ppc64le-unknown-linux-gnu_py_cc_toolchain";
    let check = |i, name, ty, implementation| {
        declaration(i, name, ty, implementation, &[], &target, &settings)
    };
    assert!(check(9, name, &ty, &runtime));
    assert!(check(10, cc_name, &cc_ty, &cc));
    assert!(!check(10, name, &ty, &runtime));
    assert!(!check(9, name, &cc_ty, &runtime));
    assert!(!check(10, cc_name, &cc_ty, &runtime));
    assert!(!check(30, name, &ty, &runtime));
}

#[test]
fn locked_python_hub_keeps_exec_axis_and_both_selector_branches() {
    let axis = [
        label("@@platforms//os:linux"),
        label("@@platforms//cpu:x86_64"),
    ];
    let name = "_0009_python_3_11_x86_64-unknown-linux-musl_py_exec_tools_toolchain";
    let ty = label("@@rules_python+//python:exec_tools_toolchain_type");
    let implementation = label(
        "@@rules_python++python+python_3_11_x86_64-unknown-linux-musl//:py_exec_tools_toolchain",
    );
    let select = |libc, fallback| Value::Selector {
        branches: Arc::from([(
            label(ENABLED),
            Arc::new(Value::label_list([
                label(
                    "@@rules_python++python+pythons_hub//:_0009_python_3_11_x86_64-unknown-linux-musl_version_setting_3.11.14",
                ),
                label(FREETHREADED_NO),
                label(libc),
            ])),
        )]),
        default: Some(Arc::new(Value::label_list([label(fallback)]))),
        no_match_error: None,
    };
    let musl = "@@rules_python+//python/config_settings:_is_py_linux_libc_musl";
    let glibc = "@@rules_python+//python/config_settings:_is_py_linux_libc_glibc";
    let good = select(musl, ENABLED);
    let check = |exec: &[CanonicalLabel], target: &[CanonicalLabel], settings: &Value| {
        declaration(29, name, &ty, &implementation, exec, target, settings)
    };
    assert!(check(&axis, &[], &good));
    assert!(!check(&[], &axis, &good));
    assert!(!check(&axis, &axis, &good));
    assert!(!check(&axis, &[], &select(glibc, ENABLED)));
    assert!(!check(&axis, &[], &select(musl, FREETHREADED_NO)));
}
