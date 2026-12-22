//! Only rules_java 9.1.0's generated registration packages. The preceding
//! http_archive calls name the implementations and never receive a grant.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::runtime::dice) struct RemoteJdk {
    pub(in crate::runtime::dice) archive: &'static str,
    pub(in crate::runtime::dice) name: &'static str,
    pub(in crate::runtime::dice) repo: &'static str,
    pub(in crate::runtime::dice) version: &'static str,
    pub(in crate::runtime::dice) os: &'static str,
    pub(in crate::runtime::dice) cpu: &'static str,
    pub(in crate::runtime::dice) ordinal: usize,
}

macro_rules! jdk {
    ($ordinal:literal, $archive:literal, $version:literal, $os:literal, $cpu:literal) => {
        RemoteJdk {
            archive: $archive,
            name: concat!($archive, "_toolchain_config_repo"),
            repo: concat!(
                "rules_java++toolchains+",
                $archive,
                "_toolchain_config_repo"
            ),
            version: $version,
            os: $os,
            cpu: $cpu,
            ordinal: $ordinal,
        }
    };
}

// MODULE.bazel:55–117 registers these in a different order from the
// paired calls in java/repositories.bzl:84–404. Keep both orders explicit.
pub(in crate::runtime::dice) const REMOTE_JDKS: [RemoteJdk; 37] = [
    jdk!(10, "remote_jdk8_linux", "8", "linux", "x86_64"),
    jdk!(8, "remote_jdk8_linux_aarch64", "8", "linux", "aarch64"),
    jdk!(18, "remote_jdk8_linux_s390x", "8", "linux", "s390x"),
    jdk!(14, "remote_jdk8_macos", "8", "macos", "x86_64"),
    jdk!(12, "remote_jdk8_macos_aarch64", "8", "macos", "aarch64"),
    jdk!(16, "remote_jdk8_windows", "8", "windows", "x86_64"),
    jdk!(22, "remotejdk11_linux", "11", "linux", "x86_64"),
    jdk!(20, "remotejdk11_linux_aarch64", "11", "linux", "aarch64"),
    jdk!(30, "remotejdk11_linux_ppc64le", "11", "linux", "ppc64le"),
    jdk!(32, "remotejdk11_linux_s390x", "11", "linux", "s390x"),
    jdk!(26, "remotejdk11_macos", "11", "macos", "x86_64"),
    jdk!(24, "remotejdk11_macos_aarch64", "11", "macos", "aarch64"),
    jdk!(28, "remotejdk11_win", "11", "windows", "x86_64"),
    jdk!(34, "remotejdk11_win_arm64", "11", "windows", "arm64"),
    jdk!(38, "remotejdk17_linux", "17", "linux", "x86_64"),
    jdk!(36, "remotejdk17_linux_aarch64", "17", "linux", "aarch64"),
    jdk!(48, "remotejdk17_linux_ppc64le", "17", "linux", "ppc64le"),
    jdk!(50, "remotejdk17_linux_s390x", "17", "linux", "s390x"),
    jdk!(42, "remotejdk17_macos", "17", "macos", "x86_64"),
    jdk!(40, "remotejdk17_macos_aarch64", "17", "macos", "aarch64"),
    jdk!(46, "remotejdk17_win", "17", "windows", "x86_64"),
    jdk!(44, "remotejdk17_win_arm64", "17", "windows", "arm64"),
    jdk!(54, "remotejdk21_linux", "21", "linux", "x86_64"),
    jdk!(52, "remotejdk21_linux_aarch64", "21", "linux", "aarch64"),
    jdk!(64, "remotejdk21_linux_ppc64le", "21", "linux", "ppc64le"),
    jdk!(66, "remotejdk21_linux_riscv64", "21", "linux", "riscv64"),
    jdk!(68, "remotejdk21_linux_s390x", "21", "linux", "s390x"),
    jdk!(58, "remotejdk21_macos", "21", "macos", "x86_64"),
    jdk!(56, "remotejdk21_macos_aarch64", "21", "macos", "aarch64"),
    jdk!(62, "remotejdk21_win", "21", "windows", "x86_64"),
    jdk!(60, "remotejdk21_win_arm64", "21", "windows", "arm64"),
    jdk!(72, "remotejdk25_linux", "25", "linux", "x86_64"),
    jdk!(70, "remotejdk25_linux_aarch64", "25", "linux", "aarch64"),
    jdk!(76, "remotejdk25_macos", "25", "macos", "x86_64"),
    jdk!(74, "remotejdk25_macos_aarch64", "25", "macos", "aarch64"),
    jdk!(80, "remotejdk25_win", "25", "windows", "x86_64"),
    jdk!(78, "remotejdk25_win_arm64", "25", "windows", "arm64"),
];

const RULE: &str = "@@rules_java+//toolchains:remote_java_repository.bzl";

impl RemoteJdk {
    // toolchains/remote_java_repository.bzl:57–101, including the leading LF.
    fn build(self) -> String {
        let Self {
            version,
            os,
            cpu,
            archive,
            ..
        } = self;
        format!(
            r#"
config_setting(
    name = "prefix_version_setting",
    values = {{"java_runtime_version": "remotejdk_{version}"}},
    visibility = ["//visibility:private"],
)
config_setting(
    name = "version_setting",
    values = {{"java_runtime_version": "{version}"}},
    visibility = ["//visibility:private"],
)
alias(
    name = "version_or_prefix_version_setting",
    actual = select({{
        ":version_setting": ":version_setting",
        "//conditions:default": ":prefix_version_setting",
    }}),
    visibility = ["//visibility:private"],
)
toolchain(
    name = "toolchain",
    target_compatible_with = ["@platforms//os:{os}", "@platforms//cpu:{cpu}"],
    target_settings = [":version_or_prefix_version_setting"],
    toolchain_type = "@bazel_tools//tools/jdk:runtime_toolchain_type",
    toolchain = "@{archive}//:jdk",
)
toolchain(
    name = "bootstrap_runtime_toolchain",
    # These constraints are not required for correctness, but prevent fetches of remote JDK for
    # different architectures. As every Java compilation toolchain depends on a bootstrap runtime in
    # the same configuration, this constraint will not result in toolchain resolution failures.
    exec_compatible_with = ["@platforms//os:{os}", "@platforms//cpu:{cpu}"],
    target_settings = [":version_or_prefix_version_setting"],
    toolchain_type = "@bazel_tools//tools/jdk:bootstrap_runtime_toolchain_type",
    toolchain = "@{archive}//:jdk",
)
"#
        )
    }

    pub(in crate::runtime::dice) fn verify_build(self, bytes: &[u8]) -> Check<()> {
        if bytes != self.build().as_bytes() {
            return Err("changed_remote_jdk_build");
        }
        Ok(())
    }

    pub(super) fn checked_build(self, spec: &RepoSpec) -> Check<&str> {
        if spec.rule_id.bzl_file != CanonicalLabel::parse(RULE).unwrap()
            || spec.rule_id.rule_name != "_toolchain_config"
            || spec.attributes.len() != 1
        {
            return Err("invalid_remote_jdk_spec");
        }
        let Some(Value::String(text)) = spec.attributes.get("build_file") else {
            return Err("missing_remote_jdk_build");
        };
        self.verify_build(text.as_bytes())?;
        Ok(text)
    }

    pub(in crate::runtime::dice) fn verify_spec(self, spec: &RepoSpec) -> Check<()> {
        self.checked_build(spec).map(|_| ())
    }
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

    fn spec(row: RemoteJdk) -> RepoSpec {
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse(RULE).unwrap(),
                rule_name: "_toolchain_config".into(),
            },
            attributes: Arc::new(SmallMap::from_iter([(
                compact_str::CompactString::from("build_file"),
                Value::String(row.build().into()),
            )])),
        }
    }

    #[test]
    fn locked_remote_jdk_matches_all_registered_packages_in_module_order() {
        let mut digest = Sha256::new();
        for row in REMOTE_JDKS {
            let tx = transcript_at(row.repo, spec(row), row.ordinal);
            let workspace = format!("workspace(name = \"{}\")\n", row.repo);
            let build = row.build();
            let first = file("WORKSPACE", workspace.as_bytes());
            let last = file("BUILD.bazel", build.as_bytes());
            assert_eq!(
                verify_batch(&batch(&tx, first.clone(), vec![last.clone()]), &tx),
                Ok(2)
            );
            let done = append(&append(&tx, first), last);
            assert_eq!(verify_realization(&realize(&done), &done), Ok(()));
            // Bazel 9.2 external/ in MODULE order. For each pair hash its
            // one-byte extension ordinal, then each file followed by a NUL.
            digest.update([u8::try_from(row.ordinal).unwrap()]);
            for text in [workspace, build] {
                digest.update(text.as_bytes());
                digest.update([0]);
            }
        }
        assert_eq!(
            hex::encode(digest.finalize()),
            "88a483a779035b8a0454050f0de44481e8a2a0f5e467353ceb8818902bcdd02b"
        );
    }

    #[test]
    fn locked_remote_jdk_rejects_the_archive_and_wrong_configurations() {
        let row = REMOTE_JDKS[0];
        let sibling = REMOTE_JDKS[1];
        assert_eq!(row.verify_spec(&spec(row)), Ok(()));
        assert!(row.verify_spec(&spec(sibling)).is_err());
        assert!(
            row.verify_build(row.build().trim_start().as_bytes())
                .is_err()
        );
        for (repo, ordinal) in [
            (row.repo, sibling.ordinal),
            (sibling.repo, sibling.ordinal),
            (row.name, row.ordinal),
            ("rules_java++toolchains+remote_jdk8_linux", row.ordinal - 1),
        ] {
            assert!(files(&transcript_at(repo, spec(row), ordinal)).is_err());
        }
        let mut changed = spec(row);
        changed.rule_id.rule_name = "http_archive".into();
        assert!(row.verify_spec(&changed).is_err());
        let mut changed = spec(row);
        changed.rule_id.bzl_file =
            CanonicalLabel::parse("@@rules_java+//toolchains:local_java_repository.bzl").unwrap();
        assert!(row.verify_spec(&changed).is_err());
        for key in ["build_file", "other"] {
            let mut changed = spec(row);
            Arc::make_mut(&mut changed.attributes).insert(key.into(), Value::Bool(true));
            assert!(row.verify_spec(&changed).is_err());
        }
    }

    #[test]
    fn locked_remote_jdk_requires_ordered_executable_workspace_and_build() {
        let row = REMOTE_JDKS[0];
        let tx = transcript_at(row.repo, spec(row), row.ordinal);
        let workspace = file(
            "WORKSPACE",
            format!("workspace(name = \"{}\")\n", row.repo).as_bytes(),
        );
        let build = file("BUILD.bazel", row.build().as_bytes());
        let inert = |mut op: RepositoryWorkspaceOperation| {
            if let RepositoryWorkspaceOperation::File { mode, .. } = &mut op {
                *mode = 0o644;
            }
            op
        };
        let bare = file(
            "WORKSPACE",
            format!("workspace(name = \"{}\")\n", row.name).as_bytes(),
        );
        let foreign = file("BUILD.bazel", REMOTE_JDKS[1].build().as_bytes());
        for (first, last) in [
            (build.clone(), workspace.clone()),
            (bare, build.clone()),
            (workspace.clone(), foreign),
            (inert(workspace.clone()), build.clone()),
            (workspace.clone(), inert(build.clone())),
        ] {
            assert!(verify_batch(&batch(&tx, first.clone(), vec![last.clone()]), &tx).is_err());
            let wrong = append(&append(&tx, first), last);
            assert!(verify_realization(&realize(&wrong), &wrong).is_err());
        }
        let one = append(&tx, workspace);
        assert!(verify_realization(&realize(&one), &one).is_err());
        assert_eq!(
            verify_batch(&batch(&one, build.clone(), vec![]), &one),
            Ok(1)
        );
        let extra = append(&append(&one, build), file("REPO.bazel", b""));
        assert!(verify_realization(&realize(&extra), &extra).is_err());
    }
}
