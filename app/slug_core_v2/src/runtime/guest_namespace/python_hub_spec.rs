//! Values passed by rules_python 1.7.0 python/private/python.bzl to hub_repo.
//! Check the issued RepoSpec before any file operation is admitted.
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::OverrideAttributeKey as Key;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RepoSpec;

use crate::runtime::dice::source_preparation::locked_query::verify_python_hub_rule;

// python/versions.bzl PLATFORMS in the order retained for 3.11.14 by
// python_register_toolchains. In particular, ppc64le uses the "ppc" CPU.
pub(super) const PLATFORMS: [(&str, &str, &str); 10] = [
    ("aarch64-apple-darwin", "macos", "aarch64"),
    ("aarch64-pc-windows-msvc", "windows", "aarch64"),
    ("aarch64-unknown-linux-gnu", "linux", "aarch64"),
    ("ppc64le-unknown-linux-gnu", "linux", "ppc"),
    ("riscv64-unknown-linux-gnu", "linux", "riscv64"),
    ("s390x-unknown-linux-gnu", "linux", "s390x"),
    ("x86_64-apple-darwin", "macos", "x86_64"),
    ("x86_64-pc-windows-msvc", "windows", "x86_64"),
    ("x86_64-unknown-linux-gnu", "linux", "x86_64"),
    ("x86_64-unknown-linux-musl", "linux", "x86_64"),
];

fn text(value: &Value) -> Result<&str, &'static str> {
    match value {
        Value::String(s) => Ok(s.as_str()),
        _ => Err("python_hub_string"),
    }
}

fn strings(value: &Value, expected: &[&str]) -> bool {
    matches!(value, Value::Iterable(items) if items.len() == expected.len()
        && items.iter().zip(expected).all(|(item, want)| text(item) == Ok(*want)))
}

fn entry<'a>(
    value: &'a Value,
    count: usize,
    index: usize,
    key: &str,
) -> Result<&'a Value, &'static str> {
    if let Value::Map(map) = value
        && map.len() == count
        && let Some((Key::String(actual), item)) = map.get_index(index)
        && actual.as_str() == key
    {
        return Ok(item);
    }
    Err("python_hub_map_order")
}

fn versions(catalog: &Value, mapping: &Value) -> Result<(), &'static str> {
    // SHA-256 of each PYTHON_VERSIONS string from the pinned hub's
    // versions.bzl followed by one NUL, in order.
    let Value::Iterable(items) = catalog else {
        return Err("python_hub_catalog");
    };
    if items.len() != 55 {
        return Err("python_hub_catalog");
    }
    let mut digest = Sha256::new();
    for item in items.iter() {
        let version = text(item)?;
        if version.len() > 8 || version.contains('\0') {
            return Err("python_hub_version");
        }
        digest.update(version.as_bytes());
        digest.update([0]);
    }
    if hex::encode(digest.finalize())
        != "aa9a12798d2de32bbd7a7dbe26f3c9fbb3926fa9f4f63b299a41b2ebc7c2a8da"
    {
        return Err("python_hub_version_order");
    }
    const MINORS: [&str; 8] = [
        "3.8.20", "3.9.24", "3.10.19", "3.11.14", "3.12.12", "3.13.9", "3.14.0", "3.15.0a1",
    ];
    for (i, full) in MINORS.into_iter().enumerate() {
        let (minor, _) = full.rsplit_once('.').unwrap();
        if text(entry(mapping, MINORS.len(), i, minor)?)? != full {
            return Err("python_hub_minor_mapping");
        }
    }
    Ok(())
}

fn matches_platform(
    (platform, os, cpu): (&str, &str, &str),
    compatible: &Value,
    settings: &Value,
) -> bool {
    const GIL: &str = "@@rules_python+//python/config_settings:_is_py_freethreaded_no";
    const GLIBC: &str = "@@rules_python+//python/config_settings:_is_py_linux_libc_glibc";
    const MUSL: &str = "@@rules_python+//python/config_settings:_is_py_linux_libc_musl";
    strings(
        compatible,
        &[
            &format!("@platforms//os:{os}"),
            &format!("@platforms//cpu:{cpu}"),
        ],
    ) && if os == "linux" {
        strings(
            settings,
            &[
                GIL,
                if platform.ends_with("-musl") {
                    MUSL
                } else {
                    GLIBC
                },
            ],
        )
    } else {
        strings(settings, &[GIL])
    }
}

pub(super) fn verify(spec: &RepoSpec) -> Result<(), &'static str> {
    verify_python_hub_rule(spec)?;
    let attr = |name: &str| spec.attributes.get(name).ok_or("python_hub_attribute");
    if text(attr("default_python_version")?)? != "3.11"
        || !strings(attr("host_compatible_repo_names")?, &["python_3_11_host"])
    {
        return Err("python_hub_default");
    }
    versions(attr("python_versions")?, attr("minor_mapping")?)?;
    let Value::Iterable(names) = attr("toolchain_names")? else {
        return Err("python_hub_names");
    };
    if names.len() != PLATFORMS.len() {
        return Err("python_hub_names");
    }
    for (i, platform) in PLATFORMS.into_iter().enumerate() {
        let key = i.to_string();
        let row = |name: &str| entry(attr(name)?, PLATFORMS.len(), i, &key);
        let name = text(&names[i])?;
        if name.strip_prefix("python_3_11_") != Some(platform.0)
            || text(row("toolchain_repo_names")?)? != name
            || text(row("toolchain_platform_keys")?)? != platform.0
            || text(row("toolchain_python_versions")?)? != "3.11.14"
            || text(row("toolchain_set_python_version_constraints")?)? != "True"
            || !matches_platform(
                platform,
                row("toolchain_target_compatible_with_map")?,
                row("toolchain_target_settings_map")?,
            )
        {
            return Err("python_hub_toolchain");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use starlark_map::small_map::SmallMap;

    use super::*;

    fn list(items: &[&str]) -> Value {
        Value::Iterable(items.iter().map(|s| Value::String((*s).into())).collect())
    }

    #[test]
    fn python_hub_map_requires_order_count_and_string_constraints() {
        let map = Value::Map(Arc::new(SmallMap::from_iter([
            (Key::String("0".into()), Value::String("True".into())),
            (Key::String("1".into()), Value::Bool(true)),
        ])));
        assert_eq!(text(entry(&map, 2, 0, "0").unwrap()), Ok("True"));
        assert!(text(entry(&map, 2, 1, "1").unwrap()).is_err());
        assert!(entry(&map, 2, 0, "1").is_err());
        assert!(entry(&map, 1, 0, "0").is_err());
    }

    #[test]
    fn python_hub_linux_rows_bind_both_axes_and_ordered_libc_settings() {
        let axes = list(&["@platforms//os:linux", "@platforms//cpu:x86_64"]);
        let gil = "@@rules_python+//python/config_settings:_is_py_freethreaded_no";
        let musl = "@@rules_python+//python/config_settings:_is_py_linux_libc_musl";
        let settings = list(&[gil, musl]);
        assert!(matches_platform(PLATFORMS[9], &axes, &settings));
        assert!(!matches_platform(PLATFORMS[8], &axes, &settings));
        assert!(!matches_platform(PLATFORMS[9], &axes, &list(&[musl, gil])));
        assert!(!matches_platform(
            PLATFORMS[9],
            &list(&["@platforms//os:linux", "@platforms//cpu:aarch64"]),
            &settings
        ));
    }
}
