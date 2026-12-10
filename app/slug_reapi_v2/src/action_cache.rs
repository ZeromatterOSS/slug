/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::Arc;

use crate::cas::GeneratedDirectory;
use crate::cas::GeneratedOutput;
use crate::digest::ReapiDigest;
use crate::output_tree::native_runfiles::RunfilesSymlinkExpectation;
use crate::output_tree::native_runfiles::VerifiedRunfilesTree;

mod artifact_symlink;
pub(crate) use artifact_symlink::VerifiedArtifactSymlink;
pub(crate) use artifact_symlink::valid_worker_path;
pub(crate) use artifact_symlink::validate_artifact_symlink_result;

// Verification excludes node properties. Equality is the exact path and target
// of the retained modern wire record.
impl Eq for VerifiedArtifactSymlink {}

#[derive(Debug, Clone, Eq, PartialEq)]
pub(crate) struct ArtifactSymlinkExpectation {
    path: String,
    target: String,
}

impl ArtifactSymlinkExpectation {
    pub(crate) fn new(path: String, target: String) -> Self {
        Self { path, target }
    }

    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    pub(crate) fn target(&self) -> &str {
        &self.target
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Default)]
pub struct ActionResult {
    output_files: Vec<GeneratedOutput>,
    output_directories: Vec<GeneratedDirectory>,
    artifact_symlink: Option<Box<VerifiedArtifactSymlink>>,
    native_symlink_tree: Option<Box<CheckedRunfilesSymlinkTree>>,
    stdout_digest: Option<ReapiDigest>,
    stderr_digest: Option<ReapiDigest>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
struct CheckedRunfilesSymlinkTree {
    tree: VerifiedRunfilesTree,
    expected: Option<Arc<RunfilesSymlinkExpectation>>,
}

impl ActionResult {
    pub fn new(output_files: Vec<GeneratedOutput>) -> Self {
        Self {
            output_files,
            output_directories: Vec::new(),
            artifact_symlink: None,
            native_symlink_tree: None,
            stdout_digest: None,
            stderr_digest: None,
        }
    }

    pub fn with_output_directories(mut self, directories: Vec<GeneratedDirectory>) -> Self {
        self.output_directories = directories;
        self
    }

    pub fn output_directories(&self) -> &[GeneratedDirectory] {
        &self.output_directories
    }

    pub(crate) fn with_artifact_symlink(mut self, link: VerifiedArtifactSymlink) -> Self {
        self.artifact_symlink = Some(Box::new(link));
        self
    }

    pub(crate) fn artifact_symlink(&self) -> Option<&VerifiedArtifactSymlink> {
        self.artifact_symlink.as_deref()
    }

    pub(crate) fn with_native_symlink_tree(
        mut self,
        tree: VerifiedRunfilesTree,
        expected: Arc<RunfilesSymlinkExpectation>,
    ) -> Self {
        self.native_symlink_tree = Some(Box::new(CheckedRunfilesSymlinkTree {
            tree,
            expected: Some(expected),
        }));
        self
    }

    pub(crate) fn native_symlink_tree(&self) -> Option<&VerifiedRunfilesTree> {
        self.native_symlink_tree
            .as_deref()
            .map(|checked| &checked.tree)
    }

    pub(crate) fn has_native_symlink_layout(
        &self,
        expected: &Arc<RunfilesSymlinkExpectation>,
    ) -> bool {
        self.native_symlink_tree
            .as_deref()
            .and_then(|checked| checked.expected.as_ref())
            == Some(expected)
    }

    pub(crate) fn retire_native_symlink_layout(&mut self) {
        if let Some(checked) = self.native_symlink_tree.as_mut() {
            checked.expected = None;
        }
    }

    pub fn with_stdout_digest(mut self, digest: ReapiDigest) -> Self {
        self.stdout_digest = Some(digest);
        self
    }

    pub fn with_stderr_digest(mut self, digest: ReapiDigest) -> Self {
        self.stderr_digest = Some(digest);
        self
    }

    pub fn output_files(&self) -> &[GeneratedOutput] {
        &self.output_files
    }

    pub fn stdout_digest(&self) -> Option<&ReapiDigest> {
        self.stdout_digest.as_ref()
    }

    pub fn stderr_digest(&self) -> Option<&ReapiDigest> {
        self.stderr_digest.as_ref()
    }

    pub fn validate_local_outputs(&self, available: &[GeneratedOutput]) -> ActionCacheStatus {
        let available = available
            .iter()
            .map(|output| (output.path().to_owned(), output.digest().clone()))
            .collect::<BTreeMap<_, _>>();
        let mut missing_paths = self
            .output_files
            .iter()
            .filter(|expected| available.get(expected.path()) != Some(expected.digest()))
            .map(|expected| expected.path().to_owned())
            .collect::<Vec<_>>();
        // A files-only local inventory cannot prove directory or link topology.
        missing_paths.extend(
            self.output_directories
                .iter()
                .map(|directory| directory.path().to_owned()),
        );
        if let Some(link) = self.artifact_symlink() {
            missing_paths.push(link.path().to_owned());
        }
        if missing_paths.is_empty() {
            ActionCacheStatus::Hit
        } else {
            ActionCacheStatus::StaleLocal { missing_paths }
        }
    }

    pub fn validate_remote_cas(&self, available_digests: &[ReapiDigest]) -> ActionCacheStatus {
        let available_digests = available_digests.iter().cloned().collect::<BTreeSet<_>>();
        let missing_digests = self
            .output_files
            .iter()
            .map(GeneratedOutput::digest)
            .chain(self.output_directories.iter().flat_map(|directory| {
                std::iter::once(directory.tree_digest())
                    .chain(directory.files().iter().map(GeneratedOutput::digest))
            }))
            .filter(|digest| !available_digests.contains(*digest))
            .cloned()
            .collect::<Vec<_>>();
        if missing_digests.is_empty() {
            ActionCacheStatus::Hit
        } else {
            ActionCacheStatus::OrphanedRemote { missing_digests }
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ActionCacheEntry {
    action_digest: ReapiDigest,
    result: ActionResult,
}

impl ActionCacheEntry {
    pub fn new(action_digest: ReapiDigest, result: ActionResult) -> Self {
        Self {
            action_digest,
            result,
        }
    }

    pub fn action_digest(&self) -> &ReapiDigest {
        &self.action_digest
    }

    pub fn result(&self) -> &ActionResult {
        &self.result
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ActionCacheStatus {
    Hit,
    Miss,
    StaleLocal { missing_paths: Vec<String> },
    OrphanedRemote { missing_digests: Vec<ReapiDigest> },
}

#[derive(Debug, Clone, Eq, PartialEq, Default)]
pub struct ActionCacheTable {
    entries: BTreeMap<ReapiDigest, ActionResult>,
}

impl ActionCacheTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, action_digest: ReapiDigest, result: ActionResult) {
        self.entries.insert(action_digest, result);
    }

    pub fn lookup(&self, action_digest: &ReapiDigest) -> Option<ActionCacheEntry> {
        self.entries
            .get(action_digest)
            .cloned()
            .map(|result| ActionCacheEntry::new(action_digest.clone(), result))
    }

    pub fn status_for(&self, action_digest: &ReapiDigest) -> ActionCacheStatus {
        if self.entries.contains_key(action_digest) {
            ActionCacheStatus::Hit
        } else {
            ActionCacheStatus::Miss
        }
    }
}
