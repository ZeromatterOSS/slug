//! rules_python 1.7.0, python/private/python.bzl:434 and pythons_hub.bzl:96–134.
use super::*;

pub(in crate::runtime::dice) const PYTHON_HUB_REPO: &str = "rules_python++python+pythons_hub";
const RULE: &str = "@@rules_python+//python/private:pythons_hub.bzl";
const LISTS: [&str; 3] = [
    "toolchain_names",
    "host_compatible_repo_names",
    "python_versions",
];
const MAPS: [&str; 7] = [
    "toolchain_repo_names",
    "toolchain_target_compatible_with_map",
    "toolchain_target_settings_map",
    "toolchain_platform_keys",
    "toolchain_python_versions",
    "toolchain_set_python_version_constraints",
    "minor_mapping",
];

// The route authenticates the complete call. Only explicitly supplied
// attributes enter RepoSpec, excluding name and the private label default.
pub(in crate::runtime::dice) fn verify_python_hub_rule(spec: &RepoSpec) -> Check<()> {
    let attrs = &spec.attributes;
    if spec.rule_id.bzl_file != CanonicalLabel::parse(RULE).unwrap()
        || spec.rule_id.rule_name != "hub_repo"
        || attrs.len() != 1 + LISTS.len() + MAPS.len()
        || !matches!(attrs.get("default_python_version"), Some(Value::String(_)))
        || !LISTS
            .iter()
            .all(|&key| matches!(attrs.get(key), Some(Value::Iterable(_))))
        || !MAPS
            .iter()
            .all(|&key| matches!(attrs.get(key), Some(Value::Map(_))))
    {
        return Err("invalid_python_hub_rule");
    }
    Ok(())
}

// Bazel 9.2 Linux x86_64. The automatic REPO.bazel is checked at seal.
pub(super) fn verify_file(
    index: usize,
    path: &str,
    len: usize,
    digest: impl FnOnce() -> [u8; 32],
) -> Check<()> {
    let expected: [u8; 32] = match (index, path, len) {
        (0, "BUILD.bazel", 5_398) => [
            0x47, 0x2f, 0x28, 0xa5, 0x8e, 0x69, 0x18, 0xaa, 0x30, 0xac, 0x1b, 0xa5, 0x86, 0xb0,
            0x11, 0x74, 0x60, 0x19, 0x72, 0x54, 0x18, 0x6a, 0x0c, 0xb5, 0x2d, 0x05, 0x03, 0x73,
            0xc5, 0xdd, 0xbf, 0xf6,
        ],
        (1, "interpreters.bzl", 87) => [
            0x4a, 0x97, 0xa1, 0x83, 0xbc, 0x5b, 0xf1, 0x36, 0x3c, 0x31, 0x2e, 0x88, 0xce, 0x8a,
            0x74, 0xb1, 0x01, 0x3b, 0xc3, 0xd9, 0x49, 0x99, 0x8a, 0x4f, 0x59, 0x29, 0x81, 0x62,
            0x70, 0x55, 0x70, 0xf4,
        ],
        (2, "versions.bzl", 816) => [
            0xdf, 0x7d, 0x53, 0xb9, 0xe0, 0x73, 0x81, 0x55, 0x6c, 0xd2, 0xd0, 0xf5, 0x20, 0x65,
            0x35, 0x63, 0xd6, 0x75, 0xbc, 0x8a, 0x3c, 0xff, 0xb0, 0xf7, 0x9c, 0x85, 0xae, 0x0d,
            0x9f, 0x1d, 0xa8, 0xc5,
        ],
        _ => return Err("unexpected_python_hub_file"),
    };
    if digest() != expected {
        return Err("changed_python_hub_file");
    }
    Ok(())
}

pub(in crate::runtime::dice) fn verify_python_hub_build(bytes: &[u8]) -> Check<()> {
    verify_file(0, "BUILD.bazel", bytes.len(), || {
        Sha256::digest(bytes).into()
    })
}

#[cfg(test)]
mod tests {
    use slug_bzlmod_v2::RepoRuleId;

    use super::super::tests::append;
    use super::super::tests::batch;
    use super::super::tests::file;
    use super::super::tests::realize;
    use super::super::tests::transcript_with_body_limit;
    use super::*;

    fn spec() -> RepoSpec {
        let mut attrs = SmallMap::new();
        attrs.insert(
            "default_python_version".into(),
            Value::String("3.11".into()),
        );
        for key in LISTS {
            attrs.insert(key.into(), Value::Iterable(Arc::default()));
        }
        for key in MAPS {
            attrs.insert(key.into(), Value::Map(Arc::default()));
        }
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse(RULE).unwrap(),
                rule_name: "hub_repo".into(),
            },
            attributes: Arc::new(attrs),
        }
    }

    #[test]
    fn locked_python_hub_requires_the_private_rule_and_supplied_fields() {
        let mut changed = spec();
        verify_python_hub_rule(&changed).unwrap();
        changed.rule_id.bzl_file =
            CanonicalLabel::parse("@@rules_python+//python/extensions:python.bzl").unwrap();
        assert!(verify_python_hub_rule(&changed).is_err());
        changed = spec();
        changed.rule_id.rule_name = "python".into();
        assert!(verify_python_hub_rule(&changed).is_err());
        for key in [
            "python_versions",
            "minor_mapping",
            "_rules_python_workspace",
        ] {
            let mut changed = spec();
            Arc::make_mut(&mut changed.attributes).insert(key.into(), Value::String("".into()));
            assert!(verify_python_hub_rule(&changed).is_err());
        }
    }

    #[test]
    fn locked_python_hub_requires_ordered_plain_files_and_automatic_boundary() {
        let files = [
            (
                "BUILD.bazel",
                5_398,
                "472f28a58e6918aa30ac1ba586b0117460197254186a0cb52d050373c5ddbff6",
            ),
            (
                "interpreters.bzl",
                87,
                "4a97a183bc5bf1363c312e88ce8a74b1013bc3d949998a4f59298162705570f4",
            ),
            (
                "versions.bzl",
                816,
                "df7d53b9e07381556cd2d0f520653563d675bc8a3cffb0f79c85ae0d9f1da8c5",
            ),
        ];
        let body_bytes = files.iter().map(|(_, len, _)| *len as u64).sum();
        let mut tx = transcript_with_body_limit(PYTHON_HUB_REPO, spec(), 7, body_bytes);
        for (index, (name, len, pin)) in files.into_iter().enumerate() {
            let mut sha = [0; 32];
            hex::decode_to_slice(pin, &mut sha).unwrap();
            verify_file(index, name, len, || sha).unwrap();
            assert!(verify_file((index + 1) % 3, name, len, || sha).is_err());
            assert!(verify_file(index, name, len + 1, || sha).is_err());
            let mut op = file(name, &vec![b'x'; len]);
            assert_eq!(
                verify_batch(&batch(&tx, op.clone(), vec![]), &tx),
                Err("unexpected_generated_write")
            );
            if let RepositoryWorkspaceOperation::File { mode, .. } = &mut op {
                *mode = 0o644;
            }
            assert_eq!(
                verify_batch(&batch(&tx, op.clone(), vec![]), &tx),
                Err("changed_python_hub_file")
            );
            tx = append(&tx, op);
            if index == 1 {
                assert_eq!(
                    verify_realization(&realize(&tx), &tx),
                    Err("incomplete_generated_realization")
                );
            }
        }
        assert!(verify_python_hub_build(&[0; 5_398]).is_err());
        assert_eq!(
            verify_realization(&realize(&tx), &tx),
            Err("changed_python_hub_file")
        );
        let marker = RepositoryWorkspaceOperation::File {
            path: "REPO.bazel".into(),
            body: Vec::<u8>::new().into(),
            mode: 0o644,
        };
        assert_eq!(
            verify_batch(&batch(&tx, marker.clone(), vec![]), &tx),
            Err("unexpected_python_hub_file")
        );
        let authored = append(&tx, marker);
        assert_eq!(
            verify_realization(&realize(&authored), &authored),
            Err("unexpected_generated_boundary")
        );
    }
}
