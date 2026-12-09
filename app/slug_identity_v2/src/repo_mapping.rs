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
use std::collections::BTreeMap;
use std::mem::size_of_val;
use std::sync::Arc;

use allocative::Allocative;

use crate::repo::ApparentRepoName;
use crate::repo::CanonicalRepoName;
use crate::shared_text::SharedText;

impl Borrow<str> for ApparentRepoName {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Allocative)]
pub struct RepositoryMappingId(SharedText);

/// Ordered entries and checked storage for the exact immutable allocation.
#[derive(Debug, Clone, Allocative)]
pub struct CheckedRepositoryMappingEntries {
    entries: Arc<[(ApparentRepoName, CanonicalRepoName)]>,
    entry_storage_bytes: Option<usize>,
}

impl CheckedRepositoryMappingEntries {
    pub fn new(entries: Arc<[(ApparentRepoName, CanonicalRepoName)]>) -> Self {
        let entry_storage_bytes = entries.iter().try_fold(
            size_of_val(entries.as_ref()),
            |bytes, (apparent, canonical)| {
                bytes
                    .checked_add(apparent.retained_capacity_bytes())?
                    .checked_add(canonical.retained_capacity_bytes())
            },
        );
        Self {
            entries,
            entry_storage_bytes,
        }
    }

    pub fn entries_owner(&self) -> &Arc<[(ApparentRepoName, CanonicalRepoName)]> {
        &self.entries
    }

    /// Row storage and name capacities, excluding array headers and references.
    pub fn entry_storage_bytes(&self) -> Option<usize> {
        self.entry_storage_bytes
    }
}

#[derive(Debug, Clone, Allocative)]
pub struct RepositoryMapping {
    id: RepositoryMappingId,
    entries: BTreeMap<ApparentRepoName, CanonicalRepoName>,
    candidate_keys: Vec<ApparentRepoName>,
}

pub(crate) enum OptionMappingLookup {
    Visible(CanonicalRepoName),
    NonVisible { did_you_mean_suffix: String },
}

impl PartialEq for RepositoryMapping {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.entries == other.entries
    }
}

impl Eq for RepositoryMapping {}

impl RepositoryMappingId {
    pub fn new(value: impl AsRef<str>) -> Result<Self, String> {
        let value = value.as_ref();
        if value.is_empty() {
            return Err("repository mapping id must not be empty".to_owned());
        }
        Ok(Self(SharedText::new((), value)))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Retained allocation capacity; semantic identity uses the string contents.
    pub fn retained_capacity_bytes(&self) -> usize {
        self.0.retained_capacity_bytes()
    }
}

impl RepositoryMapping {
    pub fn new(id: RepositoryMappingId) -> Self {
        Self {
            id,
            entries: BTreeMap::new(),
            candidate_keys: Vec::new(),
        }
    }

    pub fn id(&self) -> &RepositoryMappingId {
        &self.id
    }

    pub fn insert(&mut self, apparent: ApparentRepoName, canonical: CanonicalRepoName) {
        if !self.entries.contains_key(&apparent) {
            self.candidate_keys.push(apparent.clone());
        }
        self.entries.insert(apparent, canonical);
    }

    pub fn resolve(&self, apparent: &ApparentRepoName) -> CanonicalRepoName {
        if apparent.is_root() {
            return CanonicalRepoName::root();
        }
        self.entries.get(apparent).cloned().unwrap_or_else(|| {
            CanonicalRepoName::new(apparent.as_str()).expect("validated apparent repo name")
        })
    }

    pub(crate) fn option_lookup(&self, apparent: &str) -> OptionMappingLookup {
        match self.entries.get(apparent) {
            Some(canonical) => OptionMappingLookup::Visible(canonical.clone()),
            None => OptionMappingLookup::NonVisible {
                did_you_mean_suffix: spellcheck(apparent, &self.candidate_keys),
            },
        }
    }
}

/// Resolve against the complete caller-owned package mapping without copying
/// it into a second mapping owner. Duplicate apparent names remain an error.
pub(crate) fn option_lookup_borrowed(
    entries: &[(ApparentRepoName, CanonicalRepoName)],
    apparent: &str,
) -> Result<OptionMappingLookup, String> {
    let mut matches = entries.iter().filter(|(name, _)| name.as_str() == apparent);
    if let Some((_, canonical)) = matches.next() {
        if matches.next().is_some() {
            return Err(format!("repository mapping for '@{apparent}' is ambiguous"));
        }
        return Ok(OptionMappingLookup::Visible(canonical.clone()));
    }
    Ok(OptionMappingLookup::NonVisible {
        did_you_mean_suffix: spellcheck(apparent, entries.iter().map(|(name, _)| name)),
    })
}

// Repository names are ASCII under Bazel's grammar, so ASCII lowercasing is
// Java-compatible for the source SpellChecker path.
fn spellcheck<'a>(
    input: &str,
    candidates: impl IntoIterator<Item = &'a ApparentRepoName>,
) -> String {
    let input = input.to_ascii_lowercase();
    let mut best_distance = std::cmp::min(5, (input.encode_utf16().count() + 1) / 2);
    let mut best = None;
    for candidate in candidates {
        if let Some(distance) = bounded_utf16_distance(
            &input,
            &candidate.as_str().to_ascii_lowercase(),
            best_distance,
        )
        .filter(|distance| *distance < best_distance)
        {
            best_distance = distance;
            best = Some(candidate);
        }
    }
    best.map(|candidate| format!(" (did you mean '{}'?)", candidate.as_str()))
        .unwrap_or_default()
}

fn bounded_utf16_distance(left: &str, right: &str, maximum: usize) -> Option<usize> {
    let left: Vec<_> = left.encode_utf16().collect();
    let right: Vec<_> = right.encode_utf16().collect();
    if left.len().abs_diff(right.len()) > maximum {
        return None;
    }
    let mut row: Vec<_> = (0..=right.len()).collect();
    for (index, left_unit) in left.iter().enumerate() {
        let mut previous = index;
        row[0] = index + 1;
        let mut best_in_row = row[0];
        for (column, right_unit) in right.iter().enumerate() {
            let old = row[column + 1];
            row[column + 1] = std::cmp::min(
                previous + usize::from(left_unit != right_unit),
                1 + std::cmp::min(row[column], row[column + 1]),
            );
            previous = old;
            best_in_row = best_in_row.min(row[column + 1]);
        }
        if best_in_row > maximum {
            return None;
        }
    }
    (row[right.len()] <= maximum).then_some(row[right.len()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_mapping_storage_covers_the_owned_name_capacities() {
        let mut name = String::with_capacity(192);
        name.push_str("alias");
        let apparent = ApparentRepoName::new(name).unwrap();
        let canonical = CanonicalRepoName::new("canonical+").unwrap();
        let names = apparent.retained_capacity_bytes() + canonical.retained_capacity_bytes();
        assert!(apparent.retained_capacity_bytes() > apparent.as_str().len());
        let entries: Arc<[_]> = Arc::from([
            (apparent, canonical),
            (ApparentRepoName::root(), CanonicalRepoName::root()),
        ]);
        let checked = CheckedRepositoryMappingEntries::new(entries.clone());
        assert!(Arc::ptr_eq(&entries, checked.entries_owner()));
        assert_eq!(
            checked.entry_storage_bytes(),
            Some(size_of_val(entries.as_ref()) + names),
        );
        assert!(Arc::ptr_eq(&entries, checked.clone().entries_owner()));
    }
}
