//! Ordered workspace proofs for the locked generated repositories.
use std::sync::Arc;

use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::OverrideAttributeKey as Key;
use slug_bzlmod_v2::OverrideAttributeValue as Value;
use slug_bzlmod_v2::RepoSpec;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryWorkspaceBody;
use slug_bzlmod_v2::RepositoryWorkspaceMode;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceResult;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_identity_v2::CanonicalLabel;
use starlark_map::small_map::SmallMap;

#[path = "apple_files.rs"]
mod apple_files;
pub(in crate::runtime::dice) use apple_files::APPLE_REPO;
pub(in crate::runtime::dice) use apple_files::APPLE_SOURCE;
pub(in crate::runtime::dice) use apple_files::verify_apple_build;
pub(in crate::runtime::dice) use apple_files::verify_apple_spec;

#[path = "cc_template.rs"]
mod cc_template;
pub(in crate::runtime::dice) use cc_template::CC_REPO;
pub(in crate::runtime::dice) use cc_template::CC_TEMPLATE;
pub(in crate::runtime::dice) use cc_template::verify_cc_build;
pub(in crate::runtime::dice) use cc_template::verify_cc_source;
pub(in crate::runtime::dice) use cc_template::verify_cc_spec;

#[path = "jdk_files.rs"]
mod jdk_files;
pub(in crate::runtime::dice) use jdk_files::JDK_REPO;
pub(in crate::runtime::dice) use jdk_files::jdk_message;
pub(in crate::runtime::dice) use jdk_files::verify_jdk_build;
pub(in crate::runtime::dice) use jdk_files::verify_jdk_prefix;
pub(in crate::runtime::dice) use jdk_files::verify_jdk_spec;

#[path = "kotlin_files.rs"]
mod kotlin_files;
pub(in crate::runtime::dice) use kotlin_files::KOTLIN_REPO;
pub(in crate::runtime::dice) use kotlin_files::KOTLIN_TEMPLATES;
pub(in crate::runtime::dice) use kotlin_files::verify_kotlin_source;
pub(in crate::runtime::dice) use kotlin_files::verify_kotlin_spec;

#[path = "python_config_files.rs"]
mod python_config_files;
pub(in crate::runtime::dice) use python_config_files::PYTHON_CONFIG_REPO;
pub(in crate::runtime::dice) use python_config_files::verify_python_config_file;
pub(in crate::runtime::dice) use python_config_files::verify_python_config_spec;

#[path = "python_hub.rs"]
mod python_hub;
pub(in crate::runtime::dice) use python_hub::PYTHON_HUB_REPO;
pub(in crate::runtime::dice) use python_hub::verify_python_hub_build;
pub(in crate::runtime::dice) use python_hub::verify_python_hub_rule;

#[path = "remote_jdk.rs"]
mod remote_jdk;
pub(in crate::runtime::dice) use remote_jdk::REMOTE_JDKS;
pub(in crate::runtime::dice) use remote_jdk::RemoteJdk;

#[path = "swift_files.rs"]
mod swift_files;
pub(in crate::runtime::dice) use swift_files::SWIFT_REPO;
pub(in crate::runtime::dice) use swift_files::verify_swift_build;
pub(in crate::runtime::dice) use swift_files::verify_swift_spec;

#[path = "uv.rs"]
mod uv;
pub(in crate::runtime::dice) use uv::UV_BUILD;
pub(in crate::runtime::dice) use uv::UV_REPO;
pub(in crate::runtime::dice) use uv::verify_uv_spec;

type Contents = SmallMap<Key, Value>;
type Check<T> = Result<T, &'static str>;
const HUB: &str = "rules_rust++crate+slug_crates";
const TRAILER: &[u8] = br#"workspace(name = "rules_rust++crate+slug_crates")"#;

// rules_rust 0.73.0 repository_utils.bzl:1127–1143, with the root's
// explicit rustfmt nightly 2025-09-14. The default yields a same-size BUILD.
const TOOLCHAIN_FILES: [(&str, usize, [u8; 32]); 2] = [
    (
        "WORKSPACE.bazel",
        52,
        [
            0x26, 0x2c, 0xb8, 0x2e, 0x4a, 0xd0, 0x63, 0x64, 0x65, 0x78, 0x79, 0x41, 0xbe, 0x92,
            0x89, 0xd6, 0xa7, 0x01, 0x6d, 0x20, 0x30, 0xb8, 0x9b, 0xb7, 0x12, 0xfa, 0x65, 0xa4,
            0x30, 0x8b, 0x74, 0xf9,
        ],
    ),
    (
        "BUILD.bazel",
        34_099,
        [
            0x7a, 0x36, 0x6c, 0xe0, 0x33, 0xf0, 0x9c, 0xbd, 0x38, 0xe9, 0xb7, 0xbc, 0x85, 0xdc,
            0xcf, 0xf4, 0xa7, 0x87, 0xec, 0xc3, 0x69, 0x5b, 0x8e, 0x8a, 0x02, 0xd0, 0x2d, 0x1b,
            0xfa, 0xec, 0x1d, 0x57,
        ],
    ),
];

fn verify_toolchains_file(
    index: usize,
    path: &str,
    len: usize,
    digest: impl FnOnce() -> [u8; 32],
) -> Check<()> {
    let &(name, size, sha) = TOOLCHAIN_FILES
        .get(index)
        .ok_or("unexpected_toolchains_file_index")?;
    if path != name || len != size || digest() != sha {
        return Err("unexpected_toolchains_file");
    }
    Ok(())
}

pub(in crate::runtime::dice) fn verify_toolchains_build(bytes: &[u8]) -> Check<()> {
    verify_toolchains_file(1, "BUILD.bazel", bytes.len(), || {
        Sha256::digest(bytes).into()
    })
}

// rules_shell 0.6.1 shell/private/repositories/sh_config.bzl:53–96,125–138.
// The command separately verifies which("bash") resolved to /usr/bin/bash.
pub(in crate::runtime::dice) const SHELL_REPO: &str =
    "rules_shell++sh_configure+local_config_shell";
const SHELL_BUILD_SHA256: [u8; 32] = [
    0x6a, 0x60, 0x59, 0x4d, 0x48, 0xa8, 0x04, 0x6d, 0x32, 0xf3, 0x65, 0xd2, 0x61, 0xd8, 0xab, 0x0a,
    0xb8, 0x0b, 0x48, 0x6a, 0x0e, 0xf7, 0xea, 0xe3, 0xbf, 0x9a, 0xb2, 0xf2, 0x2d, 0x83, 0xdf, 0x8a,
];

pub(in crate::runtime::dice) fn verify_shell_spec(spec: &RepoSpec) -> Check<()> {
    if spec.rule_id.bzl_file
        != CanonicalLabel::parse("@@rules_shell+//shell/private/repositories:sh_config.bzl")
            .unwrap()
        || spec.rule_id.rule_name != "sh_config"
        || !spec.attributes.is_empty()
    {
        return Err("invalid_shell_spec");
    }
    Ok(())
}

fn verify_shell_file(
    index: usize,
    path: &str,
    len: usize,
    digest: impl FnOnce() -> [u8; 32],
) -> Check<()> {
    if index != 0 || path != "BUILD" || len != 1_599 || digest() != SHELL_BUILD_SHA256 {
        return Err("unexpected_shell_file");
    }
    Ok(())
}

pub(in crate::runtime::dice) fn verify_shell_build(bytes: &[u8]) -> Check<()> {
    verify_shell_file(0, "BUILD", bytes.len(), || Sha256::digest(bytes).into())
}

// rules_java 9.1.0 java/rules_java_deps.bzl, Bazel >= 8 branch.
// Signatures from platforms_module_preparation_tests::GENERATED_JAVA_PROXY_FILES.
pub(in crate::runtime::dice) const JAVA_PROXY_REPO: &str =
    "rules_java++compatibility_proxy+compatibility_proxy";

pub(in crate::runtime::dice) fn verify_java_proxy_spec(spec: &RepoSpec) -> Check<()> {
    if spec.rule_id.bzl_file
        != CanonicalLabel::parse("@@rules_java+//java:rules_java_deps.bzl").unwrap()
        || spec.rule_id.rule_name != "_compatibility_proxy_repo_rule"
        || !spec.attributes.is_empty()
    {
        return Err("invalid_java_proxy_spec");
    }
    Ok(())
}

fn verify_java_file(
    index: usize,
    path: &str,
    len: usize,
    digest: impl FnOnce() -> [u8; 32],
) -> Check<()> {
    let expected: [u8; 32] = match (index, path, len) {
        (0, "BUILD.bazel", 461) => [
            0x5c, 0x7d, 0xf4, 0x20, 0x2f, 0x4f, 0x77, 0x62, 0x9a, 0xf3, 0x24, 0x74, 0x92, 0x1a,
            0xc5, 0x64, 0x8e, 0x23, 0xb9, 0x8b, 0xd0, 0x8a, 0x83, 0xdd, 0xd3, 0x78, 0x35, 0x8e,
            0xbb, 0x6e, 0x55, 0xa6,
        ],
        (1, "proxy.bzl", 1_778) => [
            0x5c, 0xf2, 0xdb, 0x41, 0xa6, 0xd4, 0x54, 0xa9, 0xfb, 0x45, 0x25, 0xf2, 0x89, 0x91,
            0xa1, 0xbb, 0x42, 0xb8, 0xea, 0x44, 0x83, 0x29, 0x7c, 0x7b, 0xe3, 0xcf, 0x42, 0x63,
            0x02, 0x21, 0xa7, 0x8d,
        ],
        _ => return Err("unexpected_java_proxy_file"),
    };
    if digest() != expected {
        return Err("changed_java_proxy_file");
    }
    Ok(())
}

pub(in crate::runtime::dice) fn verify_java_proxy(bytes: &[u8]) -> Check<()> {
    verify_java_file(1, "proxy.bzl", bytes.len(), || Sha256::digest(bytes).into())
}

// platforms 1.1.0 host/extension.bzl, Linux x86_64. Both leading and
// trailing newlines belong to the authored triple-quoted strings.
pub(in crate::runtime::dice) const HOST_REPO: &str = "platforms+host_platform+host_platform";
const HOST_BUILD: &[u8] = br#"
# DO NOT EDIT: automatically generated BUILD file
exports_files(["constraints.bzl"])
"#;
pub(in crate::runtime::dice) const HOST_CONSTRAINTS: &[u8] = br#"
# DO NOT EDIT: automatically generated constraints list
HOST_CONSTRAINTS = [
  '@platforms//cpu:x86_64',
  '@platforms//os:linux',
]
"#;
const HOST_FILES: [(&str, &[u8]); 2] = [
    ("BUILD.bazel", HOST_BUILD),
    ("constraints.bzl", HOST_CONSTRAINTS),
];

pub(in crate::runtime::dice) fn verify_host_spec(spec: &RepoSpec) -> Check<()> {
    if spec.rule_id.bzl_file != CanonicalLabel::parse("@@platforms//host:extension.bzl").unwrap()
        || spec.rule_id.rule_name != "host_platform_repo"
        || !spec.attributes.is_empty()
    {
        return Err("invalid_host_spec");
    }
    Ok(())
}

// Bazel 9.2 tools/res/winsdk_configure.bzl:61–63,142–170. On Linux
// there are no rc.exe toolchains. Both files are explicitly non-executable.
pub(in crate::runtime::dice) const WINSDK_REPO: &str =
    "bazel_tools+winsdk_configure+local_config_winsdk";
const WINSDK_TOOLCHAINS: &[u8] = b"# Auto-generated by winsdk_configure.bzl

def register_local_rc_exe_toolchains():
    pass
";
const WINSDK_FILES: [(&str, &[u8]); 2] = [("BUILD", b""), ("toolchains.bzl", WINSDK_TOOLCHAINS)];

pub(in crate::runtime::dice) fn verify_winsdk_spec(spec: &RepoSpec) -> Check<()> {
    if spec.rule_id.bzl_file
        != CanonicalLabel::parse("@@bazel_tools//tools/res:winsdk_configure.bzl").unwrap()
        || spec.rule_id.rule_name != "winsdk_configure"
        || !spec.attributes.is_empty()
    {
        return Err("invalid_winsdk_spec");
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Files<'a> {
    Hub(&'a Contents),
    AutomaticBoundary {
        writes: &'static [(&'static str, &'static [u8])],
        mode: u16,
    },
    Toolchains,
    Cc,
    Shell,
    Apple,
    JavaProxy,
    PythonConfig,
    PythonHub,
    Kotlin,
    Swift,
    RemoteJdk {
        repo: &'static str,
        build: &'a str,
    },
}

impl Files<'_> {
    fn mode(self, index: usize) -> u16 {
        match self {
            Self::AutomaticBoundary { mode, .. } => mode,
            Self::PythonHub => 0o644,
            Self::Kotlin if index != 0 => 0o644,
            Self::Kotlin
            | Self::Hub(_)
            | Self::Toolchains
            | Self::Cc
            | Self::Shell
            | Self::Swift
            | Self::Apple
            | Self::JavaProxy
            | Self::PythonConfig
            | Self::RemoteJdk { .. } => 0o755,
        }
    }
}

// The caller authenticated the reservation before issuance. The hub reads
// its ordered Starlark strings directly (crates_vendor.bzl:722–750).
fn files(transcript: &RepositoryWorkspaceTranscript) -> Check<Files<'_>> {
    let reservation = transcript.reservation();
    let spec = reservation.expected_repo_spec();
    match reservation.repository().as_str() {
        HUB => match spec.attributes.get("contents") {
            Some(Value::Map(files)) if spec.attributes.len() == 1 && !files.is_empty() => {
                Ok(Files::Hub(files))
            }
            _ => Err("invalid_hub_contents"),
        },
        HOST_REPO if reservation.ordinal() == 0 => {
            verify_host_spec(spec)?;
            Ok(Files::AutomaticBoundary {
                writes: &HOST_FILES,
                mode: 0o755,
            })
        }
        WINSDK_REPO if reservation.ordinal() == 0 => {
            verify_winsdk_spec(spec)?;
            Ok(Files::AutomaticBoundary {
                writes: &WINSDK_FILES,
                mode: 0o644,
            })
        }
        CC_REPO if reservation.ordinal() == 0 => {
            verify_cc_spec(spec)?;
            Ok(Files::Cc)
        }
        SHELL_REPO if reservation.ordinal() == 0 => {
            verify_shell_spec(spec)?;
            Ok(Files::Shell)
        }
        APPLE_REPO if reservation.ordinal() == 0 => {
            verify_apple_spec(spec)?;
            Ok(Files::Apple)
        }
        JAVA_PROXY_REPO if reservation.ordinal() == 0 => {
            verify_java_proxy_spec(spec)?;
            Ok(Files::JavaProxy)
        }
        PYTHON_CONFIG_REPO if reservation.ordinal() == 0 => {
            verify_python_config_spec(spec)?;
            Ok(Files::PythonConfig)
        }
        PYTHON_HUB_REPO => {
            // The verified route supplies the ordinal. The writer matches
            // its owner, ordinal and full RepoSpec against this reservation.
            verify_python_hub_rule(spec)?;
            Ok(Files::PythonHub)
        }
        UV_REPO if reservation.ordinal() == 0 => {
            verify_uv_spec(spec)?;
            Ok(Files::AutomaticBoundary {
                writes: &uv::UV_FILES,
                mode: 0o755,
            })
        }
        KOTLIN_REPO if reservation.ordinal() == 1 => {
            verify_kotlin_spec(spec)?;
            Ok(Files::Kotlin)
        }
        SWIFT_REPO if reservation.ordinal() == 14 => {
            verify_swift_spec(spec)?;
            Ok(Files::Swift)
        }
        super::TOOLCHAINS_REPO if reservation.ordinal() == super::TOOLCHAINS_ORDINAL => {
            super::verify_toolchains_spec(spec)?;
            Ok(Files::Toolchains)
        }
        repo => {
            let &row = REMOTE_JDKS
                .iter()
                .find(|row| row.repo == repo && row.ordinal == reservation.ordinal())
                .ok_or("unknown_generated_sequence")?;
            Ok(Files::RemoteJdk {
                repo: row.repo,
                build: row.checked_build(spec)?,
            })
        }
    }
}

fn verify_file<'a>(
    files: Files<'_>,
    index: usize,
    operation: &'a RepositoryWorkspaceOperation,
) -> Check<(&'a str, &'a RepositoryWorkspaceBody)> {
    let file = || match operation {
        RepositoryWorkspaceOperation::File { path, body, mode } if *mode == files.mode(index) => {
            Ok((path.as_str(), body))
        }
        _ => Err("unexpected_generated_write"),
    };
    let workspace;
    let (name, bytes) = match files {
        Files::Cc => return cc_template::verify(index, operation),
        Files::Kotlin => return kotlin_files::verify(index, operation),
        Files::RemoteJdk { repo, build } => match index {
            0 => {
                workspace = format!("workspace(name = \"{repo}\")\n");
                ("WORKSPACE", workspace.as_bytes())
            }
            1 => ("BUILD.bazel", build.as_bytes()),
            _ => return Err("unexpected_remote_jdk_index"),
        },
        Files::Hub(contents) => match contents.get_index(index) {
            Some((Key::String(path), Value::String(text))) => (path.as_str(), text.as_bytes()),
            None if index == contents.len() => ("WORKSPACE.bazel", TRAILER),
            _ => return Err("unexpected_hub_file_index"),
        },
        Files::AutomaticBoundary { writes, .. } => {
            *writes.get(index).ok_or("unexpected_generated_file_index")?
        }
        Files::Toolchains
        | Files::Shell
        | Files::Swift
        | Files::Apple
        | Files::JavaProxy
        | Files::PythonConfig
        | Files::PythonHub => {
            let (path, body) = file()?;
            let digest = || {
                let mut hash = Sha256::new();
                body.for_each_chunk(&mut |chunk| hash.update(chunk));
                hash.finalize().into()
            };
            if matches!(files, Files::Shell) {
                verify_shell_file(index, path, body.len(), digest)?;
            } else if matches!(files, Files::Swift) {
                swift_files::verify_file(index, path, body.len(), digest)?;
            } else if matches!(files, Files::Apple) {
                apple_files::verify_file(index, path, body.len(), digest)?;
            } else if matches!(files, Files::JavaProxy) {
                verify_java_file(index, path, body.len(), digest)?;
            } else if matches!(files, Files::PythonConfig) {
                python_config_files::verify_file(index, path, body.len(), digest)?;
            } else if matches!(files, Files::PythonHub) {
                python_hub::verify_file(index, path, body.len(), digest)?;
            } else {
                verify_toolchains_file(index, path, body.len(), digest)?;
            }
            return Ok((path, body));
        }
    };
    let (path, body) = file()?;
    if path != name || !body.equals_slice(bytes) {
        return Err("unexpected_generated_write");
    }
    Ok((path, body))
}

pub(in crate::runtime::dice) fn verify_batch(
    need: &SourcePreparationNeeds,
    transcript: &RepositoryWorkspaceTranscript,
) -> Check<usize> {
    let operations = need.workspace_operations();
    let demand = operations
        .values()
        .next()
        .ok_or("missing_generated_write")?;
    if operations.len() != 1
        || *need != SourcePreparationNeeds::repository_workspace_operation(demand.clone())
        || !demand.selected_entries().is_empty()
    {
        return Err("mixed_generated_write");
    }
    let request = demand.request();
    if !transcript.is_exact_next_request(request) {
        return Err("foreign_generated_predecessor");
    }
    if transcript.reservation().repository().as_str() == JDK_REPO {
        return jdk_files::verify_offer(transcript, demand);
    }
    let files = files(transcript)?;
    match files {
        Files::Cc => cc_template::verify_declaration(demand)?,
        Files::Kotlin => kotlin_files::verify_declaration(demand)?,
        Files::Apple => apple_files::verify_declaration(demand)?,
        _ if !demand.declared_sources().is_empty() => return Err("mixed_generated_write"),
        _ => {}
    }
    for (offset, operation) in std::iter::once(request.operation())
        .chain(demand.file_tail())
        .enumerate()
    {
        verify_file(files, request.index() + offset, operation)?;
    }
    // Core binds each tail operand to the actual successor. This number is
    // an upper bound on progress, never a cursor into the next batch.
    Ok(1 + demand.file_tail().len())
}

pub(in crate::runtime::dice) fn verify_realization(
    need: &SourcePreparationNeeds,
    transcript: &RepositoryWorkspaceTranscript,
) -> Check<()> {
    let requests = need.repository_materializations();
    let request = requests
        .values()
        .next()
        .ok_or("missing_generated_realization")?;
    let RepositoryMaterializationKind::GeneralWorkspace(realization) = &request.kind else {
        return Err("wrong_generated_realization");
    };
    if requests.len() != 1
        || *need != SourcePreparationNeeds::repository(request.as_ref().clone())
        || request.validate_general_workspace_binding().is_err()
        || !Arc::ptr_eq(realization.reservation(), transcript.reservation())
        || !Arc::ptr_eq(realization.transcript().initial(), transcript.initial())
        || !std::ptr::eq(realization.transcript().records(), transcript.records())
        || realization.transcript() != transcript
    {
        return Err("foreign_generated_realization");
    }
    if transcript.reservation().repository().as_str() == JDK_REPO {
        verify_jdk_prefix(transcript)?;
        if transcript.records().len() != 3
            || realization.created_repo_boundary().is_some()
            || realization.final_state() != transcript.current()
        {
            return Err("incomplete_jdk_realization");
        }
        return Ok(());
    }
    let files = files(transcript)?;
    let state = realization.final_state();
    let [root] = transcript.initial().entries() else {
        return Err("unexpected_generated_root");
    };
    // Slug adds the marker when sealing, outside the authored history.
    // An extra request writing even the same bytes is a different transcript.
    let (writes, automatic) = match files {
        Files::Hub(contents) => (contents.len() + 1, false),
        Files::Toolchains => (TOOLCHAIN_FILES.len(), false),
        Files::RemoteJdk { .. } => (2, false),
        Files::AutomaticBoundary { writes, .. } => (writes.len(), true),
        Files::Cc | Files::Shell | Files::Swift | Files::Apple => (1, true),
        Files::JavaProxy => (2, true),
        Files::PythonConfig => (python_config_files::FILES.len(), true),
        Files::PythonHub => (3, true),
        Files::Kotlin => (4, false),
    };
    let mut entries = match (automatic, realization.created_repo_boundary()) {
        (false, None) => 1,
        (true, Some(marker))
            if marker.path() == "REPO.bazel"
                && transcript.current().entry("REPO.bazel").is_none()
                && state.entry("REPO.bazel") == Some(marker)
                && marker.mode() == 0o644
                && matches!(marker.node(), RepositoryWorkspaceNode::File(body) if body.equals_slice(b"")) =>
        {
            2
        }
        _ => return Err("unexpected_generated_boundary"),
    };
    if transcript.records().len() != writes
        || state.mode() != RepositoryWorkspaceMode::Archive
        || !state.source_bindings().is_empty()
        || state.entry("") != Some(root)
    {
        return Err("incomplete_generated_realization");
    }
    for (index, record) in transcript.records().iter().enumerate() {
        let (path, verified) = verify_file(files, index, record.request().operation())?;
        let entry = state.entry(path).ok_or("missing_generated_file")?;
        if !matches!(record.result(), RepositoryWorkspaceResult::Unit)
            || entry.mode() != files.mode(index)
            || !matches!(entry.node(), RepositoryWorkspaceNode::File(body) if body == verified)
        {
            return Err("changed_generated_file");
        }
        entries += 1;
        // Each validated alias contributes one distinct, single-component
        // parent. mkdir uses the process umask, so retain its observed mode.
        if let Some(alias) = path.strip_suffix("/BUILD.bazel") {
            let dir = state.entry(alias).ok_or("missing_hub_package")?;
            if !matches!(dir.node(), RepositoryWorkspaceNode::Directory)
                || record.request().predecessor().entry(alias).is_some()
                || record.next().entry(alias) != Some(dir)
            {
                return Err("changed_hub_package");
            }
            entries += 1;
        }
    }
    if state.entries().len() != entries {
        return Err("extra_generated_entries");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepositoryMaterializationRequest;
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;
    use slug_bzlmod_v2::RepositoryWorkspaceEntry;
    use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
    use slug_bzlmod_v2::RepositoryWorkspaceRealization;
    use slug_bzlmod_v2::RepositoryWorkspaceReservation;
    use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::NormalizedAbsolutePath;
    use slug_workspace_v2::PathObservationInstanceId;

    use super::*;

    fn initial() -> RepositoryWorkspaceTranscript {
        let files = [("defs.bzl", "é"), ("pkg/BUILD.bazel", "alias")]
            .into_iter()
            .map(|(name, body)| (Key::String(name.into()), Value::String(body.into())))
            .collect();
        let spec = RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse(
                    "@@rules_rust+//crate_universe/private:crates_vendor.bzl",
                )
                .unwrap(),
                rule_name: "crates_vendor_remote_repository".into(),
            },
            attributes: Arc::new(SmallMap::from_iter([(
                compact_str::CompactString::new("contents"),
                Value::Map(Arc::new(files)),
            )])),
        };
        transcript(HUB, spec)
    }

    fn host_spec() -> RepoSpec {
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@platforms//host:extension.bzl").unwrap(),
                rule_name: "host_platform_repo".into(),
            },
            attributes: Arc::default(),
        }
    }

    fn winsdk_spec() -> RepoSpec {
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/res:winsdk_configure.bzl")
                    .unwrap(),
                rule_name: "winsdk_configure".into(),
            },
            attributes: Arc::default(),
        }
    }

    fn shell_spec() -> RepoSpec {
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse(
                    "@@rules_shell+//shell/private/repositories:sh_config.bzl",
                )
                .unwrap(),
                rule_name: "sh_config".into(),
            },
            attributes: Arc::default(),
        }
    }

    fn transcript(repo: &str, spec: RepoSpec) -> RepositoryWorkspaceTranscript {
        transcript_at(repo, spec, 0)
    }

    pub(super) fn transcript_at(
        repo: &str,
        spec: RepoSpec,
        ordinal: usize,
    ) -> RepositoryWorkspaceTranscript {
        transcript_with_body_limit(repo, spec, ordinal, 4096)
    }

    pub(super) fn transcript_with_body_limit(
        repo: &str,
        spec: RepoSpec,
        ordinal: usize,
        body_bytes: u64,
    ) -> RepositoryWorkspaceTranscript {
        let reservation = RepositoryWorkspaceReservation::new(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            crate::runtime::dice::physical_root_owner_for_test(),
            CanonicalRepoName::new(repo).unwrap(),
            ordinal,
            Arc::new(spec),
            NormalizedAbsolutePath::new("/external/hub").unwrap(),
            PathObservationInstanceId::new(1),
            7,
            RepositoryWorkspaceRetentionLimits::new(1, 1024 * 1024, body_bytes).unwrap(),
        )
        .unwrap();
        RepositoryWorkspaceTranscript::new(Arc::new(reservation), 0o755).unwrap()
    }

    pub(super) fn file(path: &str, bytes: &[u8]) -> RepositoryWorkspaceOperation {
        RepositoryWorkspaceOperation::File {
            path: path.into(),
            body: bytes.to_vec().into(),
            mode: 0o755,
        }
    }

    pub(super) fn batch(
        tx: &RepositoryWorkspaceTranscript,
        first: RepositoryWorkspaceOperation,
        tail: Vec<RepositoryWorkspaceOperation>,
    ) -> SourcePreparationNeeds {
        let request = Arc::new(tx.request(first).unwrap());
        let demand = RepositoryWorkspaceOperationDemand::new(request, Arc::from([])).unwrap();
        SourcePreparationNeeds::repository_workspace_operation(Arc::new(
            demand.with_file_tail(tail),
        ))
    }

    pub(super) fn append(
        tx: &RepositoryWorkspaceTranscript,
        op: RepositoryWorkspaceOperation,
    ) -> RepositoryWorkspaceTranscript {
        let request = tx.request(op).unwrap();
        let (RepositoryWorkspaceOperation::File { path, body, mode }
        | RepositoryWorkspaceOperation::Template {
            path, body, mode, ..
        }) = request.operation()
        else {
            unreachable!()
        };
        let mut entries = tx.current().entries().to_vec();
        if let Some((parent, _)) = path.split_once('/') {
            entries.push(
                RepositoryWorkspaceEntry::new(
                    parent.into(),
                    0o700,
                    RepositoryWorkspaceNode::Directory,
                )
                .unwrap(),
            );
        }
        entries.push(
            RepositoryWorkspaceEntry::new(
                path.clone(),
                *mode,
                RepositoryWorkspaceNode::File(body.clone()),
            )
            .unwrap(),
        );
        entries.sort_by(|a, b| a.path().cmp(b.path()));
        tx.complete(
            request,
            RepositoryWorkspaceResult::Unit,
            RepositoryWorkspaceMode::Archive,
            entries,
        )
        .unwrap()
    }

    pub(super) fn realize(tx: &RepositoryWorkspaceTranscript) -> SourcePreparationNeeds {
        materialization(
            tx.realize_successful_repository_for_seal(tx.records().len())
                .unwrap(),
        )
    }

    fn materialization(realization: RepositoryWorkspaceRealization) -> SourcePreparationNeeds {
        let reservation = realization.reservation();
        SourcePreparationNeeds::repository(RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: reservation.workspace().clone(),
                canonical_repo: reservation.repository().clone(),
            },
            repo_spec: reservation.expected_repo_spec().as_ref().clone(),
            kind: RepositoryMaterializationKind::GeneralWorkspace(realization),
        })
    }

    #[test]
    fn locked_cc_template_binds_source_substitution_and_build_before_sealing() {
        use slug_bzlmod_v2::HostRepositoryLabelPathValue;
        use slug_workspace_v2::PathObservationNamespace;

        // rules_cc 0.2.17 cc/private/toolchain/BUILD.toolchains.tpl verbatim.
        const SOURCE: &str = r#"load("@platforms//host:constraints.bzl", "HOST_CONSTRAINTS")

toolchain(
    name = "cc-toolchain-%{name}",
    exec_compatible_with = HOST_CONSTRAINTS,
    target_compatible_with = HOST_CONSTRAINTS,
    toolchain = "@local_config_cc//:cc-compiler-%{name}",
    toolchain_type = "@bazel_tools//tools/cpp:toolchain_type",
)

toolchain(
    name = "cc-toolchain-armeabi-v7a",
    exec_compatible_with = HOST_CONSTRAINTS,
    target_compatible_with = [
        "@platforms//cpu:armv7",
        "@platforms//os:android",
    ],
    toolchain = "@local_config_cc//:cc-compiler-armeabi-v7a",
    toolchain_type = "@bazel_tools//tools/cpp:toolchain_type",
)
"#;
        let build = SOURCE.replace("%{name}", "k8");
        assert_eq!(verify_cc_source(SOURCE.as_bytes()), Ok(()));
        assert_eq!(verify_cc_build(build.as_bytes()), Ok(()));
        let source = HostRepositoryLabelPathValue::new(
            NormalizedAbsolutePath::new(
                "/__slug_repositories__/cc/cc/private/toolchain/BUILD.toolchains.tpl",
            )
            .unwrap(),
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(2)),
        )
        .unwrap();
        let template = RepositoryWorkspaceOperation::Template {
            path: "BUILD".into(),
            body: build.as_bytes().to_vec().into(),
            mode: 0o755,
            source,
            source_body: SOURCE.as_bytes().to_vec().into(),
            substitutions: SmallMap::from_iter([(
                compact_str::CompactString::new("%{name}"),
                "k8".into(),
            )]),
        };
        let tx = transcript(CC_REPO, cc_spec());
        assert!(verify_file(Files::Cc, 0, &template).is_ok());
        assert!(verify_file(Files::Cc, 1, &template).is_err());
        assert!(verify_file(Files::Toolchains, 0, &template).is_err());
        assert!(verify_file(Files::Cc, 0, &file("BUILD", build.as_bytes())).is_err());
        // The operation alone cannot authorize a source snapshot.
        assert_eq!(
            verify_batch(&batch(&tx, template.clone(), vec![]), &tx),
            Err("expected_one_cc_source")
        );
        let done = append(&tx, template.clone());
        assert_eq!(verify_realization(&realize(&done), &done), Ok(()));
        let missing = materialization(done.realize_for_seal(1).unwrap());
        assert!(verify_realization(&missing, &done).is_err());

        for mutation in [
            "path",
            "mode",
            "namespace",
            "label",
            "source",
            "cpu",
            "extra",
            "build",
        ] {
            let mut changed = template.clone();
            let RepositoryWorkspaceOperation::Template {
                path,
                mode,
                source,
                source_body,
                substitutions,
                body,
            } = &mut changed
            else {
                unreachable!()
            };
            match mutation {
                "path" => *path = "BUILD.bazel".into(),
                "mode" => *mode = 0o644,
                "namespace" => {
                    *source = HostRepositoryLabelPathValue::new(
                        source.path().clone(),
                        PathObservationNamespace::Host,
                    )
                    .unwrap()
                }
                "label" => {
                    *source = HostRepositoryLabelPathValue::new(
                        NormalizedAbsolutePath::new(
                            "/__slug_repositories__/cc/BUILD.toolchains.tpl",
                        )
                        .unwrap(),
                        source.namespace(),
                    )
                    .unwrap()
                }
                "source" => *source_body = SOURCE.replace("%{name}", "%{arch}").into_bytes().into(),
                "cpu" => *substitutions.get_mut("%{name}").unwrap() = "piii".into(),
                "extra" => {
                    substitutions.insert("unused".into(), "k8".into());
                }
                "build" => *body = build.replace("k8", "k9").into_bytes().into(),
                _ => unreachable!(),
            }
            assert!(verify_file(Files::Cc, 0, &changed).is_err(), "{mutation}");
        }
    }

    fn cc_spec() -> RepoSpec {
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse(
                    "@@rules_cc+//cc/private/toolchain:cc_configure.bzl",
                )
                .unwrap(),
                rule_name: "cc_autoconf_toolchains".into(),
            },
            attributes: Arc::default(),
        }
    }

    #[test]
    fn locked_cc_template_refuses_compiler_discovery_and_unexpected_attributes() {
        let mut spec = cc_spec();
        assert_eq!(verify_cc_spec(&spec), Ok(()));
        spec.rule_id.rule_name = "cc_autoconf".into();
        assert!(files(&transcript(CC_REPO, spec)).is_err());
        spec = cc_spec();
        spec.rule_id.bzl_file = CanonicalLabel::parse("@@rules_cc+//cc:extensions.bzl").unwrap();
        assert!(verify_cc_spec(&spec).is_err());
        spec = cc_spec();
        Arc::make_mut(&mut spec.attributes).insert(
            "name".into(),
            Value::String("local_config_cc_toolchains".into()),
        );
        assert!(verify_cc_spec(&spec).is_err());
        assert!(
            files(&transcript(
                "rules_cc++cc_configure_extension+local_config_cc",
                cc_spec()
            ))
            .is_err()
        );
    }

    fn apple_spec() -> RepoSpec {
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@apple_support+//crosstool:setup_internal.bzl")
                    .unwrap(),
                rule_name: "apple_cc_autoconf_toolchains".into(),
            },
            attributes: Arc::default(),
        }
    }

    #[test]
    fn locked_apple_rejects_compiler_discovery_and_rule_drift() {
        let mut spec = apple_spec();
        assert_eq!(verify_apple_spec(&spec), Ok(()));
        spec.rule_id.rule_name = "apple_cc_autoconf".into();
        assert!(files(&transcript(APPLE_REPO, spec)).is_err());
        spec = apple_spec();
        spec.rule_id.bzl_file =
            CanonicalLabel::parse("@@apple_support+//crosstool:setup.bzl").unwrap();
        assert!(verify_apple_spec(&spec).is_err());
        spec = apple_spec();
        Arc::make_mut(&mut spec.attributes).insert(
            "name".into(),
            Value::String("local_config_apple_cc_toolchains".into()),
        );
        assert!(verify_apple_spec(&spec).is_err());
        assert!(
            files(&transcript(
                "apple_support++apple_cc_configure_extension+local_config_apple_cc",
                apple_spec()
            ))
            .is_err()
        );
    }

    #[test]
    fn locked_apple_requires_a_source_bound_copy_and_automatic_boundary() {
        let tx = transcript(APPLE_REPO, apple_spec());
        let changed = [b'x'; 734];
        assert!(verify_apple_build(&changed).is_err());
        let mut build = file("BUILD", &changed);
        // Check the Label read before attempting to match the emitted bytes.
        assert_eq!(
            verify_batch(&batch(&tx, build.clone(), vec![]), &tx),
            Err("expected_one_apple_source")
        );
        let done = append(&tx, build.clone());
        assert_eq!(
            verify_realization(&realize(&done), &done),
            Err("unexpected_apple_file")
        );
        let missing = materialization(done.realize_for_seal(1).unwrap());
        assert_eq!(
            verify_realization(&missing, &done),
            Err("unexpected_generated_boundary")
        );
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut build {
            *mode = 0o644;
        }
        assert!(matches!(
            verify_file(Files::Apple, 0, &build),
            Err("unexpected_generated_write")
        ));
    }

    #[test]
    fn locked_shell_requires_the_empty_sh_config_call() {
        let mut spec = shell_spec();
        assert!(matches!(
            files(&transcript(SHELL_REPO, spec.clone())),
            Ok(Files::Shell)
        ));
        spec.rule_id.bzl_file =
            CanonicalLabel::parse("@@rules_shell+//shell/private/extensions:sh_configure.bzl")
                .unwrap();
        assert!(verify_shell_spec(&spec).is_err());
        spec = shell_spec();
        spec.rule_id.rule_name = "sh_configure".into();
        assert!(verify_shell_spec(&spec).is_err());
        spec = shell_spec();
        Arc::make_mut(&mut spec.attributes)
            .insert("name".into(), Value::String("local_config_shell".into()));
        assert!(files(&transcript(SHELL_REPO, spec)).is_err());
        assert!(files(&transcript(SHELL_REPO, cc_spec())).is_err());
    }

    #[test]
    fn locked_shell_requires_one_executable_build_and_rejects_empty_path() {
        let sha = |hex: &str| {
            let mut digest = [0; 32];
            hex::decode_to_slice(hex, &mut digest).unwrap();
            digest
        };
        let pinned = || sha("6a60594d48a8046d32f365d261d8ab0ab80b486a0ef7eae3bf9ab2f22d83df8a");
        // The older GENERATED_SHELL_CONFIG_FILES signature has path = "" on Linux.
        let empty = || sha("4f583137fa3a5db8ea7160d5ae07f877316429e01513222d93f3d784417b2e4e");
        assert_eq!(verify_shell_file(0, "BUILD", 1_599, pinned), Ok(()));
        assert!(verify_shell_file(1, "BUILD", 1_599, pinned).is_err());
        assert!(verify_shell_file(0, "BUILD.bazel", 1_599, pinned).is_err());
        assert!(verify_shell_file(0, "BUILD", 1_586, empty).is_err());
        assert!(verify_shell_file(0, "BUILD", 1_586, pinned).is_err());
        assert!(verify_shell_file(0, "BUILD", 1_599, empty).is_err());

        let tx = transcript(SHELL_REPO, shell_spec());
        let changed = [b'x'; 1_599];
        assert!(verify_shell_build(&changed).is_err());
        let mut build = file("BUILD", &changed);
        assert_eq!(
            verify_batch(&batch(&tx, build.clone(), vec![]), &tx),
            Err("unexpected_shell_file")
        );
        let done = append(&tx, build.clone());
        assert_eq!(
            verify_realization(&realize(&done), &done),
            Err("unexpected_shell_file")
        );
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut build {
            *mode = 0o644;
        }
        assert_eq!(
            verify_batch(&batch(&tx, build, vec![]), &tx),
            Err("unexpected_generated_write")
        );
    }

    fn java_proxy_spec() -> RepoSpec {
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@rules_java+//java:rules_java_deps.bzl").unwrap(),
                rule_name: "_compatibility_proxy_repo_rule".into(),
            },
            attributes: Arc::default(),
        }
    }

    #[test]
    fn locked_java_proxy_requires_the_empty_rules_java_call() {
        let mut spec = java_proxy_spec();
        assert!(matches!(
            files(&transcript(JAVA_PROXY_REPO, spec.clone())),
            Ok(Files::JavaProxy)
        ));
        spec.rule_id.bzl_file = CanonicalLabel::parse("@@rules_cc+//cc:extensions.bzl").unwrap();
        assert!(verify_java_proxy_spec(&spec).is_err());
        spec = java_proxy_spec();
        spec.rule_id.rule_name = "compatibility_proxy".into();
        assert!(verify_java_proxy_spec(&spec).is_err());
        spec = java_proxy_spec();
        Arc::make_mut(&mut spec.attributes)
            .insert("name".into(), Value::String("compatibility_proxy".into()));
        assert!(files(&transcript(JAVA_PROXY_REPO, spec)).is_err());
        assert!(files(&transcript("other", java_proxy_spec())).is_err());
    }

    #[test]
    fn locked_java_proxy_requires_ordered_executable_files_and_automatic_boundary() {
        for (index, name, len, pin) in [
            (
                0,
                "BUILD.bazel",
                461,
                "5c7df4202f4f77629af32474921ac5648e23b98bd08a83ddd378358ebb6e55a6",
            ),
            (
                1,
                "proxy.bzl",
                1_778,
                "5cf2db41a6d454a9fb4525f28991a1bb42b8ea4483297c7be3cf42630221a78d",
            ),
        ] {
            let mut sha = [0; 32];
            hex::decode_to_slice(pin, &mut sha).unwrap();
            assert_eq!(verify_java_file(index, name, len, || sha), Ok(()));
            assert!(verify_java_file(1 - index, name, len, || sha).is_err());
            assert!(verify_java_file(index, "other", len, || sha).is_err());
            assert!(verify_java_file(index, name, len - 1, || sha).is_err());
            assert!(verify_java_file(index, name, len, || [0; 32]).is_err());
            let mut wrong_mode = file(name, b"");
            if let RepositoryWorkspaceOperation::File { mode, .. } = &mut wrong_mode {
                *mode = 0o644;
            }
            assert!(matches!(
                verify_file(Files::JavaProxy, index, &wrong_mode),
                Err("unexpected_generated_write")
            ));
        }
        let tx = transcript(JAVA_PROXY_REPO, java_proxy_spec());
        let build = file("BUILD.bazel", &[b'x'; 461]);
        let proxy = file("proxy.bzl", &[b'x'; 1_778]);
        assert!(verify_java_proxy(&[b'x'; 1_778]).is_err());
        assert_eq!(
            verify_batch(&batch(&tx, build.clone(), vec![proxy.clone()]), &tx),
            Err("changed_java_proxy_file")
        );
        let one = append(&tx, build);
        assert_eq!(
            verify_realization(&realize(&one), &one),
            Err("incomplete_generated_realization")
        );
        let done = append(&one, proxy);
        assert!(verify_batch(&batch(&done, file("REPO.bazel", b""), vec![]), &done).is_err());
        let missing = materialization(done.realize_for_seal(2).unwrap());
        assert_eq!(
            verify_realization(&missing, &done),
            Err("unexpected_generated_boundary")
        );
        assert_eq!(
            verify_realization(&realize(&done), &done),
            Err("changed_java_proxy_file")
        );
    }

    #[test]
    fn locked_toolchains_requires_ordered_executable_writes() {
        let workspace = br#"workspace(name = "rules_rust++rust+rust_toolchains")"#;
        let mut first = file("WORKSPACE.bazel", workspace);
        assert!(verify_file(Files::Toolchains, 0, &first).is_ok());
        for index in [1, 2] {
            assert!(verify_file(Files::Toolchains, index, &first).is_err());
        }
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut first {
            *mode = 0o644;
        }
        assert!(verify_file(Files::Toolchains, 0, &first).is_err());
        for wrong in [
            file("BUILD.bazel", workspace),
            file("WORKSPACE.bazel", &workspace[1..]),
            file(
                "WORKSPACE.bazel",
                br#"workspace(name = "rules_rust++rust+rust_toolchainx")"#,
            ),
        ] {
            assert!(verify_file(Files::Toolchains, 0, &wrong).is_err());
        }
    }

    #[test]
    fn locked_toolchains_rejects_default_rustfmt_and_wrong_build_bytes() {
        // WP1018 used the default rustfmt nightly 2026-07-16.
        let mut old = [0; 32];
        hex::decode_to_slice(
            "8437353871c6e34d650ff265d31437de104601ec5501c8a308d80c1a398d6998",
            &mut old,
        )
        .unwrap();
        assert!(verify_toolchains_file(1, "BUILD.bazel", 34_099, || old).is_err());
        assert!(verify_toolchains_file(1, "BUILD.bazel", 34_098, || unreachable!()).is_err());
        let wrong = vec![b'x'; 34_099];
        assert!(verify_toolchains_build(&wrong).is_err());
        assert!(verify_file(Files::Toolchains, 1, &file("BUILD.bazel", &wrong)).is_err());
    }

    #[test]
    fn locked_winsdk_requires_the_builtin_rule_without_attributes() {
        let mut spec = winsdk_spec();
        assert_eq!(verify_winsdk_spec(&spec), Ok(()));
        spec.rule_id.bzl_file =
            CanonicalLabel::parse("@@other//tools/res:winsdk_configure.bzl").unwrap();
        assert!(verify_winsdk_spec(&spec).is_err());
        spec = winsdk_spec();
        spec.rule_id.rule_name = "other".into();
        assert!(verify_winsdk_spec(&spec).is_err());
        spec = winsdk_spec();
        Arc::make_mut(&mut spec.attributes)
            .insert("name".into(), Value::String("local_config_winsdk".into()));
        assert!(files(&transcript(WINSDK_REPO, spec)).is_err());
        assert!(files(&transcript(HOST_REPO, winsdk_spec())).is_err());
        assert!(files(&transcript(WINSDK_REPO, host_spec())).is_err());
    }

    #[test]
    fn locked_winsdk_requires_ordered_non_executable_files_and_automatic_boundary() {
        assert_eq!(WINSDK_TOOLCHAINS.len(), 91);
        assert_eq!(
            hex::encode(Sha256::digest(WINSDK_TOOLCHAINS)),
            "400a13e75d466f43bee643ea1253076d1f5b1f5115d67a68192cdbaa8368ca7f"
        );
        let plain = |path: &str, bytes: &[u8]| RepositoryWorkspaceOperation::File {
            path: path.into(),
            body: bytes.to_vec().into(),
            mode: 0o644,
        };
        let tx = transcript(WINSDK_REPO, winsdk_spec());
        let build = plain("BUILD", b"");
        let labels = plain("toolchains.bzl", WINSDK_TOOLCHAINS);
        let pair = batch(&tx, build.clone(), vec![labels.clone()]);
        assert_eq!(verify_batch(&pair, &tx), Ok(2));
        for wrong in [
            plain("BUILD.bazel", b""),
            plain("BUILD", b"\n"),
            file("BUILD", b""),
            labels.clone(),
        ] {
            assert!(verify_batch(&batch(&tx, wrong, vec![]), &tx).is_err());
        }
        let one = append(&tx, build.clone());
        assert!(verify_realization(&realize(&one), &one).is_err());
        let mut altered = WINSDK_TOOLCHAINS.to_vec();
        altered[0] = b' ';
        for wrong in [
            plain("toolchains.bzl", &altered),
            file("toolchains.bzl", WINSDK_TOOLCHAINS),
        ] {
            assert!(verify_batch(&batch(&tx, build.clone(), vec![wrong.clone()]), &tx).is_err());
            let changed = append(&one, wrong);
            assert!(verify_realization(&realize(&changed), &changed).is_err());
        }
        let done = append(&one, labels);
        assert_eq!(verify_realization(&realize(&done), &done), Ok(()));
        let missing = materialization(done.realize_for_seal(2).unwrap());
        assert!(verify_realization(&missing, &done).is_err());
        let marker = plain("REPO.bazel", b"");
        assert!(verify_batch(&batch(&done, marker.clone(), vec![]), &done).is_err());
        let authored = append(&done, marker);
        assert!(verify_realization(&realize(&authored), &authored).is_err());
    }

    #[test]
    fn locked_host_requires_the_declared_rule_and_canonical_repository() {
        let mut spec = host_spec();
        spec.rule_id.bzl_file = CanonicalLabel::parse("@@other//host:extension.bzl").unwrap();
        assert!(verify_host_spec(&spec).is_err());
        spec = host_spec();
        spec.rule_id.rule_name = "other".into();
        assert!(verify_host_spec(&spec).is_err());
        spec = host_spec();
        Arc::make_mut(&mut spec.attributes)
            .insert("name".into(), Value::String("host_platform".into()));
        for tx in [
            transcript(HOST_REPO, spec),
            transcript("other", host_spec()),
        ] {
            let build = file("BUILD.bazel", HOST_BUILD);
            assert!(verify_batch(&batch(&tx, build.clone(), vec![]), &tx).is_err());
            let done = append(
                &append(&tx, build),
                file("constraints.bzl", HOST_CONSTRAINTS),
            );
            assert!(verify_realization(&realize(&done), &done).is_err());
        }
    }

    #[test]
    fn locked_host_checks_both_executable_files_in_order() {
        // Pinned Bazel 9 Linux x86_64 external host repository.
        assert_eq!(
            hex::encode(Sha256::digest(HOST_BUILD)),
            "d2d2d073873fac52400b05a56a0aa20fe817be459a9cc935ff46f5d80a19d9d5"
        );
        assert_eq!(
            hex::encode(Sha256::digest(HOST_CONSTRAINTS)),
            "633645e09527e509d9de5d33b42b85e508c67f42ebbbb50ec8b0b953cb8d4b44"
        );
        let tx = transcript(HOST_REPO, host_spec());
        let build = file("BUILD.bazel", HOST_BUILD);
        let constraints = file("constraints.bzl", HOST_CONSTRAINTS);
        let both = batch(&tx, build.clone(), vec![constraints.clone()]);
        assert_eq!(verify_batch(&both, &tx), Ok(2));
        assert!(verify_batch(&batch(&tx, constraints.clone(), vec![build.clone()]), &tx).is_err());
        assert!(
            verify_batch(
                &batch(&tx, file("BUILD.bazel", &HOST_BUILD[1..]), vec![]),
                &tx
            )
            .is_err()
        );
        let one = append(&tx, build.clone());
        assert_eq!(
            verify_batch(&batch(&one, constraints.clone(), vec![]), &one),
            Ok(1)
        );
        assert!(verify_batch(&both, &one).is_err());
        assert!(verify_realization(&realize(&one), &one).is_err());
        let mut wrong_mode = constraints;
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut wrong_mode {
            *mode = 0o644;
        }
        for wrong in [wrong_mode, file("constraints.bzl", &HOST_CONSTRAINTS[1..])] {
            assert!(verify_batch(&batch(&tx, build.clone(), vec![wrong.clone()]), &tx).is_err());
            let changed = append(&one, wrong);
            assert!(verify_realization(&realize(&changed), &changed).is_err());
        }
    }

    #[test]
    fn locked_host_requires_an_automatic_empty_boundary() {
        let tx = transcript(HOST_REPO, host_spec());
        let one = append(&tx, file("BUILD.bazel", HOST_BUILD));
        let done = append(&one, file("constraints.bzl", HOST_CONSTRAINTS));
        assert_eq!(verify_realization(&realize(&done), &done), Ok(()));
        let missing = materialization(done.realize_for_seal(2).unwrap());
        assert!(verify_realization(&missing, &done).is_err());
        let mut marker = file("REPO.bazel", b"");
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut marker {
            *mode = 0o644;
        }
        assert!(verify_batch(&batch(&done, marker.clone(), vec![]), &done).is_err());
        let authored = append(&done, marker);
        assert_eq!(
            authored.realize_for_seal(3).unwrap().source_identity(),
            done.realize_successful_repository_for_seal(2)
                .unwrap()
                .source_identity()
        );
        assert!(verify_realization(&realize(&authored), &authored).is_err());
    }

    #[test]
    fn locked_hub_checks_whole_file_tail_and_actual_progress() {
        let tx = initial();
        let first = file("defs.bzl", "é".as_bytes());
        let second = file("pkg/BUILD.bazel", b"alias");
        let last = file("WORKSPACE.bazel", TRAILER);
        let all = batch(&tx, first.clone(), vec![second.clone(), last.clone()]);
        assert_eq!(verify_batch(&all, &tx), Ok(3));
        let foreign = RepositoryWorkspaceTranscript::new(tx.reservation().clone(), 0o700).unwrap();
        assert!(verify_batch(&all, &foreign).is_err());
        let mixed = all.try_union(&realize(&tx)).unwrap();
        assert!(verify_batch(&mixed, &tx).is_err());
        assert!(verify_batch(&batch(&tx, file("defs.bzl", &[0xe9]), vec![]), &tx).is_err());
        let mut wrong_mode = second.clone();
        if let RepositoryWorkspaceOperation::File { mode, .. } = &mut wrong_mode {
            *mode = 0o644;
        }
        for tail in [
            vec![wrong_mode],
            vec![last.clone(), second.clone()],
            vec![second.clone(), file("WORKSPACE.bazel", b"wrong")],
        ] {
            assert!(verify_batch(&batch(&tx, first.clone(), tail), &tx).is_err());
        }
        let one = append(&tx, first);
        assert!(verify_batch(&all, &one).is_err());
        assert_eq!(verify_batch(&batch(&one, second, vec![last]), &one), Ok(2));
    }

    #[test]
    fn locked_hub_requires_full_realization_and_canonical_workspace_trailer() {
        let one = append(&initial(), file("defs.bzl", "é".as_bytes()));
        let two = append(&one, file("pkg/BUILD.bazel", b"alias"));
        assert!(verify_realization(&realize(&two), &two).is_err());
        let wrong = append(
            &two,
            file("WORKSPACE.bazel", br#"workspace(name = "slug_crates")"#),
        );
        assert!(verify_realization(&realize(&wrong), &wrong).is_err());
        let done = append(&two, file("WORKSPACE.bazel", TRAILER));
        let need = realize(&done);
        assert_eq!(verify_realization(&need, &done), Ok(()));
        assert!(verify_realization(&need, &wrong).is_err());
        let extra = append(&done, file("stray", b"not in manifest"));
        assert!(verify_realization(&realize(&extra), &extra).is_err());
    }
}
