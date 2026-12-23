//! Bind the nightly implementation to its proxy and the registered hub.
//! None of the tool archives are acquired by this check.
use std::sync::Arc;

use slug_bzlmod_v2::OverrideAttributeKey as Key;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RepoRuleId;
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;
use starlark_map::small_map::SmallMap;

use super::*;

pub(super) const REPO: &str =
    "rules_rust++rust+rust_linux_x86_64__x86_64-unknown-linux-gnu__nightly_tools";
pub(super) const NAME: &str = "rust_linux_x86_64__x86_64-unknown-linux-gnu__nightly_tools";
// Bazel's rust_toolchains BUILD:560–565 is entry 62 (zero-based).
// rust/private/repositories.bzl:1077–1108 emits tools, then proxy.
pub(super) const ORDINAL: usize = 2 * 62;
const RULES: &str = "@@rules_rust+//rust/private:repositories.bzl";
const TRIPLE: &str = "x86_64-unknown-linux-gnu";
const VERSION: &str = "nightly/2025-09-14";

// MODULE.bazel:15–31. RepoSpec equality preserves nested dictionary order.
// The tools call supplies dev_components=false and omits None arguments.
fn expected() -> RepoSpec {
    let mut hashes = SmallMap::new();
    for (tool, sha) in super::super::rust_archive::hashes() {
        hashes.insert(
            Key::String(format!("2025-09-14/{tool}-nightly-{TRIPLE}.tar.xz").into()),
            Value::String(sha.into()),
        );
    }
    let string = |s: &str| Value::String(s.into());
    RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse(RULES).unwrap(),
            rule_name: "rust_toolchain_tools_repository".into(),
        },
        attributes: Arc::new(SmallMap::from_iter([
            (
                compact_str::CompactString::new("exec_triple"),
                string(TRIPLE),
            ),
            ("target_triple".into(), string(TRIPLE)),
            ("version".into(), string(VERSION)),
            ("rustfmt_version".into(), string(VERSION)),
            ("edition".into(), string("2024")),
            ("dev_components".into(), Value::Bool(false)),
            ("sha256s".into(), Value::Map(Arc::new(hashes))),
            (
                "urls".into(),
                Value::Iterable(Arc::new([string(
                    "https://static.rust-lang.org/dist/{}.tar.xz",
                )])),
            ),
        ])),
    }
}

pub(super) fn verify_spec(spec: &RepoSpec) -> Result<(), &'static str> {
    (spec == &expected())
        .then_some(())
        .ok_or("changed_rust_tools_spec")
}

pub(super) fn verify_calls(
    certificate: &HostSelectedExtensionOwnerCertificate,
) -> Result<(), &'static str> {
    // verify_certificate already matched the selected row and its complete
    // mapping to the unused demand. All rows share this owner mapping.
    let mut rows = certificate.iter();
    if rows.len() != TOOLCHAINS_ORDINAL + 1 {
        return Err("changed_rust_tools_call_count");
    }
    let (repo, _, name, mapping) = rows.nth(ORDINAL).ok_or("missing_rust_tools")?;
    let (proxy_repo, proxy, proxy_name, _) = rows.next().ok_or("missing_rust_tools_proxy")?;
    let (hub_repo, hub, hub_name, _) = rows.last().ok_or("missing_rust_tools_hub")?;
    if repo.as_str() != REPO
        || name != NAME
        || REPO.strip_suffix("_tools") != Some(proxy_repo.as_str())
        || NAME.strip_suffix("_tools") != Some(proxy_name)
        || hub_repo.as_str() != TOOLCHAINS_REPO
        || hub_name != TOOLCHAINS
        || mapping.entries().get(name) != Some(repo)
        || mapping.entries().get(proxy_name) != Some(proxy_repo)
        || mapping.entries().get(hub_name) != Some(hub_repo)
    {
        return Err("changed_rust_tools_mapping");
    }
    verify_toolchains_spec(hub)?;
    let key = Key::String(proxy_name.into());
    if !matches!(hub.attributes.get("toolchain_names"), Some(Value::Iterable(names)) if names.get(ORDINAL / 2) == Some(&Value::String(proxy_name.into())))
        || proxy.rule_id.bzl_file != CanonicalLabel::parse(RULES).unwrap()
        || proxy.rule_id.rule_name != "toolchain_repository_proxy"
        || proxy.attributes.len() != 5
    {
        return Err("changed_rust_tools_proxy");
    }
    for (attribute, column) in [
        ("toolchain", "toolchain_labels"),
        ("toolchain_type", "toolchain_types"),
        ("target_settings", "target_settings"),
        ("exec_compatible_with", "exec_compatible_with"),
        ("target_compatible_with", "target_compatible_with"),
    ] {
        let Some(Value::Map(entries)) = hub.attributes.get(column) else {
            return Err("missing_rust_tools_column");
        };
        let expected = entries.get(&key).ok_or("missing_rust_tools_entry")?;
        if proxy.attributes.get(attribute) != Some(expected) {
            return Err("changed_rust_tools_registration");
        }
    }
    Ok(())
}

#[test]
fn locked_python_paths_bind_nightly_tools_and_ordered_archive_pins() {
    let mut tools = expected();
    verify_spec(&tools).unwrap();
    let Some(Value::Map(pins)) = tools.attributes.get("sha256s") else {
        unreachable!()
    };
    let mut entries: Vec<_> = pins.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    entries.swap(0, 1);
    Arc::make_mut(&mut tools.attributes).insert(
        "sha256s".into(),
        Value::Map(Arc::new(SmallMap::from_iter(entries))),
    );
    assert!(verify_spec(&tools).is_err());
    let mut tools = expected();
    Arc::make_mut(&mut tools.attributes).insert("dev_components".into(), Value::Bool(true));
    assert!(verify_spec(&tools).is_err());
    let mut tools = expected();
    Arc::make_mut(&mut tools.attributes).insert(
        "target_triple".into(),
        Value::String("aarch64-unknown-linux-gnu".into()),
    );
    assert!(verify_spec(&tools).is_err());
}

#[test]
fn locked_python_paths_require_the_nightly_tools_slot() {
    check_reservation_route(
        REPO,
        NAME,
        ORDINAL,
        RULES,
        "rust_toolchain_tools_repository",
    );
}
