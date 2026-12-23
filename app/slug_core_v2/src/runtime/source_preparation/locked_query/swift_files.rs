//! rules_swift 3.1.2 swift/internal/swift_autoconfiguration.bzl:203–215,
//! 310–322,382–412. The command separately proves both compiler lookup misses.
use super::*;

pub(in crate::runtime::dice) const SWIFT_REPO: &str =
    "rules_swift++non_module_deps+build_bazel_rules_swift_local_config";
const RULE: &str = "@@rules_swift+//swift/internal:swift_autoconfiguration.bzl";

pub(in crate::runtime::dice) fn verify_swift_spec(spec: &RepoSpec) -> Check<()> {
    if spec.rule_id.bzl_file != CanonicalLabel::parse(RULE).unwrap()
        || spec.rule_id.rule_name != "swift_autoconfiguration"
        || !spec.attributes.is_empty()
    {
        return Err("invalid_swift_spec");
    }
    Ok(())
}

pub(super) fn verify_file(
    index: usize,
    path: &str,
    len: usize,
    digest: impl FnOnce() -> [u8; 32],
) -> Check<()> {
    // WP1121 and the Bazel 9.2 Linux output agree on this executable BUILD.
    const SHA: [u8; 32] = [
        0x62, 0x5a, 0xa6, 0xa7, 0x13, 0x21, 0xab, 0x68, 0xd7, 0xb4, 0x96, 0xc0, 0x18, 0x25, 0x5d,
        0x36, 0x63, 0x83, 0x4e, 0x50, 0x92, 0x0b, 0xec, 0x74, 0x7f, 0x48, 0xf4, 0xc9, 0xb7, 0xa7,
        0x8b, 0x83,
    ];
    if index != 0 || path != "BUILD" || len != 1_094 || digest() != SHA {
        return Err("unexpected_swift_file");
    }
    Ok(())
}

pub(in crate::runtime::dice) fn verify_swift_build(bytes: &[u8]) -> Check<()> {
    verify_file(0, "BUILD", bytes.len(), || Sha256::digest(bytes).into())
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

    fn spec() -> RepoSpec {
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse(RULE).unwrap(),
                rule_name: "swift_autoconfiguration".into(),
            },
            attributes: Arc::default(),
        }
    }

    #[test]
    fn locked_swift_writer_requires_only_the_empty_local_rule_at_ordinal_fourteen() {
        assert!(matches!(
            files(&transcript_at(SWIFT_REPO, spec(), 14)),
            Ok(Files::Swift)
        ));
        assert!(files(&transcript_at(SWIFT_REPO, spec(), 13)).is_err());
        assert!(
            files(&transcript_at(
                "rules_swift++non_module_deps+rules_shell",
                spec(),
                14
            ))
            .is_err()
        );
        let mut wrong = spec();
        wrong.rule_id.bzl_file =
            CanonicalLabel::parse("@@rules_swift+//swift:repositories.bzl").unwrap();
        assert!(verify_swift_spec(&wrong).is_err());
        wrong = spec();
        wrong.rule_id.rule_name = "http_archive".into();
        assert!(verify_swift_spec(&wrong).is_err());
        wrong = spec();
        Arc::make_mut(&mut wrong.attributes)
            .insert("name".into(), Value::String(SWIFT_REPO.into()));
        assert!(files(&transcript_at(SWIFT_REPO, wrong, 14)).is_err());
    }

    #[test]
    fn locked_swift_writer_requires_one_executable_build_and_automatic_boundary() {
        let pinned = || {
            let mut sha = [0; 32];
            hex::decode_to_slice(
                "625aa6a71321ab68d7b496c018255d3663834e50920bec747f48f4c9b7a78b83",
                &mut sha,
            )
            .unwrap();
            sha
        };
        assert_eq!(verify_file(0, "BUILD", 1094, pinned), Ok(()));
        assert!(verify_file(1, "BUILD", 1094, pinned).is_err());
        assert!(verify_file(0, "BUILD.bazel", 1094, pinned).is_err());
        assert!(verify_file(0, "BUILD", 1093, pinned).is_err());
        let tx = transcript_at(SWIFT_REPO, spec(), 14);
        let changed = [b'x'; 1094];
        assert!(verify_swift_build(&changed).is_err());
        let mut build = file("BUILD", &changed);
        assert_eq!(
            verify_batch(&batch(&tx, build.clone(), vec![]), &tx),
            Err("unexpected_swift_file")
        );
        let done = append(&tx, build.clone());
        assert_eq!(
            verify_realization(&realize(&done), &done),
            Err("unexpected_swift_file")
        );
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut build {
            *mode = 0o644;
        }
        assert_eq!(
            verify_batch(&batch(&tx, build, vec![]), &tx),
            Err("unexpected_generated_write")
        );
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
