//! Exact output-tree evidence for a prepared physical runfiles layout.

use super::*;
use crate::action_cache::valid_worker_path;

const MAX_PATH_BYTES: usize = 4095;
const MAX_PATH_COMPONENTS: usize = 256;
const SUPPORT_ROOT: &str = "__slug_native_support__";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ExpectedRunfilesNode {
    Directory,
    EmptyFile,
    Symlink(String),
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct RunfilesSymlinkExpectation {
    pub(crate) root: String,
    pub(crate) nodes: BTreeMap<String, ExpectedRunfilesNode>,
}

/// A verified description. It does not provide filesystem or CAS authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedRunfilesTree {
    pub(crate) tree_digest: ReapiDigest,
    pub(crate) root_digest: ReapiDigest,
}

pub(crate) async fn fetch_native_runfiles_tree(
    cache: &CacheClient,
    output: &proto::OutputDirectory,
    expected_root: &str,
    expected: &BTreeMap<String, ExpectedRunfilesNode>,
) -> Result<VerifiedRunfilesTree, RemoteExecutionError> {
    let digest = output
        .tree_digest
        .as_ref()
        .ok_or_else(|| invalid("output directory requires Tree digest"))?;
    let digest = tree_node_digest(digest, TreeKind::NativeRunfiles)?;
    Budget::default().tree(digest.size_bytes())?;
    let bytes = read_tree_bytes(cache, &digest).await?;
    let tree = verify_native_runfiles_tree(output, &bytes, expected_root, expected)?;
    if expected
        .values()
        .any(|node| *node == ExpectedRunfilesNode::EmptyFile)
    {
        cache
            .read_blob_verified(&ReapiDigest::of_bytes(b""), |_| Ok(()))
            .await
            .map_err(cache_error)?;
    }
    Ok(tree)
}

/// Checks one exact output directory against the complete retained layout.
/// Keys are relative to the implicit directory root, which has no layout row.
pub(crate) fn verify_native_runfiles_tree(
    output: &proto::OutputDirectory,
    tree_bytes: &[u8],
    expected_root: &str,
    expected: &BTreeMap<String, ExpectedRunfilesNode>,
) -> Result<VerifiedRunfilesTree, RemoteExecutionError> {
    verify(
        output,
        tree_bytes,
        expected_root,
        expected,
        &mut Budget::default(),
    )
}

fn verify(
    output: &proto::OutputDirectory,
    tree_bytes: &[u8],
    expected_root: &str,
    expected: &BTreeMap<String, ExpectedRunfilesNode>,
    budget: &mut Budget,
) -> Result<VerifiedRunfilesTree, RemoteExecutionError> {
    if output.path != expected_root || !valid_output_root(expected_root) {
        return Err(invalid(
            "native runfiles Tree output differs from its prepared root",
        ));
    }
    if expected.len() >= budget.entries {
        return Err(invalid("output Tree entry resource limit"));
    }
    let digest = tree_node_digest(
        output
            .tree_digest
            .as_ref()
            .ok_or_else(|| invalid("output directory requires Tree digest"))?,
        TreeKind::NativeRunfiles,
    )?;
    budget.tree(digest.size_bytes())?;
    if tree_bytes.len() as u64 != digest.size_bytes() {
        return Err(invalid(
            "native runfiles Tree length does not match its digest",
        ));
    }
    let tree = decode_layout(
        output,
        &digest,
        tree_bytes,
        budget,
        TreeKind::NativeRunfiles,
    )?;
    let empty = ReapiDigest::of_bytes(b"");
    let mut matched = 0;
    tree.visit(expected_root, budget, |path, node| {
        if path.is_empty() {
            return Ok(());
        }
        if !valid_entry_path(expected_root, &path) {
            return Err(invalid("invalid native runfiles Tree entry path"));
        }
        let expected_node = expected
            .get(path.as_str())
            .ok_or_else(|| invalid("native runfiles Tree has an unexpected entry"))?;
        match (node, expected_node) {
            (TreeNode::Directory, ExpectedRunfilesNode::Directory) => {}
            (TreeNode::File(file), ExpectedRunfilesNode::EmptyFile)
                if !file.is_executable
                    && digest_from_proto(file.digest.as_ref().unwrap())? == empty => {}
            (TreeNode::Symlink(link), ExpectedRunfilesNode::Symlink(target))
                if &link.target == target =>
            {
                check_worker_target(expected_root, &path, target)?;
            }
            _ => {
                return Err(invalid(
                    "native runfiles Tree entry differs from its prepared kind or content",
                ));
            }
        }
        // Every expanded path is unique because each Directory verifies its
        // complete immediate namespace, including links across node kinds.
        matched += 1;
        Ok(())
    })?;
    if matched != expected.len() {
        return Err(invalid("native runfiles Tree lacks a prepared entry"));
    }
    Ok(VerifiedRunfilesTree {
        tree_digest: digest,
        root_digest: tree.root_digest,
    })
}

fn valid_output_root(root: &str) -> bool {
    valid_worker_path(root) && root.split('/').next() != Some(SUPPORT_ROOT)
}

fn valid_entry_path(root: &str, path: &str) -> bool {
    valid_worker_path(path)
        && root.len() + 1 + path.len() <= MAX_PATH_BYTES
        && root.split('/').count() + path.split('/').count() <= MAX_PATH_COMPONENTS
}

/// Recipe preflight for the same confined, disjoint relative spelling used by
/// the wire validator. `path` is relative to the declared output root.
pub(crate) fn validate_worker_target(
    root: &str,
    path: &str,
    target: &str,
) -> Result<(), RemoteExecutionError> {
    if !valid_output_root(root) || !valid_entry_path(root, path) {
        return Err(invalid("invalid native runfiles Tree entry path"));
    }
    check_worker_target(root, path, target)
}

fn check_worker_target(root: &str, path: &str, target: &str) -> Result<(), RemoteExecutionError> {
    let refusal = || invalid("invalid confined relative native runfiles target");
    if target.len() > MAX_PATH_BYTES {
        return Err(refusal());
    }
    let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
    let parents = root
        .split('/')
        .chain(parent.split('/').filter(|part| !part.is_empty()));
    let ascents = target.split('/').take_while(|part| *part == "..").count();
    let common = parents
        .clone()
        .count()
        .checked_sub(ascents)
        .ok_or_else(refusal)?;
    let suffix = target
        .get(ascents * 3..)
        .filter(|tail| valid_worker_path(tail))
        .ok_or_else(refusal)?;
    if ascents + suffix.split('/').count() > MAX_PATH_COMPONENTS
        || (ascents != 0 && parents.clone().nth(common) == suffix.split('/').next())
    {
        return Err(refusal());
    }
    let resolved = parents.take(common).chain(suffix.split('/'));
    let (bytes, count) = resolved.clone().fold((0, 0), |(bytes, count), part| {
        (bytes + part.len() + usize::from(count != 0), count + 1)
    });
    if bytes > MAX_PATH_BYTES || count > MAX_PATH_COMPONENTS {
        return Err(refusal());
    }

    if resolved.clone().next() == Some(SUPPORT_ROOT) {
        return Err(invalid(
            "native runfiles target enters the reserved worker namespace",
        ));
    }
    // Either matching prefix would link into the produced tree or to one of
    // its ancestors. The confined worker only links to disjoint backing paths.
    if root
        .split('/')
        .zip(resolved)
        .all(|(root, target)| root == target)
    {
        return Err(invalid("native runfiles target overlaps the produced tree"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "native_runfiles_tests.rs"]
mod tests;
