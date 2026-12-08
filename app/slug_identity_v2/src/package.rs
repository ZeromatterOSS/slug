/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::borrow::Borrow;
use std::cmp::Ordering;
use std::fmt;
use std::hash::Hash;
use std::hash::Hasher;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::Mutex;

use allocative::Allocative;
use starlark_map::StarlarkHashValue;
use starlark_map::small_set::SmallSet;

use crate::repo::CanonicalRepoName;
use crate::shared_text::SharedText;

#[derive(Clone, Allocative)]
pub struct PackagePath(Option<SharedText>);

#[derive(Clone, Allocative)]
pub struct TargetName(TargetNameStorage);

#[derive(Clone, Allocative)]
enum TargetNameStorage {
    Plain(SharedText),
    Scoped(SharedText<SourceTargetOrdinal>),
}

#[derive(Allocative)]
struct SourceTargetOrdinal {
    scope: Arc<()>,
    ordinal: u32,
}

/// Canonical source name storage for one workspace's DICE lifetime.
pub struct SourceTargetNames {
    scope: Arc<()>,
    state: Mutex<SourceTargetNameState>,
    name_limit: usize,
    byte_limit: usize,
}

#[derive(Default)]
struct SourceTargetNameState {
    names: SmallSet<TargetName>,
    bytes: usize,
    ordinals: SourceTargetOrdinals,
}

const SOURCE_PACKAGE_LANES: usize = 64;
const SOURCE_NAME_WORD_BITS: u32 = u64::BITS;

struct SourceTargetOrdinals {
    next_word: u32,
    // Zero means the lane has no open word. Only a fresh word can issue slot zero.
    next_in_lane: [u32; SOURCE_PACKAGE_LANES],
}

impl Default for SourceTargetOrdinals {
    fn default() -> Self {
        Self {
            next_word: 0,
            next_in_lane: [0; SOURCE_PACKAGE_LANES],
        }
    }
}

impl SourceTargetOrdinals {
    fn allocate(&mut self, mut lane: usize) -> Option<u32> {
        let mut slot = self.next_in_lane[lane];
        if slot == 0 {
            if let Some(first) = self.next_word.checked_mul(SOURCE_NAME_WORD_BITS) {
                self.next_word += 1;
                slot = first;
            } else {
                // Once the ordinal space is committed to words, use any
                // remaining slots before exhausting it.
                lane = self.next_in_lane.iter().position(|&next| next != 0)?;
                slot = self.next_in_lane[lane];
            }
        }
        self.next_in_lane[lane] = if slot % SOURCE_NAME_WORD_BITS == SOURCE_NAME_WORD_BITS - 1 {
            0
        } else {
            slot + 1
        };
        Some(slot)
    }
}

impl SourceTargetNames {
    pub fn new(name_limit: usize, byte_limit: usize) -> Self {
        Self {
            scope: Arc::new(()),
            state: Mutex::default(),
            name_limit: name_limit.min(u32::MAX as usize),
            byte_limit,
        }
    }

    pub fn share(&self, name: &TargetName) -> Option<TargetName> {
        self.share_for(name, None)
    }

    /// Share text across packages and group newly admitted names by package.
    pub fn share_in_package(
        &self,
        name: &TargetName,
        package: &PackageIdentifier,
    ) -> Option<TargetName> {
        self.share_for(name, Some(package))
    }

    fn share_for(
        &self,
        name: &TargetName,
        package: Option<&PackageIdentifier>,
    ) -> Option<TargetName> {
        let mut state = self.state.lock().expect("source target names");
        let text = name.as_str();
        if let Some(found) = state.names.get(text) {
            return Some(found.clone());
        }
        let storage = SharedText::<SourceTargetOrdinal>::allocation_bytes(text.len());
        // Include both the dense entry and hash table with room for growth.
        let bytes = state
            .bytes
            .checked_add(storage + 4 * (size_of::<TargetName>() + size_of::<usize>()))?;
        if state.names.len() >= self.name_limit || bytes > self.byte_limit {
            return None;
        }
        let lane = package.map_or(0, |package| {
            StarlarkHashValue::new(package).get() as usize % SOURCE_PACKAGE_LANES
        });
        let ordinal = SourceTargetOrdinal {
            scope: self.scope.clone(),
            ordinal: state.ordinals.allocate(lane)?,
        };
        let shared = TargetName(TargetNameStorage::Scoped(SharedText::new(ordinal, text)));
        state.names.insert_unique_unchecked(shared.clone());
        state.bytes = bytes;
        Some(shared)
    }
}

#[cfg(test)]
#[test]
fn source_name_ordinals_preserve_word_locality_and_admit_the_final_slots() {
    let mut ordinals = SourceTargetOrdinals::default();
    for offset in 0..SOURCE_NAME_WORD_BITS {
        assert_eq!(ordinals.allocate(0), Some(offset));
        assert_eq!(ordinals.allocate(1), Some(SOURCE_NAME_WORD_BITS + offset));
    }
    ordinals.next_word = u32::MAX / SOURCE_NAME_WORD_BITS;
    let last_word = u32::MAX - (SOURCE_NAME_WORD_BITS - 1);
    assert_eq!(ordinals.allocate(0), Some(last_word));
    for slot in last_word + 1..=u32::MAX {
        assert_eq!(ordinals.allocate(1), Some(slot));
    }
    assert_eq!(ordinals.allocate(0), None);
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Allocative)]
pub struct PackageIdentifier {
    repo: CanonicalRepoName,
    package: PackagePath,
}

impl PackagePath {
    pub fn root() -> Self {
        Self(None)
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        if value.is_empty() {
            return Ok(Self::root());
        }
        if value.starts_with('/') || value.ends_with('/') || value.contains("//") {
            return Err(format!("invalid package path: {value}"));
        }
        for segment in value.split('/') {
            if matches!(segment, "." | "..") {
                return Err(format!(
                    "invalid package path segment {segment:?} in {value}"
                ));
            }
        }
        Ok(Self::from_validated(value))
    }

    fn from_validated(value: &str) -> Self {
        Self(Some(SharedText::new((), value)))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_ref().map_or("", SharedText::as_str)
    }

    /// Retained allocation capacity; semantic identity uses the string contents.
    pub fn retained_capacity_bytes(&self) -> usize {
        self.0
            .as_ref()
            .map_or(0, SharedText::retained_capacity_bytes)
    }

    /// Address of the shared text while the owning path remains live.
    pub fn storage_identity(&self) -> Option<usize> {
        self.0.as_ref().map(|text| text.as_str().as_ptr() as usize)
    }

    pub fn default_target_name(&self) -> Result<TargetName, String> {
        let Some(name) = self
            .as_str()
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
        else {
            return Err("root package labels require an explicit target name".to_owned());
        };
        TargetName::parse(name)
    }
}

impl fmt::Debug for PackagePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PackagePath").field(&self.as_str()).finish()
    }
}

impl Hash for PackagePath {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PartialEq for PackagePath {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for PackagePath {}

impl PartialOrd for PackagePath {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PackagePath {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl TargetName {
    pub fn parse(value: &str) -> Result<Self, String> {
        if value.is_empty() {
            return Err("empty target name".to_owned());
        }
        if value.starts_with('/') {
            return Err("target names may not start with '/'".to_owned());
        }
        if value == ".." || value.starts_with("../") {
            return Err("target names may not contain up-level references '..'".to_owned());
        }
        if value == "." {
            return Ok(Self(TargetNameStorage::Plain(SharedText::new((), value))));
        }
        if value.starts_with("./") {
            return Err("target names may not contain '.' as a path segment".to_owned());
        }
        if value.ends_with('\r') {
            return Err(
                "target names may not end with carriage returns (perhaps the input source is CRLF-terminated)"
                    .to_owned(),
            );
        }

        for (index, character) in value.char_indices() {
            match character {
                '.' => {}
                '/' => {
                    let suffix = &value[index..];
                    if suffix.starts_with("/../") {
                        return Err(
                            "target names may not contain up-level references '..'".to_owned()
                        );
                    }
                    if suffix.starts_with("/./") {
                        return Err("target names may not contain '.' as a path segment".to_owned());
                    }
                    if suffix.starts_with("//") {
                        return Err("target names may not contain '//' path separators".to_owned());
                    }
                }
                '\0'..='\u{1f}' | '\u{7f}' => {
                    return Err(format!(
                        "target names may not contain non-printable characters: '\\x{:02X}'",
                        character as u32
                    ));
                }
                ':' | '\\' => {
                    return Err(format!("target names may not contain '{character}'"));
                }
                _ => {}
            }
        }

        if value.ends_with("/..") {
            return Err("target names may not contain up-level references '..'".to_owned());
        }
        if value.ends_with('/') {
            return Err("target names may not end with '/'".to_owned());
        }

        let text = value.strip_suffix("/.").unwrap_or(value);
        Ok(Self(TargetNameStorage::Plain(SharedText::new((), text))))
    }

    pub fn as_str(&self) -> &str {
        match &self.0 {
            TargetNameStorage::Plain(name) => name.as_str(),
            TargetNameStorage::Scoped(name) => name.as_str(),
        }
    }

    /// Retained allocation capacity; semantic identity uses the string contents.
    pub fn retained_capacity_bytes(&self) -> usize {
        match &self.0 {
            TargetNameStorage::Plain(name) => name.retained_capacity_bytes(),
            TargetNameStorage::Scoped(name) => name.retained_capacity_bytes(),
        }
    }

    /// Identifies an exact text allocation while the owning name is retained.
    pub fn source_name_slot(&self) -> Option<(usize, u32)> {
        let TargetNameStorage::Scoped(name) = &self.0 else {
            return None;
        };
        let ordinal = name.header();
        Some((Arc::as_ptr(&ordinal.scope) as usize, ordinal.ordinal))
    }
}

impl fmt::Debug for TargetName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TargetName").field(&self.as_str()).finish()
    }
}

impl Borrow<str> for TargetName {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq for TargetName {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}
impl Eq for TargetName {}

impl PartialOrd for TargetName {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TargetName {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl Hash for TargetName {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl PackageIdentifier {
    pub fn new(repo: CanonicalRepoName, package: PackagePath) -> Self {
        Self { repo, package }
    }

    /// Parses Bazel's package-identifier spelling without repository mapping.
    ///
    /// This matches `PackageIdentifier.parse`: unqualified and explicit-main
    /// spellings identify the main repository, while both one- and two-`@`
    /// nonmain spellings use the literal repository name.
    pub fn parse_bazel_package_identifier(value: &str) -> Result<Self, String> {
        if value.contains(':') {
            return Err(format!(
                "invalid package identifier {value:?}: contains ':'"
            ));
        }

        let (repo, package) = if let Some(rest) = value.strip_prefix("@@") {
            parse_repository_package(value, rest)?
        } else if let Some(rest) = value.strip_prefix('@') {
            parse_repository_package(value, rest)?
        } else if let Some(package) = value.strip_prefix("//") {
            (CanonicalRepoName::root(), package)
        } else {
            (CanonicalRepoName::root(), value)
        };
        let package = package
            .strip_suffix("/...")
            .or_else(|| (package == "...").then_some(""))
            .unwrap_or(package);
        Ok(Self::new(repo, parse_bazel_package_path(package)?))
    }

    pub fn repo(&self) -> &CanonicalRepoName {
        &self.repo
    }

    pub(crate) fn share_repository_backing(&mut self, repository: &CanonicalRepoName) {
        if self.repo == *repository {
            self.repo = repository.clone();
        }
    }

    pub fn package(&self) -> &PackagePath {
        &self.package
    }
}

fn parse_repository_package<'a>(
    original: &str,
    rest: &'a str,
) -> Result<(CanonicalRepoName, &'a str), String> {
    let Some((repo, package)) = rest.split_once("//") else {
        return Err(format!(
            "invalid package identifier {original:?}: repository spelling must contain //"
        ));
    };
    let repo = if repo.is_empty() {
        CanonicalRepoName::root()
    } else {
        CanonicalRepoName::new_for_bazel_package_identifier(repo)?
    };
    Ok((repo, package))
}

fn parse_bazel_package_path(value: &str) -> Result<PackagePath, String> {
    if value.is_empty() {
        return Ok(PackagePath::root());
    }
    if value.starts_with('/') {
        return Err("package names may not start with '/'".to_owned());
    }
    if !value
        .bytes()
        .all(|byte| (b' '..=b'~').contains(&byte) && !matches!(byte, b':' | b'\\'))
    {
        return Err(
            "package names may contain only printable ASCII except ':' and '\\'".to_owned(),
        );
    }
    if value.ends_with('/') {
        return Err("package names may not end with '/'".to_owned());
    }
    if value.contains("//") {
        return Err("package names may not contain '//' path separators".to_owned());
    }
    if value
        .split('/')
        .any(|component| component.bytes().all(|byte| byte == b'.'))
    {
        return Err("package name component contains only '.' characters".to_owned());
    }
    Ok(PackagePath::from_validated(value))
}

impl fmt::Display for PackagePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Display for TargetName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Display for PackageIdentifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}//{}", self.repo, self.package)
    }
}

#[test]
fn package_paths_share_clones_and_order_by_text() {
    let first = PackagePath::parse("módulo/β").unwrap();
    let same_text = PackagePath::parse("módulo/β").unwrap();
    let cloned = first.clone();
    assert_eq!(first, same_text);
    assert_eq!(first.storage_identity(), cloned.storage_identity());
    assert_ne!(first.storage_identity(), same_text.storage_identity());
    assert_eq!(cloned.as_str(), "módulo/β");
    assert_eq!(PackagePath::root().storage_identity(), None);
    assert!(PackagePath::root() < PackagePath::parse("a").unwrap());
    assert!(PackagePath::parse("aa").unwrap() < PackagePath::parse("z").unwrap());
}
