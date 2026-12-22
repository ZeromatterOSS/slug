//! apple_support 1.24.2 crosstool/setup_internal.bzl:10–39. The enabled
//! registration rule copies the external Label verbatim into one File.
use slug_bzlmod_v2::RepositorySourceSnapshotKind;
use slug_bzlmod_v2::RepositorySourceSnapshotNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;

use super::*;

pub(in crate::runtime::dice) const APPLE_REPO: &str =
    "apple_support++apple_cc_configure_extension+local_config_apple_cc_toolchains";
pub(in crate::runtime::dice) const APPLE_SOURCE: &str = "crosstool/BUILD.toolchains";
const MODULE: (&str, &str) = ("apple_support", "1.24.2");

const LEN: usize = 734;
const SHA: [u8; 32] = [
    0xd6, 0x34, 0xb8, 0x4b, 0x94, 0x48, 0xec, 0x60, 0xb6, 0x0d, 0xf1, 0xce, 0xce, 0x51, 0x07, 0xdc,
    0x48, 0x8b, 0xe4, 0x80, 0x0f, 0xd6, 0x13, 0x3c, 0x68, 0x58, 0x49, 0x6d, 0x76, 0x5a, 0xcf, 0x2e,
];

pub(in crate::runtime::dice) fn verify_apple_spec(spec: &RepoSpec) -> Check<()> {
    if spec.rule_id.bzl_file
        != CanonicalLabel::parse("@@apple_support+//crosstool:setup_internal.bzl").unwrap()
        || spec.rule_id.rule_name != "apple_cc_autoconf_toolchains"
        || !spec.attributes.is_empty()
    {
        return Err("invalid_apple_toolchains_spec");
    }
    Ok(())
}

pub(in crate::runtime::dice) fn verify_apple_build(bytes: &[u8]) -> Check<()> {
    verify_file(0, "BUILD", bytes.len(), || Sha256::digest(bytes).into())
}

pub(super) fn verify_file(
    index: usize,
    path: &str,
    len: usize,
    digest: impl FnOnce() -> [u8; 32],
) -> Check<()> {
    if index != 0 || path != "BUILD" || len != LEN || digest() != SHA {
        return Err("unexpected_apple_file");
    }
    Ok(())
}

fn matches_source(node: Option<&RepositorySourceSnapshotNode>) -> bool {
    let Some(RepositorySourceSnapshotNode::File(digest)) = node else {
        return false;
    };
    digest.size_bytes() == LEN as u64 && *digest.sha256() == SHA
}

// read(Label(...)) registers the external source on the subsequent File.
// The command binds this declaration to the live epoch and FileBytes key.
pub(super) fn verify_declaration(demand: &RepositoryWorkspaceOperationDemand) -> Check<()> {
    let [state] = demand.declared_sources() else {
        return Err("expected_one_apple_source");
    };
    let request = state.reservation().request();
    if !demand.file_tail().is_empty()
        || request.repository().as_str() != "apple_support+"
        || request.kind() != RepositorySourceSnapshotKind::Immutable
        || request.selected_identity() != Some(MODULE)
        || request.module_metadata() != Some(MODULE)
        || !matches_source(state.entry(APPLE_SOURCE).map(|entry| entry.node()))
    {
        return Err("foreign_apple_source");
    }
    Ok(())
}

#[test]
fn locked_apple_source_requires_the_regular_build_toolchains_leaf() {
    use RepositorySourceSnapshotNode::Directory;
    use RepositorySourceSnapshotNode::File;
    use RepositorySourceSnapshotNode::Link;
    use slug_workspace_v2::FileContentDigest;

    let mut sha = [0; 32];
    hex::decode_to_slice(
        "d634b84b9448ec60b60df1cece5107dc488be4800fd6133c6858496d765acf2e",
        &mut sha,
    )
    .unwrap();
    let leaf = |sha, len| File(FileContentDigest::new(sha, len).unwrap());
    assert!(matches_source(Some(&leaf(sha, 734))));
    assert_eq!(verify_file(0, "BUILD", 734, || sha), Ok(()));
    assert!(verify_file(1, "BUILD", 734, || sha).is_err());
    assert!(verify_file(0, "BUILD.bazel", 734, || sha).is_err());
    assert!(verify_file(0, "BUILD", 733, || sha).is_err());
    assert!(verify_file(0, "BUILD", 734, || [0; 32]).is_err());
    assert!(!matches_source(Some(&leaf(sha, 733))));
    assert!(!matches_source(Some(&leaf([0; 32], 734))));
    assert!(!matches_source(Some(&Link(APPLE_SOURCE.into()))));
    assert!(!matches_source(Some(&Directory)));
    assert!(!matches_source(None));
}
