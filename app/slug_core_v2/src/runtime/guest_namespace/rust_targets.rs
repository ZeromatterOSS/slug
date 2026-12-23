//! Inspect Loading's actual package after the root consumes the last glob.
//! All labels are canonical, and every source belongs to the issued root.
use slug_identity_v2::PackageIdentifier;
use slug_loading_v2::AliasActual;
use slug_loading_v2::AttributeProvenance::Explicit;
use slug_loading_v2::AttributeValue;
use slug_loading_v2::CoercedAttributeValue as Value;
use slug_loading_v2::HostPackageInventoryObservationKey;
use slug_loading_v2::LoadedPackage;
use slug_loading_v2::PackageTargetKind;

use super::*;

const STD: &str = "rust_std-x86_64-unknown-linux-gnu";
const LLD: &str = "lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld";
const OBJCOPY: &str = "lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-objcopy";
const LINKER_DATA: [&str; 5] = [
    "lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/ld.lld",
    "lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/ld64.lld",
    "lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/lld-link",
    "lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/wasm-ld",
    "lib/rustlib/x86_64-unknown-linux-gnu/bin/wasm-component-ld",
];

// The excluded source does not itself match *-ld. Only checking the
// expansion would miss a changed exclusion or allow_empty setting.
fn specifications() -> [GlobSpec; 5] {
    let spec = |includes: &[&str], excludes: &[&str]| {
        GlobSpec::new(includes, excludes, true, true).unwrap()
    };
    [
        spec(&PATTERNS, &[]),
        spec(
            &[
                "lib/rustlib/x86_64-unknown-linux-gnu/bin/*-ld",
                "lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/*",
            ],
            &[LLD],
        ),
        spec(&[OBJCOPY], &[]),
        spec(
            &["lib/rustlib/x86_64-unknown-linux-gnu/lib/libLLVM*.so*"],
            &[],
        ),
        spec(
            &[
                "lib/rustlib/x86_64-unknown-linux-gnu/lib/*.rlib",
                "lib/rustlib/x86_64-unknown-linux-gnu/lib/*.rmeta",
                "lib/rustlib/x86_64-unknown-linux-gnu/lib/*.so*",
                "lib/rustlib/x86_64-unknown-linux-gnu/lib/*.a",
                "lib/rustlib/x86_64-unknown-linux-gnu/lib/self-contained/**",
            ],
            &[],
        ),
    ]
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    issued: &RepositoryMaterializationRequest,
    live: &RepositoryWorkspaceRealization,
    files: Vec<CompactString>,
) -> Result<(), NativeDemandSessionError> {
    let package = PackageIdentifier::new(issued.id.canonical_repo.clone(), PackagePath::root());
    let key = HostPackageInventoryObservationKey::new(issued.id.workspace.clone(), package.clone());
    let Ok(SourcePreparationOutcome::Complete(Ok(inventory))) = tx.compute(&key).await else {
        return Err(refused("unresolved_rust_inventory"));
    };
    let loaded = inventory
        .result()
        .loaded()
        .map_err(|_| refused("failed_rust_inventory"))?;
    let namespace = PathObservationNamespace::Materialization(live.reservation().instance());
    let mut inputs = 0;
    for (demand, value) in command.path_observations.observations().iter() {
        if demand.namespace() == namespace {
            if inventory.observations().get(demand) != Some(value) {
                return Err(refused("foreign_rust_inventory_input"));
            }
            inputs += 1;
        }
    }
    if inputs != rust_package::TARGETS_END {
        return Err(refused("unexpected_rust_inventory_inputs"));
    }
    check(loaded, &package, files).map_err(refused)
}

fn labels<'a>(
    package: &PackageIdentifier,
    actual: impl Iterator<Item = &'a CanonicalLabel>,
    expected: &[impl AsRef<str>],
) -> bool {
    actual
        .map(|label| (label.package(), label.target().as_str()))
        .eq(expected.iter().map(|name| (package, name.as_ref())))
}

fn explicit<'a>(attrs: &'a [AttributeValue], name: &str) -> Option<&'a Value> {
    attrs
        .iter()
        .find(|a| a.declaration_name == name && a.provenance == Explicit)
        .map(|a| a.value.as_ref())
}

fn linkage(attrs: &[AttributeValue], package: &PackageIdentifier) -> bool {
    [
        ("rust_doc", "rustdoc"), ("rust_std", STD), ("rustc", "rustc"),
        ("linker", "rust-lld"), ("rust_objcopy", "rust-objcopy"),
        ("rustfmt", "rustfmt_bin"), ("cargo", "cargo"),
        ("clippy_driver", "clippy_driver_bin"), ("cargo_clippy", "cargo_clippy_bin"),
        ("llvm_cov", "llvm_cov_bin"), ("llvm_profdata", "llvm_profdata_bin"),
        ("llvm_lib", "llvm_lib"), ("rustc_lib", "rustc_lib"),
    ].into_iter().all(|(attr, target)| {
        matches!(explicit(attrs, attr), Some(Value::Label(label))
            if label.package() == package && label.target().as_str() == target)
    }) && [
        ("channel", "nightly"), ("iso_date", "2025-09-14"), ("version", "1.91.0"),
        ("exec_triple", "x86_64-unknown-linux-gnu"), ("target_triple", "x86_64-unknown-linux-gnu"),
        ("linker_type", "direct"), ("default_edition", "2024"),
        ("binary_ext", ""), ("staticlib_ext", ".a"), ("dylib_ext", ".so"),
    ].into_iter().all(|(attr, text)| {
        matches!(explicit(attrs, attr), Some(Value::String(value)) if value.as_str() == text)
    }) && matches!(explicit(attrs, "stdlib_linkflags"), Some(Value::StringList(flags))
        if flags.iter().map(CompactString::as_str).eq(["-ldl", "-lpthread"]))
}

fn check(
    loaded: &LoadedPackage,
    package: &PackageIdentifier,
    files: Vec<CompactString>,
) -> Result<(), &'static str> {
    if loaded.used_globs != specifications() {
        return Err("changed_rust_glob_calls");
    }
    let listing = PackageListing::new(files, vec![], vec![], vec![]);
    let expand = |index| {
        expand_glob(&listing, &loaded.used_globs[index]).map_err(|_| "invalid_rust_expansion")
    };
    let libraries = expand(0)?;
    let data = expand(1)?;
    let objcopy = expand(2)?;
    let llvm = expand(3)?;
    let std = expand(4)?;
    if libraries != MATCHES
        || data != LINKER_DATA
        || objcopy != [OBJCOPY]
        || llvm != MATCHES[3..5]
        || std.len() != TARGET_LIB.rows - 1
        || !std.iter().all(|file| {
            file.strip_prefix(TARGET_LIB.prefix)
                .is_some_and(|name| !name.contains('/'))
        })
    {
        return Err("changed_rust_tool_matches");
    }
    let [shell, rust] = loaded.direct_load_roots.as_ref() else {
        return Err("wrong_rust_load_count");
    };
    if shell.label != CanonicalLabel::parse("@@rules_shell+//shell:sh_binary.bzl").unwrap()
        || rust.label != CanonicalLabel::parse("@@rules_rust+//rust:toolchain.bzl").unwrap()
    {
        return Err("changed_rust_load_order");
    }
    let [
        rustc,
        libs,
        doc,
        linker,
        copy,
        clippy,
        cargo_clippy,
        cargo,
        fmt_bin,
        fmt,
        llvm_lib,
        cov,
        profdata,
        stdlib,
        alias,
        toolchain,
    ] = loaded.targets.as_slice()
    else {
        return Err("wrong_rust_target_count");
    };
    if loaded.targets.iter().any(|t| {
        !t.visibility_explicit()
            || !loaded
                .effective_visibility(t)
                .is_some_and(|v| v.is_public())
    }) {
        return Err("changed_rust_visibility");
    }
    for (target, name, expected) in [
        (rustc, "rustc", &["bin/rustc"][..]),
        (libs, "rustc_lib", &MATCHES),
        (doc, "rustdoc", &["bin/rustdoc"]),
        (linker, "rust-lld", &[LLD]),
        (copy, "rust-objcopy", &[OBJCOPY]),
        (clippy, "clippy_driver_bin", &["bin/clippy-driver"]),
        (cargo_clippy, "cargo_clippy_bin", &["bin/cargo-clippy"]),
        (cargo, "cargo", &["bin/cargo"]),
        (fmt_bin, "rustfmt_bin", &["bin/rustfmt"]),
        (llvm_lib, "llvm_lib", &MATCHES[3..5]),
        (
            cov,
            "llvm_cov_bin",
            &["lib/rustlib/x86_64-unknown-linux-gnu/bin/llvm-cov"],
        ),
        (
            profdata,
            "llvm_profdata_bin",
            &["lib/rustlib/x86_64-unknown-linux-gnu/bin/llvm-profdata"],
        ),
    ] {
        if target.name != name
            || !matches!(&target.kind, PackageTargetKind::Filegroup { srcs, srcs_explicit: true }
            if labels(package, srcs.iter(), expected))
        {
            return Err("changed_rust_filegroup");
        }
    }
    let Some((_, attr)) = loaded
        .native_attributes("rust-lld")
        .and_then(|attrs| attrs.get("data"))
    else {
        return Err("missing_rust_linker_data");
    };
    if attr.provenance != Explicit
        || !matches!(&attr.value, Value::LabelList(actual)
        if labels(package, actual.iter().map(AsRef::as_ref), &data))
    {
        return Err("changed_rust_linker_data");
    }
    if alias.name != "rust_lib-x86_64-unknown-linux-gnu"
        || !matches!(&alias.kind, PackageTargetKind::Alias { actual: AliasActual::Visible(Value::Label(label)) }
            if label.package() == package && label.target().as_str() == STD)
    {
        return Err("changed_rust_std_alias");
    }
    let rule = |target: &slug_loading_v2::PackageTarget, name: &str, class: &str| {
        target.name == name
            && target
                .rule_capability()
                .is_some_and(|r| r.rule_class == class)
    };
    if !rule(fmt, "rustfmt", "sh_binary")
        || !matches!(&fmt.kind, PackageTargetKind::StarlarkRule(sh)
        if matches!(explicit(sh.values(), "srcs"), Some(Value::LabelList(srcs))
            if labels(package, srcs.iter().map(AsRef::as_ref), &["rustfmt_bin"])))
    {
        return Err("changed_rustfmt_binary");
    }
    let (PackageTargetKind::StarlarkRule(group), PackageTargetKind::StarlarkRule(implementation)) =
        (&stdlib.kind, &toolchain.kind)
    else {
        return Err("missing_rust_rules");
    };
    if !rule(stdlib, STD, "rust_stdlib_filegroup")
        || !rule(toolchain, "rust_toolchain", "rust_toolchain")
        || group.definition_source() != implementation.definition_source()
        || group.definition_source().label
            != CanonicalLabel::parse("@@rules_rust+//rust/private:toolchain.bzl").unwrap()
        || !loaded
            .reachable_loads
            .contains(group.definition_source().as_ref())
    {
        return Err("changed_rust_rules");
    }
    if !matches!(explicit(group.values(), "srcs"), Some(Value::LabelList(srcs))
        if labels(package, srcs.iter().map(AsRef::as_ref), &std))
    {
        return Err("changed_rust_std_sources");
    }
    if !linkage(implementation.values(), package) {
        return Err("changed_rust_toolchain_links");
    }
    Ok(())
}

#[test]
fn locked_rust_tools_targets_distinguish_exclusion_from_linker_results() {
    let specs = specifications();
    let mut files = LINKER_DATA.map(CompactString::from).to_vec();
    files.extend([LLD.into(), OBJCOPY.into()]);
    let listing = PackageListing::new(files, vec![], vec![], vec![]);
    let no_exclusion = GlobSpec::new(
        [
            "lib/rustlib/x86_64-unknown-linux-gnu/bin/*-ld",
            "lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/*",
        ],
        [] as [&str; 0],
        true,
        true,
    )
    .unwrap();
    assert_ne!(specs[1], no_exclusion);
    for spec in [&specs[1], &no_exclusion] {
        assert_eq!(expand_glob(&listing, spec).unwrap(), LINKER_DATA);
    }
    assert_eq!(expand_glob(&listing, &specs[2]).unwrap(), [OBJCOPY]);
}

#[test]
fn locked_rust_tools_targets_keep_recursion_in_std_only() {
    let nested = "lib/rustlib/x86_64-unknown-linux-gnu/lib/self-contained/one/two.o";
    let mut files = MATCHES.map(CompactString::from).to_vec();
    files.push(nested.into());
    let listing = PackageListing::new(files, vec![], vec![], vec![]);
    let specs = specifications();
    assert_eq!(expand_glob(&listing, &specs[0]).unwrap(), MATCHES);
    assert_eq!(expand_glob(&listing, &specs[3]).unwrap(), MATCHES[3..5]);
    assert_eq!(
        expand_glob(&listing, &specs[4]).unwrap(),
        [MATCHES[3], MATCHES[4], MATCHES[5], nested]
    );
}

#[test]
fn locked_rust_tools_targets_require_canonical_ordered_sources() {
    let label = |s| CanonicalLabel::parse(s).unwrap();
    let first = label("@@tools//:rust-lld");
    let second = label("@@tools//:rust-objcopy");
    let check = |rows: &[CanonicalLabel]| {
        labels(first.package(), rows.iter(), &["rust-lld", "rust-objcopy"])
    };
    assert!(check(&[first.clone(), second.clone()]));
    assert!(!check(&[second.clone(), first.clone()]));
    assert!(!check(&[first.clone(), label("@@other//:rust-objcopy")]));
    assert!(!check(&[first.clone(), label("@@tools//sub:rust-objcopy")]));
    assert!(!check(std::slice::from_ref(&first)));
}
