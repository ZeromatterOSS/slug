//! Pin the toolchain hub inputs before any workspace progress. The File
//! transcript independently checks what the actual Starlark rule wrote.
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::OverrideAttributeKey as Key;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RepoSpec;
use slug_identity_v2::CanonicalLabel;

use super::Verdict;

pub(in crate::runtime::dice) const TOOLCHAINS_REPO: &str = "rules_rust++rust+rust_toolchains";
// rules_rust 0.73.0 rust/private/repositories.bzl emits a tools repository
// and a proxy for each of the 78 declarations before creating the hub.
const COUNT: usize = 78;
pub(in crate::runtime::dice) const TOOLCHAINS_ORDINAL: usize = 2 * COUNT;
const RULE: &str = "@@rules_rust+//rust/private:repository_utils.bzl";

// Derived from Bazel's 7a366ce0… BUILD in declaration order. Names form the
// first list. Each column below is keyed by name and excludes absent fields
// (only Rust toolchains have target_settings). Prefix each count and UTF-8
// byte length with a big-endian u32. Preserve nested dictionary order.
const SPEC: &str = "a239b0ba01159144df69dd07b00a009f1c2dd395c007388057c59fea8e861a56";

pub(in crate::runtime::dice) fn verify_toolchains_spec(spec: &RepoSpec) -> Verdict {
    if spec.rule_id.bzl_file != CanonicalLabel::parse(RULE).unwrap()
        || spec.rule_id.rule_name != "toolchain_repository_hub"
        || spec.attributes.len() != 6
    {
        return Err("wrong_toolchain_hub_rule");
    }
    let mut digest = Sha256::new();
    digest.update(b"slug-locked-rust-toolchains-v1\0");
    let Some(Value::Iterable(names)) = spec.attributes.get("toolchain_names") else {
        return Err("missing_toolchain_names");
    };
    if names.len() != COUNT {
        return Err("wrong_toolchain_count");
    }
    strings(&mut digest, names)?;
    for (field, count, list) in [
        ("toolchain_labels", COUNT, false),
        ("toolchain_types", COUNT, false),
        ("exec_compatible_with", COUNT, true),
        ("target_compatible_with", COUNT, true),
        ("target_settings", 68, true),
    ] {
        let Some(Value::Map(map)) = spec.attributes.get(field) else {
            return Err("missing_toolchain_column");
        };
        if map.len() != count {
            return Err("wrong_toolchain_column_size");
        }
        digest.update((count as u32).to_be_bytes());
        for (key, value) in map.iter() {
            let Key::String(name) = key else {
                return Err("wrong_toolchain_key");
            };
            text(&mut digest, name)?;
            match (list, value) {
                (false, Value::String(s)) => text(&mut digest, s)?,
                (true, Value::Iterable(items)) if items.len() <= 3 => strings(&mut digest, items)?,
                _ => return Err("wrong_toolchain_column_type"),
            }
        }
    }
    if hex::encode(digest.finalize()) != SPEC {
        return Err("changed_toolchain_hub_inputs");
    }
    Ok(())
}

fn strings(digest: &mut Sha256, items: &[Value]) -> Verdict {
    digest.update((items.len() as u32).to_be_bytes());
    for item in items {
        let Value::String(value) = item else {
            return Err("wrong_toolchain_list_item");
        };
        text(digest, value)?;
    }
    Ok(())
}

fn text(digest: &mut Sha256, value: &str) -> Verdict {
    // Longest field in the reviewed profile is 86 bytes.
    if value.len() > 86 {
        return Err("oversized_toolchain_field");
    }
    digest.update((value.len() as u32).to_be_bytes());
    digest.update(value.as_bytes());
    Ok(())
}

#[test]
fn locked_toolchain_input_preserves_boundaries_types_and_order() {
    let fields = |values: &[&str]| {
        let mut digest = Sha256::new();
        let items = values
            .iter()
            .map(|s| Value::String((*s).into()))
            .collect::<Vec<_>>();
        strings(&mut digest, &items).unwrap();
        digest.finalize()
    };
    assert_ne!(fields(&["ab", "c"]), fields(&["a", "bc"]));
    assert_ne!(fields(&["cpu", "os"]), fields(&["os", "cpu"]));
    assert_ne!(fields(&[]), fields(&[""]));
    assert!(strings(&mut Sha256::new(), &[Value::Bool(false)]).is_err());
    assert!(text(&mut Sha256::new(), &"a".repeat(87)).is_err());
}
