//! rules_java 9.1.0 toolchains/local_java_repository.bzl:139–201,250–286.
//! Only the Linux missing-JDK branch, after the command proved both which misses.
use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceOperation as Op;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
use slug_bzlmod_v2::RepositoryWorkspaceResult as ResultRow;
use starlark::values::string::StarlarkStr;

use super::*;

pub(in crate::runtime::dice) const JDK_REPO: &str = "rules_java++toolchains+local_jdk";
const RULE: &str = "@@rules_java+//toolchains:local_java_repository.bzl";
const JAVA: &str = "nosystemjdk/bin/java";
const WORKSPACE: &[u8] = b"# DO NOT EDIT: automatically generated WORKSPACE file for local_java_repository\nworkspace(name = \"local_jdk\")\n";

// java/repositories.bzl:75–80 and local_java_repository.bzl:335. The caller
// supplies build_file=None, which is omitted during rule instantiation.
fn template(spec: &RepoSpec) -> Check<&str> {
    let attrs = &spec.attributes;
    if spec.rule_id.bzl_file != CanonicalLabel::parse(RULE).unwrap()
        || spec.rule_id.rule_name != "_local_java_repository_rule"
        || !attrs.keys().map(|name| name.as_str()).eq([
            "runtime_name",
            "java_home",
            "version",
            "build_file_content",
        ])
        || !matches!(attrs.get("runtime_name"), Some(Value::String(s)) if s == "local_jdk")
        || !matches!(attrs.get("java_home"), Some(Value::String(s)) if s.is_empty())
        || !matches!(attrs.get("version"), Some(Value::String(s)) if s.is_empty())
    {
        return Err("invalid_jdk_spec");
    }
    match attrs.get("build_file_content") {
        Some(Value::String(s)) => Ok(s),
        _ => Err("invalid_jdk_template"),
    }
}

pub(in crate::runtime::dice) fn verify_jdk_spec(spec: &RepoSpec) -> Check<()> {
    // JDK_BUILD_TEMPLATE in toolchains/jdk_build_file.bzl, including its final LF.
    let text = template(spec)?;
    if text.len() != 2_379
        || hex::encode(Sha256::digest(text.as_bytes()))
            != "8b46b6cdaa54e7552f299c7d551f6558de554af9a580a12fad291e58e4e42bb2"
    {
        return Err("changed_jdk_template");
    }
    Ok(())
}

pub(in crate::runtime::dice) fn jdk_message(root: &Path) -> Check<String> {
    // Loading bounds the full child path before the workspace Exists.
    if !root.is_absolute() || root.as_os_str().len() > 4096 - 1 - JAVA.len() {
        return Err("invalid_jdk_root");
    }
    let home = root.join("nosystemjdk");
    let home = home.to_str().ok_or("invalid_jdk_root")?;
    Ok(format!(
        "Cannot find Java binary bin/java in {home}; either correct your JAVA_HOME, PATH or specify Java from remote repository (e.g. --java_runtime_version=remotejdk_11)"
    ))
}

fn build(root: &Path) -> Check<String> {
    let message = StarlarkStr::repr(&jdk_message(root)?);
    Ok(format!(
        r#"load("@rules_java//toolchains:fail_rule.bzl", "fail_rule")
fail_rule(
   name = "jdk",
   header = "Auto-Configuration Error:",
   message = {message},
)
config_setting(
   name = "localjdk_setting",
   values = {{"java_runtime_version": "local_jdk"}},
   visibility = ["//visibility:private"],
)
toolchain(
   name = "runtime_toolchain_definition",
   target_settings = [":localjdk_setting"],
   toolchain_type = "@bazel_tools//tools/jdk:runtime_toolchain_type",
   toolchain = ":jdk",
)
toolchain(
   name = "bootstrap_runtime_toolchain_definition",
   target_settings = [":localjdk_setting"],
   toolchain_type = "@bazel_tools//tools/jdk:bootstrap_runtime_toolchain_type",
   toolchain = ":jdk",
)
"#
    ))
}

pub(in crate::runtime::dice) fn verify_jdk_build(bytes: &[u8], root: &Path) -> Check<()> {
    if bytes != build(root)?.as_bytes() {
        return Err("changed_jdk_build");
    }
    Ok(())
}

fn verify_operation(index: usize, operation: &Op, root: &Path) -> Check<()> {
    match (index, operation) {
        (
            0,
            Op::File {
                path,
                body,
                mode: 0o755,
            },
        ) if path == "WORKSPACE" && body.equals_slice(WORKSPACE) => Ok(()),
        (1, Op::Exists(path)) if path == JAVA => Ok(()),
        (
            2,
            Op::File {
                path,
                body,
                mode: 0o644,
            },
        ) if path == "BUILD.bazel" && body.equals_slice(build(root)?.as_bytes()) => Ok(()),
        _ => Err("unexpected_jdk_operation"),
    }
}

pub(super) fn verify_offer(
    transcript: &RepositoryWorkspaceTranscript,
    demand: &RepositoryWorkspaceOperationDemand,
) -> Check<usize> {
    // The Exists flushes the first File, so neither write can have a tail.
    if !demand.declared_sources().is_empty() || !demand.file_tail().is_empty() {
        return Err("mixed_jdk_operation");
    }
    verify_jdk_prefix(transcript)?;
    let request = demand.request();
    verify_operation(
        request.index(),
        request.operation(),
        transcript.reservation().display_root().as_path(),
    )?;
    Ok(1)
}

pub(in crate::runtime::dice) fn verify_jdk_prefix(
    transcript: &RepositoryWorkspaceTranscript,
) -> Check<()> {
    let slot = transcript.reservation();
    // java/extensions.bzl:29–36 emits six java_tools repositories first.
    if slot.repository().as_str() != JDK_REPO || slot.ordinal() != 6 {
        return Err("wrong_jdk_slot");
    }
    verify_jdk_spec(slot.expected_repo_spec())?;
    verify_records(transcript)
}

fn verify_records(transcript: &RepositoryWorkspaceTranscript) -> Check<()> {
    let root = transcript.reservation().display_root().as_path();
    if transcript.records().len() > 3 || transcript.initial().entries().len() != 1 {
        return Err("wrong_jdk_prefix");
    }
    for (index, record) in transcript.records().iter().enumerate() {
        let request = record.request();
        verify_operation(index, request.operation(), root)?;
        let before = request.predecessor();
        let after = record.next();
        match (request.operation(), record.result()) {
            (Op::Exists(_), ResultRow::Exists(false)) if before == after => {}
            (Op::File { path, body, mode }, ResultRow::Unit)
                if after.mode() == RepositoryWorkspaceMode::Archive
                    && after.source_bindings().is_empty()
                    && after.entries().len() == before.entries().len() + 1
                    && before.entries().iter().all(|old| after.entry(old.path()) == Some(old))
                    && after.entry(path).is_some_and(|file| file.mode() == *mode
                        && matches!(file.node(), RepositoryWorkspaceNode::File(bytes) if bytes == body)) => {}
            _ => return Err("changed_jdk_result"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use slug_bzlmod_v2::RepoRuleId;

    use super::super::tests::append;
    use super::super::tests::file;
    use super::super::tests::transcript_at;
    use super::*;

    // Exercise the text and transcript checks without embedding the full
    // registry template. Only the installed run supplies the pinned attribute.
    fn spec() -> RepoSpec {
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse(RULE).unwrap(),
                rule_name: "_local_java_repository_rule".into(),
            },
            attributes: Arc::new(SmallMap::from_iter([
                (
                    compact_str::CompactString::from("runtime_name"),
                    Value::String("local_jdk".into()),
                ),
                ("java_home".into(), Value::String("".into())),
                ("version".into(), Value::String("".into())),
                (
                    "build_file_content".into(),
                    Value::String("x".repeat(2_379).into()),
                ),
            ])),
        }
    }

    #[test]
    fn locked_jdk_requires_the_local_rule_and_exact_template() {
        assert_eq!(template(&spec()).unwrap().len(), 2_379);
        assert_eq!(verify_jdk_spec(&spec()), Err("changed_jdk_template"));
        for (key, value) in [
            ("runtime_name", "other"),
            ("java_home", "/usr"),
            ("version", "21"),
            ("build_file", ""),
        ] {
            let mut changed = spec();
            Arc::make_mut(&mut changed.attributes).insert(key.into(), Value::String(value.into()));
            assert!(template(&changed).is_err());
        }
        let mut changed = spec();
        changed.rule_id.rule_name = "local_java_repository".into();
        assert!(template(&changed).is_err());
        let other = transcript_at(JDK_REPO, spec(), 5);
        assert_eq!(verify_jdk_prefix(&other), Err("wrong_jdk_slot"));
    }

    #[test]
    fn locked_jdk_build_binds_the_live_home_and_both_runtime_registrations() {
        let root = Path::new("/external/hub");
        let text = build(root).unwrap();
        // Independently substituted rules_java 9.1.0 template at this root.
        assert_eq!(
            hex::encode(Sha256::digest(text.as_bytes())),
            "47edf8f36b3d5c34d91e2317a09a3f8f7ea0ad9cca58770536ec3d7ff0bfa92f"
        );
        assert_eq!(verify_jdk_build(text.as_bytes(), root), Ok(()));
        assert!(verify_jdk_build(text.as_bytes(), Path::new("/external/other")).is_err());
        assert!(verify_jdk_build(text.trim_end().as_bytes(), root).is_err());
        assert!(jdk_message(Path::new("relative")).is_err());
    }

    #[test]
    fn locked_jdk_requires_a_missing_java_barrier_between_distinct_file_modes() {
        let tx = transcript_at(JDK_REPO, spec(), 6);
        let root = tx.reservation().display_root().as_path();
        let first = file("WORKSPACE", WORKSPACE);
        let last = Op::File {
            path: "BUILD.bazel".into(),
            body: build(root).unwrap().into_bytes().into(),
            mode: 0o644,
        };
        let lookup = Op::Exists(JAVA.into());
        let demand = RepositoryWorkspaceOperationDemand::new(
            Arc::new(tx.request(first.clone()).unwrap()),
            Arc::from([]),
        )
        .unwrap()
        .with_file_tail(vec![last.clone()]);
        assert_eq!(verify_offer(&tx, &demand), Err("mixed_jdk_operation"));
        assert!(verify_operation(1, &Op::Exists("bin/java".into()), root).is_err());
        assert!(verify_operation(0, &lookup, root).is_err());
        for (index, mut wrong) in [(0, first.clone()), (2, last.clone())] {
            if let Op::File { mode, .. } = &mut wrong {
                *mode ^= 0o111;
            }
            assert!(verify_operation(index, &wrong, root).is_err());
        }
        let one = append(&tx, first);
        assert_eq!(verify_records(&one), Ok(()));
        assert!(verify_records(&append(&one, last.clone())).is_err());
        let request = one.request(lookup).unwrap();
        let read = |present| {
            one.complete(
                request.clone(),
                ResultRow::Exists(present),
                RepositoryWorkspaceMode::Archive,
                one.current().entries().to_vec(),
            )
        };
        assert!(read(true).is_err());
        let two = read(false).unwrap();
        assert_eq!(verify_records(&two), Ok(()));
        let done = append(&two, last);
        assert_eq!(verify_records(&done), Ok(()));
        assert!(
            done.realize_successful_repository_for_seal(3)
                .unwrap()
                .created_repo_boundary()
                .is_none()
        );
        assert!(verify_records(&append(&done, file("extra", b""))).is_err());
    }
}
