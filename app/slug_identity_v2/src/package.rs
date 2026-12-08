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
use starlark_map::small_set::SmallSet;
use triomphe::ThinArc;

use crate::repo::CanonicalRepoName;

#[derive(Clone, Allocative)]
pub struct PackagePath(Option<ThinArc<(), u8>>);

#[derive(Clone, Allocative)]
pub struct TargetName(TargetNameStorage);

#[derive(Clone, Allocative)]
enum TargetNameStorage {
    Owned(Box<str>),
    Shared(ThinArc<SourceTargetOrdinal, u8>),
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
        let mut state = self.state.lock().expect("source target names");
        let text = name.as_str();
        if let Some(found) = state.names.get(text) {
            return Some(found.clone());
        }
        let ordinal = state.names.len();
        let storage = TargetName::shared_capacity_bytes(text.len());
        // Include both the dense entry and hash table with room for growth.
        let bytes = state
            .bytes
            .checked_add(storage + 4 * (size_of::<TargetName>() + size_of::<usize>()))?;
        if ordinal >= self.name_limit || bytes > self.byte_limit {
            return None;
        }
        let ordinal = SourceTargetOrdinal {
            scope: self.scope.clone(),
            ordinal: ordinal as u32,
        };
        let shared = TargetName(TargetNameStorage::Shared(ThinArc::from_header_and_slice(
            ordinal,
            text.as_bytes(),
        )));
        state.names.insert_unique_unchecked(shared.clone());
        state.bytes = bytes;
        Some(shared)
    }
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
        Self(Some(ThinArc::from_header_and_slice((), value.as_bytes())))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_ref().map_or("", |text| {
            // SAFETY: both parsers store bytes from a str in this immutable slice.
            unsafe { std::str::from_utf8_unchecked(&text.slice) }
        })
    }

    /// Retained allocation capacity; semantic identity uses the string contents.
    pub fn retained_capacity_bytes(&self) -> usize {
        let align = size_of::<usize>();
        self.0.as_ref().map_or(0, |text| {
            (text.slice.len() + 2 * align).next_multiple_of(align)
        })
    }

    /// Address of the shared text while the owning path remains live.
    pub fn storage_identity(&self) -> Option<usize> {
        self.0.as_ref().map(|text| text.slice.as_ptr() as usize)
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
            return Ok(Self(TargetNameStorage::Owned(value.into())));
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

        Ok(Self(TargetNameStorage::Owned(
            value.strip_suffix("/.").unwrap_or(value).into(),
        )))
    }

    pub fn as_str(&self) -> &str {
        match &self.0 {
            TargetNameStorage::Owned(name) => name,
            // SAFETY: the private shared constructor copies bytes from str
            // into an immutable ThinArc slice.
            TargetNameStorage::Shared(name) => unsafe {
                std::str::from_utf8_unchecked(&name.slice)
            },
        }
    }

    /// Retained allocation capacity; semantic identity uses the string contents.
    pub fn retained_capacity_bytes(&self) -> usize {
        match &self.0 {
            TargetNameStorage::Owned(name) => name.len(),
            TargetNameStorage::Shared(name) => Self::shared_capacity_bytes(name.slice.len()),
        }
    }

    fn shared_capacity_bytes(len: usize) -> usize {
        let align = size_of::<usize>();
        (len + size_of::<SourceTargetOrdinal>() + 2 * align).next_multiple_of(align)
    }

    pub(crate) fn clone_text_bytes(&self) -> usize {
        match &self.0 {
            TargetNameStorage::Owned(name) => name.len(),
            TargetNameStorage::Shared(_) => 0,
        }
    }

    /// Identifies an exact text allocation while the owning name is retained.
    pub fn source_name_slot(&self) -> Option<(usize, u32)> {
        let TargetNameStorage::Shared(name) = &self.0 else {
            return None;
        };
        let ordinal = &name.header.header;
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
