//! rules_python 1.7.0, python/uv/private/uv.bzl:285–298 (no configured version).
use super::*;

pub(in crate::runtime::dice) const UV_REPO: &str = "rules_python++uv+uv";
const RULE: &str = "@@rules_python+//python/uv/private:uv_toolchains_repo.bzl";
const TYPE: &str = "@@rules_python+//python/uv:uv_toolchain_type";
const NONE: &str = "@@rules_python+//python:none";

// Bazel 9.2 output from uv_toolchains_repo.bzl. The rule omits executable,
// so this File uses the default mode even though it contains only Starlark.
pub(in crate::runtime::dice) const UV_BUILD: &[u8] =
    br#"load("@rules_python//python/uv/private:toolchains_hub.bzl", "toolchains_hub")

toolchains_hub(
    name = "uv_toolchain",
    toolchains = ["none"],
    implementations = {
        "none": "@@rules_python+//python:none",
    },
    target_compatible_with = {
        "none": ["@platforms//:incompatible"],
    },
    target_settings = {},
)
"#;
pub(super) const UV_FILES: [(&str, &[u8]); 1] = [("BUILD.bazel", UV_BUILD)];

pub(in crate::runtime::dice) fn verify_uv_spec(spec: &RepoSpec) -> Check<()> {
    fn only_none(value: &Value) -> Option<&Value> {
        let Value::Map(map) = value else { return None };
        match map.get_index(0) {
            Some((Key::String(key), value)) if map.len() == 1 && key == "none" => Some(value),
            _ => None,
        }
    }
    fn singleton(value: Option<&Value>, expected: &str) -> bool {
        matches!(value, Some(Value::Iterable(items))
            if matches!(items.as_ref(), [Value::String(s)] if s == expected))
    }

    let attrs = &spec.attributes;
    if spec.rule_id.bzl_file != CanonicalLabel::parse(RULE).unwrap()
        || spec.rule_id.rule_name != "uv_toolchains_repo"
        || attrs.len() != 5
        || !matches!(attrs.get("toolchain_type"), Some(Value::String(s)) if s == TYPE)
        || !singleton(attrs.get("toolchain_names"), "none")
        || !matches!(attrs.get("toolchain_implementations").and_then(only_none),
            Some(Value::String(s)) if s == NONE)
        || !singleton(
            attrs.get("toolchain_compatible_with").and_then(only_none),
            "@platforms//:incompatible",
        )
        // _non_empty would silently erase an explicitly supplied empty list.
        || !matches!(attrs.get("toolchain_target_settings"), Some(Value::Map(map)) if map.is_empty())
    {
        return Err("invalid_uv_spec");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use slug_bzlmod_v2::RepoRuleId;

    use super::super::tests::append;
    use super::super::tests::batch;
    use super::super::tests::file;
    use super::super::tests::realize;
    use super::super::tests::transcript_at;
    use super::*;

    fn list(value: &str) -> Value {
        Value::Iterable(Arc::new([Value::String(value.into())]))
    }

    fn row(value: Value) -> Value {
        Value::Map(Arc::new(SmallMap::from_iter([(
            Key::String("none".into()),
            value,
        )])))
    }

    fn spec() -> RepoSpec {
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse(RULE).unwrap(),
                rule_name: "uv_toolchains_repo".into(),
            },
            attributes: Arc::new(SmallMap::from_iter([
                (
                    compact_str::CompactString::new("toolchain_type"),
                    Value::String(TYPE.into()),
                ),
                ("toolchain_names".into(), list("none")),
                (
                    "toolchain_implementations".into(),
                    row(Value::String(NONE.into())),
                ),
                (
                    "toolchain_compatible_with".into(),
                    row(list("@platforms//:incompatible")),
                ),
                (
                    "toolchain_target_settings".into(),
                    Value::Map(Arc::default()),
                ),
            ])),
        }
    }

    #[test]
    fn locked_uv_requires_only_the_incompatible_unversioned_call() {
        verify_uv_spec(&spec()).unwrap();
        for (field, changed) in [
            (
                "toolchain_type",
                Value::Label(CanonicalLabel::parse(TYPE).unwrap()),
            ),
            ("toolchain_names", list("0_6_2")),
            (
                "toolchain_implementations",
                row(Value::String("@rules_python//python:none".into())),
            ),
            (
                "toolchain_compatible_with",
                row(list("@platforms//os:linux")),
            ),
            (
                "toolchain_compatible_with",
                row(Value::Iterable(Arc::new([
                    Value::String("@platforms//:incompatible".into()),
                    Value::String("@platforms//os:linux".into()),
                ]))),
            ),
            (
                "toolchain_target_settings",
                row(Value::Iterable(Arc::default())),
            ),
            ("version", Value::String("0.6.2".into())),
        ] {
            let mut wrong = spec();
            Arc::make_mut(&mut wrong.attributes).insert(field.into(), changed);
            assert!(verify_uv_spec(&wrong).is_err(), "{field}");
        }
        let mut wrong = spec();
        wrong.rule_id.bzl_file =
            CanonicalLabel::parse("@@rules_python+//python/uv:uv.bzl").unwrap();
        assert!(verify_uv_spec(&wrong).is_err());
        wrong = spec();
        wrong.rule_id.rule_name = "uv_repository".into();
        assert!(verify_uv_spec(&wrong).is_err());
    }

    #[test]
    fn locked_uv_requires_one_executable_build_and_automatic_boundary() {
        assert_eq!(UV_BUILD.len(), 341);
        assert_eq!(
            hex::encode(Sha256::digest(UV_BUILD)),
            "5ae3e858eefb3ab78cbdafb66494f1d2f8287d80449d23089cba93679cb179d0"
        );
        let tx = transcript_at(UV_REPO, spec(), 0);
        let build = file("BUILD.bazel", UV_BUILD);
        let offered = batch(&tx, build.clone(), vec![]);
        assert_eq!(verify_batch(&offered, &tx), Ok(1));
        let mut plain = build.clone();
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut plain {
            *mode = 0o644;
        }
        let mut changed = UV_BUILD.to_vec();
        changed[0] ^= 1;
        for wrong in [
            plain,
            file("BUILD", UV_BUILD),
            file("BUILD.bazel", &changed),
        ] {
            assert!(verify_batch(&batch(&tx, wrong.clone(), vec![]), &tx).is_err());
            let altered = append(&tx, wrong);
            assert!(verify_realization(&realize(&altered), &altered).is_err());
        }
        let done = append(&tx, build);
        assert_eq!(
            verify_batch(&offered, &done),
            Err("foreign_generated_predecessor")
        );
        assert_eq!(verify_realization(&realize(&done), &done), Ok(()));
        let mut marker = file("REPO.bazel", b"");
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut marker {
            *mode = 0o644;
        }
        assert!(verify_batch(&batch(&done, marker.clone(), vec![]), &done).is_err());
        let authored = append(&done, marker);
        assert_eq!(
            verify_realization(&realize(&authored), &authored),
            Err("unexpected_generated_boundary")
        );
    }
}
