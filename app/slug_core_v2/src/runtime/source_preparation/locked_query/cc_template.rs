//! rules_cc 0.2.17 cc/private/toolchain/cc_configure.bzl:24–58. Only
//! the enabled Linux x86_64 branch at ordinal zero emits this Template.
use std::path::Path;

use slug_bzlmod_v2::RepositorySourceSnapshotKind;
use slug_bzlmod_v2::RepositorySourceSnapshotNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
use slug_workspace_v2::PathObservationNamespace;

use super::*;

pub(in crate::runtime::dice) const CC_REPO: &str =
    "rules_cc++cc_configure_extension+local_config_cc_toolchains";
pub(in crate::runtime::dice) const CC_TEMPLATE: &str = "cc/private/toolchain/BUILD.toolchains.tpl";
const MODULE: (&str, &str) = ("rules_cc", "0.2.17");

struct Pin {
    len: usize,
    sha: [u8; 32],
}

const SOURCE: Pin = Pin {
    len: 651,
    sha: [
        0x81, 0x82, 0x64, 0x34, 0x41, 0x8d, 0x3d, 0xd4, 0x39, 0x91, 0xd3, 0xa7, 0x3f, 0xec, 0x18,
        0x2b, 0x18, 0x2a, 0x48, 0x43, 0x72, 0x99, 0x4b, 0xef, 0xb4, 0x77, 0xeb, 0xb3, 0x50, 0x5e,
        0xa5, 0x9c,
    ],
};
const BUILD: Pin = Pin {
    len: 641,
    sha: [
        0xd5, 0x75, 0x8b, 0x82, 0xb9, 0x35, 0x6a, 0xe3, 0xc8, 0x51, 0x60, 0x67, 0xd8, 0xfb, 0xd8,
        0xa7, 0x39, 0xeb, 0x93, 0x6f, 0xc2, 0xaf, 0x37, 0x23, 0x9c, 0x9b, 0x83, 0x48, 0xa3, 0xc3,
        0x14, 0x43,
    ],
};

impl Pin {
    fn matches(&self, len: usize, digest: impl FnOnce() -> [u8; 32]) -> bool {
        len == self.len && digest() == self.sha
    }

    fn body(&self, body: &RepositoryWorkspaceBody) -> bool {
        self.matches(body.len(), || {
            let mut hash = Sha256::new();
            body.for_each_chunk(&mut |chunk| hash.update(chunk));
            hash.finalize().into()
        })
    }
}

pub(in crate::runtime::dice) fn verify_cc_source(bytes: &[u8]) -> Check<()> {
    SOURCE
        .matches(bytes.len(), || Sha256::digest(bytes).into())
        .then_some(())
        .ok_or("changed_cc_template")
}

pub(in crate::runtime::dice) fn verify_cc_build(bytes: &[u8]) -> Check<()> {
    BUILD
        .matches(bytes.len(), || Sha256::digest(bytes).into())
        .then_some(())
        .ok_or("changed_cc_build")
}

pub(in crate::runtime::dice) fn verify_cc_spec(spec: &RepoSpec) -> Check<()> {
    if spec.rule_id.bzl_file
        != CanonicalLabel::parse("@@rules_cc+//cc/private/toolchain:cc_configure.bzl").unwrap()
        || spec.rule_id.rule_name != "cc_autoconf_toolchains"
        || !spec.attributes.is_empty()
    {
        return Err("invalid_cc_toolchains_spec");
    }
    Ok(())
}

// The command authenticates the live snapshot and its FileBytes observation.
// Bind that same declaration to the operation before admitting any write.
pub(super) fn verify_declaration(demand: &RepositoryWorkspaceOperationDemand) -> Check<()> {
    let [state] = demand.declared_sources() else {
        return Err("expected_one_cc_source");
    };
    let RepositoryWorkspaceOperation::Template { source, .. } = demand.request().operation() else {
        return Err("expected_cc_template");
    };
    let reservation = state.reservation();
    let request = reservation.request();
    if !demand.file_tail().is_empty()
        || request.repository().as_str() != "rules_cc+"
        || request.kind() != RepositorySourceSnapshotKind::Immutable
        || request.selected_identity() != Some(MODULE)
        || request.module_metadata() != Some(MODULE)
        || source.namespace() != PathObservationNamespace::Materialization(reservation.instance())
        || source
            .path()
            .as_path()
            .strip_prefix(reservation.display_root().as_path())
            .ok()
            != Some(Path::new(CC_TEMPLATE))
        || !matches!(state.entry(CC_TEMPLATE).map(|entry| entry.node()),
            Some(RepositorySourceSnapshotNode::File(digest))
                if digest.size_bytes() == SOURCE.len as u64 && *digest.sha256() == SOURCE.sha)
    {
        return Err("foreign_cc_template_source");
    }
    Ok(())
}

pub(super) fn verify(
    index: usize,
    operation: &RepositoryWorkspaceOperation,
) -> Check<(&str, &RepositoryWorkspaceBody)> {
    let RepositoryWorkspaceOperation::Template {
        path,
        body,
        mode: 0o755,
        source,
        source_body,
        substitutions,
    } = operation
    else {
        return Err("expected_cc_template");
    };
    if index != 0
        || path.as_str() != "BUILD"
        || !matches!(
            source.namespace(),
            PathObservationNamespace::Materialization(_)
        )
        || !source.path().as_path().ends_with(CC_TEMPLATE)
        || substitutions.len() != 1
        || substitutions.get("%{name}").map(|s| s.as_str()) != Some("k8")
        || !SOURCE.body(source_body)
        || !BUILD.body(body)
    {
        return Err("unexpected_cc_template");
    }
    Ok((path.as_str(), body))
}
