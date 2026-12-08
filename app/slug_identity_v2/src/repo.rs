/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::fmt;
use std::hash::Hash;
use std::hash::Hasher;

use allocative::Allocative;

use crate::shared_text::SharedText;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Allocative)]
pub struct CanonicalRepoName(Option<SharedText>);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Allocative)]
pub struct ApparentRepoName(String);

impl CanonicalRepoName {
    pub fn root() -> Self {
        Self(None)
    }

    pub fn new(name: impl AsRef<str>) -> Result<Self, String> {
        let name = name.as_ref();
        validate_repo_name(name)?;
        Ok(Self(Some(SharedText::new((), name))))
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        let Some(rest) = value.strip_prefix("@@") else {
            return Err(format!("canonical repository must start with @@: {value}"));
        };
        if rest.is_empty() {
            return Ok(Self::root());
        }
        Self::new(rest)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_ref().map_or("", SharedText::as_str)
    }

    /// Bytes held by the name allocation, including its reference counts.
    pub fn retained_capacity_bytes(&self) -> usize {
        self.0
            .as_ref()
            .map_or(0, SharedText::retained_capacity_bytes)
    }

    /// Address of the shared text, usable only while a name keeps it live.
    pub fn storage_identity(&self) -> Option<usize> {
        self.0.as_ref().map(|name| name.as_str().as_ptr() as usize)
    }

    pub fn is_root(&self) -> bool {
        self.0.is_none()
    }

    pub(crate) fn new_for_bazel_package_identifier(name: &str) -> Result<Self, String> {
        if name.is_empty() {
            return Ok(Self::root());
        }
        if matches!(name, "." | "..") {
            return Err(format!(
                "invalid repository name {name:?}: repo names are not allowed to be {name:?}"
            ));
        }
        if !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'+'))
        {
            return Err(format!(
                "invalid repository name {name:?}: repo names may contain only A-Z, a-z, 0-9, '-', '_', '.' and '+'"
            ));
        }
        Ok(Self(Some(SharedText::new((), name))))
    }
}

impl fmt::Debug for CanonicalRepoName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CanonicalRepoName")
            .field(&self.as_str())
            .finish()
    }
}

impl Hash for CanonicalRepoName {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl ApparentRepoName {
    pub fn root() -> Self {
        Self(String::new())
    }

    pub fn new(name: impl Into<String>) -> Result<Self, String> {
        let name = name.into();
        validate_repo_name(&name)?;
        Ok(Self(name))
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        let Some(rest) = value.strip_prefix('@') else {
            return Err(format!("apparent repository must start with @: {value}"));
        };
        if rest.starts_with('@') {
            return Err(format!(
                "apparent repository uses one @, not canonical spelling: {value}"
            ));
        }
        if rest.is_empty() {
            return Ok(Self::root());
        }
        Self::new(rest)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Retained allocation capacity; semantic identity uses the string contents.
    pub fn retained_capacity_bytes(&self) -> usize {
        self.0.capacity()
    }

    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for CanonicalRepoName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_root() {
            f.write_str("@@")
        } else {
            write!(f, "@@{}", self.as_str())
        }
    }
}

impl fmt::Display for ApparentRepoName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_root() {
            f.write_str("@")
        } else {
            write!(f, "@{}", self.0)
        }
    }
}

fn validate_repo_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("repository name must not be empty".to_owned());
    }
    if name.starts_with('.') || name.ends_with('.') {
        return Err(format!(
            "repository name must not start or end with '.': {name}"
        ));
    }
    if !name
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '+' | '~'))
    {
        return Err(format!("invalid repository name: {name}"));
    }
    Ok(())
}
