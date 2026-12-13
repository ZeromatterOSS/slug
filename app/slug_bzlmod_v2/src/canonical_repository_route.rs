/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file.
 */

use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::Hash;
use std::hash::Hasher;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::Weak;

use allocative::Allocative;
use compact_str::CompactString;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;
use slug_identity_v2::CheckedRepositoryMappingEntries;
use slug_workspace_v2::NormalizedAbsolutePath;
use starlark_map::StarlarkHasher;
use starlark_map::small_map::SmallMap;

use crate::BuiltinBazelToolsRouteIdentity;
use crate::BuiltinBazelToolsSnapshot;
use crate::HostBuiltinBazelToolsRepositoryMapping;
use crate::HostCanonicalSelectedModuleDefinition;
use crate::HostCanonicalSelectedModuleKind;
use crate::HostRepositoryLocalPathPolicy;
use crate::HostSelectedExtensionOwner;
use crate::OverrideAttributeValue;
use crate::RepoSpec;

#[cfg(test)]
mod hash_tests;

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative)]
pub enum HostCanonicalRepositoryRouteKind {
    Root,
    Builtin,
    SelectedRegistry,
    SelectedNonregistry,
    Generated,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
enum HostCanonicalRepositoryRouteSource {
    Builtin(HostCanonicalBuiltinRepositoryRoute),
    Selected(HostCanonicalSelectedModuleDefinition),
    Generated(HostCanonicalGeneratedRepositoryRoute),
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
struct HostCanonicalBuiltinRepositoryRoute {
    identity: BuiltinBazelToolsRouteIdentity,
    mapping: HostBuiltinBazelToolsRepositoryMapping,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
struct HostCanonicalGeneratedRepositoryRoute {
    owner: Arc<HostSelectedExtensionOwner>,
    ordinal: usize,
    internal_name: CompactString,
    repo_spec: RepoSpec,
    mapping_context: CanonicalRepoName,
    mapping: HostGeneratedRepositoryMappingEntries,
}

/// Immutable namespace shared by the repositories from one generated owner.
/// Each route still supplies its own canonical mapping context.
#[doc(hidden)]
#[derive(Clone, Allocative)]
pub struct HostGeneratedRepositoryMappingEntries(Arc<GeneratedRepositoryMapping>);

#[derive(Allocative)]
struct GeneratedRepositoryMapping {
    entries: SmallMap<ApparentRepoName, CanonicalRepoName>,
    ordered: OnceLock<CheckedRepositoryMappingEntries>,
    routing_hash: OnceLock<u64>,
}

/// A command memo can borrow the exact ordered rows from a live generated
/// owner without keeping its namespace table or those rows resident.
#[doc(hidden)]
#[derive(Debug)]
pub struct WeakGeneratedRepositoryMapping(Weak<GeneratedRepositoryMapping>);

impl WeakGeneratedRepositoryMapping {
    #[doc(hidden)]
    pub fn matches_ordered_entries(
        &self,
        entries: &Arc<[(ApparentRepoName, CanonicalRepoName)]>,
    ) -> bool {
        self.0.upgrade().is_some_and(|owner| {
            owner.ordered.get().is_some_and(|saved| {
                let saved = saved.entries_owner();
                Arc::ptr_eq(saved, entries) || saved.as_ref() == entries.as_ref()
            })
        })
    }
}

impl Allocative for WeakGeneratedRepositoryMapping {
    fn visit<'a, 'b: 'a>(&self, visitor: &'a mut allocative::Visitor<'b>) {
        let mut visitor = visitor.enter_self_sized::<Self>();
        // Count the aligned Arc shell, including its now-or-later dropped
        // inline payload. A weak guard keeps none of that payload's allocations.
        visitor
            .enter_unique(
                allocative::Key::new("weak_generated_mapping_shell"),
                std::mem::size_of::<GeneratedRepositoryMapping>()
                    + 2 * std::mem::size_of::<usize>()
                    + std::mem::align_of::<GeneratedRepositoryMapping>(),
            )
            .exit();
        visitor.exit();
    }
}

impl fmt::Debug for HostGeneratedRepositoryMappingEntries {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_ref().fmt(f)
    }
}

impl From<SmallMap<ApparentRepoName, CanonicalRepoName>> for HostGeneratedRepositoryMappingEntries {
    fn from(entries: SmallMap<ApparentRepoName, CanonicalRepoName>) -> Self {
        Self(Arc::new(GeneratedRepositoryMapping {
            entries,
            ordered: OnceLock::new(),
            routing_hash: OnceLock::new(),
        }))
    }
}

impl AsRef<SmallMap<ApparentRepoName, CanonicalRepoName>>
    for HostGeneratedRepositoryMappingEntries
{
    fn as_ref(&self) -> &SmallMap<ApparentRepoName, CanonicalRepoName> {
        &self.0.entries
    }
}

impl PartialEq for HostGeneratedRepositoryMappingEntries {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.as_ref() == other.as_ref()
    }
}

impl Eq for HostGeneratedRepositoryMappingEntries {}

impl HostGeneratedRepositoryMappingEntries {
    /// Inline storage of the shared owner, excluding its Arc header and rows.
    #[doc(hidden)]
    pub fn owner_inline_bytes(&self) -> usize {
        std::mem::size_of_val(self.0.as_ref())
    }

    fn routing_hash(&self) -> u64 {
        // The first generated route performs the existing unordered hash pass.
        // Sibling routes have the same mapping but distinct mapping contexts.
        *self.0.routing_hash.get_or_init(|| {
            let mut hasher = StarlarkHasher::new();
            hash_mapping(self.as_ref().iter(), &mut hasher);
            hasher.finish()
        })
    }

    /// Include both the lookup table and its eventual ordered projection.
    /// The fingerprint only selects a candidate for ordered comparison.
    #[doc(hidden)]
    pub fn ordered_fingerprint_and_retained_bytes(&self) -> Option<(u64, usize)> {
        type Entry = (ApparentRepoName, CanonicalRepoName);
        let entries = self.as_ref();
        let mut bytes = self
            .owner_inline_bytes()
            .checked_add(4 * std::mem::size_of::<usize>())?
            .checked_add(entries.retained_storage_bytes_upper_bound()?)?
            .checked_add(entries.len().checked_mul(std::mem::size_of::<Entry>())?)?;
        let mut hash = StarlarkHasher::new();
        entries.len().hash(&mut hash);
        for (apparent, canonical) in entries.iter() {
            apparent.hash(&mut hash);
            canonical.hash(&mut hash);
            bytes = bytes
                .checked_add(apparent.retained_capacity_bytes())?
                .checked_add(apparent.as_str().len())?
                .checked_add(canonical.retained_capacity_bytes())?;
        }
        Some((hash.finish(), bytes))
    }

    #[doc(hidden)]
    pub fn same_ordered_entries(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.as_ref().iter().eq(other.as_ref().iter())
    }

    fn ordered(&self) -> Arc<[(ApparentRepoName, CanonicalRepoName)]> {
        self.checked_ordered().entries_owner().clone()
    }

    fn checked_ordered(&self) -> &CheckedRepositoryMappingEntries {
        self.0.ordered.get_or_init(|| {
            CheckedRepositoryMappingEntries::new(
                self.as_ref()
                    .iter()
                    .map(|(apparent, canonical)| (apparent.clone(), canonical.clone()))
                    .collect(),
            )
        })
    }
}

/// One source-complete repository route addressed only by canonical identity.
///
/// The apparent names inside a repository mapping are contextual lookup keys;
/// no root-apparent alias participates in this route's own identity.
#[doc(hidden)]
#[derive(Debug, Clone, Allocative)]
pub struct HostCanonicalRepositoryRoute {
    workspace: NormalizedAbsolutePath,
    canonical_repo: CanonicalRepoName,
    source: HostCanonicalRepositoryRouteSource,
    cached_hash: u64,
}

impl PartialEq for HostCanonicalRepositoryRoute {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            workspace,
            canonical_repo,
            source,
            cached_hash: _,
        } = self;
        let Self {
            workspace: other_workspace,
            canonical_repo: other_canonical_repo,
            source: other_source,
            cached_hash: _,
        } = other;
        workspace == other_workspace
            && canonical_repo == other_canonical_repo
            && source == other_source
    }
}

impl Eq for HostCanonicalRepositoryRoute {}

#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct HostCanonicalRepositoryRouteView<'a> {
    route: &'a HostCanonicalRepositoryRoute,
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct HostGeneratedRepositoryEffectSeed<'a> {
    owner: &'a Arc<HostSelectedExtensionOwner>,
    ordinal: usize,
}

impl<'a> HostGeneratedRepositoryEffectSeed<'a> {
    pub fn owner(self) -> &'a Arc<HostSelectedExtensionOwner> {
        self.owner
    }

    pub fn ordinal(self) -> usize {
        self.ordinal
    }
}

impl HostCanonicalRepositoryRoute {
    // The route and all reachable semantic fields are immutable after this
    // constructor. This weak hash routes lookups; equality still checks every
    // original field. Allocative includes the inline cached scalar.
    fn new(
        workspace: NormalizedAbsolutePath,
        canonical_repo: CanonicalRepoName,
        source: HostCanonicalRepositoryRouteSource,
    ) -> Self {
        let mut route = Self {
            workspace,
            canonical_repo,
            source,
            cached_hash: 0,
        };
        let mut hasher = StarlarkHasher::new();
        route.hash_fields(&mut hasher);
        route.cached_hash = hasher.finish();
        route
    }

    pub fn from_selected(
        workspace: NormalizedAbsolutePath,
        definition: HostCanonicalSelectedModuleDefinition,
    ) -> Self {
        let canonical_repo = definition.view().canonical_repo().clone();
        Self::new(
            workspace,
            canonical_repo,
            HostCanonicalRepositoryRouteSource::Selected(definition),
        )
    }

    pub fn builtin(
        workspace: NormalizedAbsolutePath,
        mapping: HostBuiltinBazelToolsRepositoryMapping,
    ) -> Self {
        Self::new(
            workspace,
            CanonicalRepoName::new("bazel_tools")
                .expect("the pinned built-in canonical repository name is valid"),
            HostCanonicalRepositoryRouteSource::Builtin(HostCanonicalBuiltinRepositoryRoute {
                identity: BuiltinBazelToolsSnapshot::CURRENT.route_identity(),
                mapping,
            }),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn generated(
        workspace: NormalizedAbsolutePath,
        canonical_repo: CanonicalRepoName,
        owner: Arc<HostSelectedExtensionOwner>,
        ordinal: usize,
        internal_name: impl Into<CompactString>,
        repo_spec: RepoSpec,
        mapping_context: CanonicalRepoName,
        mapping: impl Into<HostGeneratedRepositoryMappingEntries>,
    ) -> Option<Self> {
        if canonical_repo.is_root()
            || canonical_repo.as_str() == "bazel_tools"
            || mapping_context != canonical_repo
        {
            return None;
        }
        Some(Self::new(
            workspace,
            canonical_repo,
            HostCanonicalRepositoryRouteSource::Generated(HostCanonicalGeneratedRepositoryRoute {
                owner,
                ordinal,
                internal_name: internal_name.into(),
                repo_spec,
                mapping_context,
                mapping: mapping.into(),
            }),
        ))
    }

    pub fn view(&self) -> HostCanonicalRepositoryRouteView<'_> {
        HostCanonicalRepositoryRouteView { route: self }
    }

    pub fn mapping_target(&self, apparent_repo: &ApparentRepoName) -> Option<&CanonicalRepoName> {
        match &self.source {
            HostCanonicalRepositoryRouteSource::Builtin(builtin) => {
                builtin.mapping.mapping_target(apparent_repo)
            }
            HostCanonicalRepositoryRouteSource::Selected(definition) => definition
                .view()
                .mapping()
                .find_map(|(apparent, canonical)| (apparent == apparent_repo).then_some(canonical)),
            HostCanonicalRepositoryRouteSource::Generated(generated) => {
                generated.mapping.as_ref().get(apparent_repo)
            }
        }
    }

    /// Borrow the actual builtin producer until its complete copy is admitted.
    #[doc(hidden)]
    pub fn builtin_repository_mapping(&self) -> Option<&HostBuiltinBazelToolsRepositoryMapping> {
        match &self.source {
            HostCanonicalRepositoryRouteSource::Builtin(builtin) => Some(&builtin.mapping),
            _ => None,
        }
    }

    /// Complete final mapping consumed by the generic Starlark evaluator.
    #[doc(hidden)]
    pub fn bzl_repository_mapping(&self) -> Arc<[(ApparentRepoName, CanonicalRepoName)]> {
        match &self.source {
            HostCanonicalRepositoryRouteSource::Builtin(builtin) => builtin.mapping.entries(),
            HostCanonicalRepositoryRouteSource::Selected(definition) => {
                definition.view().ordered_mapping()
            }
            HostCanonicalRepositoryRouteSource::Generated(generated) => generated.mapping.ordered(),
        }
    }

    /// Certify that this live generated route supplied the exact ordered
    /// allocation. This does not initialize the ordered projection.
    #[doc(hidden)]
    pub fn weak_generated_mapping(
        &self,
        entries: &Arc<[(ApparentRepoName, CanonicalRepoName)]>,
    ) -> Option<WeakGeneratedRepositoryMapping> {
        let HostCanonicalRepositoryRouteSource::Generated(generated) = &self.source else {
            return None;
        };
        let owner = &generated.mapping.0;
        let saved = owner.ordered.get()?.entries_owner();
        Arc::ptr_eq(saved, entries).then(|| WeakGeneratedRepositoryMapping(Arc::downgrade(owner)))
    }

    /// Share checked rows from the selected or generated mapping owner.
    #[doc(hidden)]
    pub fn checked_runfiles_mapping(&self) -> Option<CheckedRepositoryMappingEntries> {
        match &self.source {
            HostCanonicalRepositoryRouteSource::Builtin(_) => None,
            HostCanonicalRepositoryRouteSource::Selected(definition) => {
                Some(definition.view().checked_ordered_mapping())
            }
            HostCanonicalRepositoryRouteSource::Generated(generated) => {
                Some(generated.mapping.checked_ordered().clone())
            }
        }
    }
}

impl<'a> HostCanonicalRepositoryRouteView<'a> {
    pub fn kind(self) -> HostCanonicalRepositoryRouteKind {
        match &self.route.source {
            HostCanonicalRepositoryRouteSource::Builtin(_) => {
                HostCanonicalRepositoryRouteKind::Builtin
            }
            HostCanonicalRepositoryRouteSource::Selected(definition) => {
                match definition.view().kind() {
                    HostCanonicalSelectedModuleKind::Root => HostCanonicalRepositoryRouteKind::Root,
                    HostCanonicalSelectedModuleKind::SelectedRegistry => {
                        HostCanonicalRepositoryRouteKind::SelectedRegistry
                    }
                    HostCanonicalSelectedModuleKind::SelectedNonregistry => {
                        HostCanonicalRepositoryRouteKind::SelectedNonregistry
                    }
                }
            }
            HostCanonicalRepositoryRouteSource::Generated(_) => {
                HostCanonicalRepositoryRouteKind::Generated
            }
        }
    }

    /// Module declaration associated with a selected repository. Builtin and
    /// generated routes need separate provenance before exposing this value.
    /// Selected lookup identity, distinct from the evaluated module declaration.
    #[doc(hidden)]
    pub fn selected_module_identity(
        self,
    ) -> Option<crate::selected_repo_spec::HostCanonicalSelectedModuleIdentity<'a>> {
        match &self.route.source {
            HostCanonicalRepositoryRouteSource::Selected(definition) => {
                Some(definition.view().identity())
            }
            HostCanonicalRepositoryRouteSource::Builtin(_)
            | HostCanonicalRepositoryRouteSource::Generated(_) => None,
        }
    }

    pub fn associated_module_metadata(self) -> Option<(&'a str, &'a str)> {
        match &self.route.source {
            HostCanonicalRepositoryRouteSource::Selected(definition) => {
                Some(definition.view().associated_module_metadata())
            }
            HostCanonicalRepositoryRouteSource::Builtin(_)
            | HostCanonicalRepositoryRouteSource::Generated(_) => None,
        }
    }

    pub fn workspace(self) -> &'a NormalizedAbsolutePath {
        &self.route.workspace
    }

    pub fn canonical_repo(self) -> &'a CanonicalRepoName {
        &self.route.canonical_repo
    }

    pub fn mapping_context(self) -> &'a CanonicalRepoName {
        match &self.route.source {
            HostCanonicalRepositoryRouteSource::Builtin(_) => &self.route.canonical_repo,
            HostCanonicalRepositoryRouteSource::Selected(definition) => {
                definition.view().mapping_context()
            }
            HostCanonicalRepositoryRouteSource::Generated(generated) => &generated.mapping_context,
        }
    }

    pub fn repo_spec(self) -> Option<&'a RepoSpec> {
        match &self.route.source {
            HostCanonicalRepositoryRouteSource::Builtin(_) => None,
            HostCanonicalRepositoryRouteSource::Selected(definition) => {
                definition.view().repo_spec()
            }
            HostCanonicalRepositoryRouteSource::Generated(generated) => Some(&generated.repo_spec),
        }
    }

    pub fn local_path_policy(self) -> Option<HostRepositoryLocalPathPolicy> {
        match &self.route.source {
            HostCanonicalRepositoryRouteSource::Builtin(_) => None,
            HostCanonicalRepositoryRouteSource::Selected(definition) => {
                definition.view().local_path_policy()
            }
            HostCanonicalRepositoryRouteSource::Generated(_) => {
                Some(HostRepositoryLocalPathPolicy::LocalUnsupported)
            }
        }
    }

    pub fn internal_name(self) -> Option<&'a str> {
        match &self.route.source {
            HostCanonicalRepositoryRouteSource::Generated(generated) => {
                Some(&generated.internal_name)
            }
            _ => None,
        }
    }

    pub fn builtin_identity(self) -> Option<BuiltinBazelToolsRouteIdentity> {
        match &self.route.source {
            HostCanonicalRepositoryRouteSource::Builtin(builtin) => Some(builtin.identity),
            _ => None,
        }
    }

    pub fn generated_effect_seed(self) -> Option<HostGeneratedRepositoryEffectSeed<'a>> {
        match &self.route.source {
            HostCanonicalRepositoryRouteSource::Generated(generated) => {
                Some(HostGeneratedRepositoryEffectSeed {
                    owner: &generated.owner,
                    ordinal: generated.ordinal,
                })
            }
            _ => None,
        }
    }
}

fn hash_attribute_value<H: Hasher>(value: &OverrideAttributeValue, state: &mut H) {
    std::mem::discriminant(value).hash(state);
    match value {
        OverrideAttributeValue::None => {}
        OverrideAttributeValue::Bool(value) => value.hash(state),
        OverrideAttributeValue::Int(value) => value.hash(state),
        OverrideAttributeValue::String(value) => value.hash(state),
        OverrideAttributeValue::Label(value) => value.hash(state),
        OverrideAttributeValue::Iterable(values) => {
            values.len().hash(state);
            for value in values.iter() {
                hash_attribute_value(value, state);
            }
        }
        OverrideAttributeValue::Map(values) => hash_attribute_map(values, state),
    }
}

fn hash_attribute_map<H: Hasher, K: Hash>(
    values: &SmallMap<K, OverrideAttributeValue>,
    state: &mut H,
) {
    let mut hashes = values
        .iter()
        .map(|(key, value)| {
            let mut entry = DefaultHasher::new();
            key.hash(&mut entry);
            hash_attribute_value(value, &mut entry);
            entry.finish()
        })
        .collect::<Vec<_>>();
    hashes.sort_unstable();
    hashes.hash(state);
}

fn hash_repo_spec<H: Hasher>(spec: &RepoSpec, state: &mut H) {
    spec.rule_id.bzl_file.hash(state);
    spec.rule_id.rule_name.hash(state);
    hash_attribute_map(spec.attributes.as_ref(), state);
    spec.publication_identity().hash(state);
}

fn hash_mapping<H: Hasher>(mapping: impl Iterator<Item = (impl Hash, impl Hash)>, state: &mut H) {
    let mut hashes = mapping
        .map(|(apparent, canonical)| {
            let mut entry = DefaultHasher::new();
            apparent.hash(&mut entry);
            canonical.hash(&mut entry);
            entry.finish()
        })
        .collect::<Vec<_>>();
    hashes.sort_unstable();
    hashes.hash(state);
}

impl Hash for HostCanonicalRepositoryRoute {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.cached_hash.hash(state);
    }
}

impl HostCanonicalRepositoryRoute {
    fn hash_fields<H: Hasher>(&self, state: &mut H) {
        self.workspace.hash(state);
        self.canonical_repo.hash(state);
        self.view().kind().hash(state);
        match &self.source {
            HostCanonicalRepositoryRouteSource::Builtin(builtin) => {
                builtin.identity.hash(state);
                hash_mapping(builtin.mapping.iter(), state);
            }
            HostCanonicalRepositoryRouteSource::Selected(definition) => {
                let view = definition.view();
                view.associated_module_metadata().hash(state);
                view.local_path_policy().hash(state);
                if let Some(spec) = view.repo_spec() {
                    hash_repo_spec(spec, state);
                }
                hash_mapping(view.mapping(), state);
            }
            HostCanonicalRepositoryRouteSource::Generated(generated) => {
                generated.owner.hash(state);
                generated.ordinal.hash(state);
                generated.internal_name.hash(state);
                hash_repo_spec(&generated.repo_spec, state);
                generated.mapping_context.hash(state);
                generated.mapping.routing_hash().hash(state);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hash;
    use std::hash::Hasher;
    use std::sync::Arc;

    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::NormalizedAbsolutePath;
    use starlark_map::small_map::SmallMap;

    use super::HostCanonicalRepositoryRoute;
    use super::HostCanonicalRepositoryRouteKind;
    use crate::HostBuiltinBazelToolsRepositoryMapping;
    use crate::HostSelectedExtensionOwner;
    use crate::RepoRuleId;
    use crate::RepoSpec;

    #[test]
    fn builtin_route_is_canonical_and_structural() {
        let workspace = NormalizedAbsolutePath::new("/canonical-route").unwrap();
        let first = HostCanonicalRepositoryRoute::builtin(
            workspace.clone(),
            HostBuiltinBazelToolsRepositoryMapping::testing(),
        );
        let warm = HostCanonicalRepositoryRoute::builtin(
            workspace.clone(),
            HostBuiltinBazelToolsRepositoryMapping::testing(),
        );
        let other = HostCanonicalRepositoryRoute::builtin(
            NormalizedAbsolutePath::new("/other-canonical-route").unwrap(),
            HostBuiltinBazelToolsRepositoryMapping::testing(),
        );
        assert_eq!(
            first.view().kind(),
            HostCanonicalRepositoryRouteKind::Builtin
        );
        assert_eq!(first.view().canonical_repo().as_str(), "bazel_tools");
        assert_eq!(first.view().workspace(), &workspace);
        assert!(first.view().builtin_identity().is_some());
        assert_eq!(first.view().associated_module_metadata(), None);
        assert!(first.view().generated_effect_seed().is_none());
        assert_eq!(first, warm);
        assert_ne!(first, other);
        let digest = |value: &HostCanonicalRepositoryRoute| {
            let mut hasher = DefaultHasher::new();
            value.hash(&mut hasher);
            hasher.finish()
        };
        assert_eq!(digest(&first), digest(&warm));
        assert_ne!(digest(&first), digest(&other));
    }

    #[test]
    fn generated_route_has_no_associated_module_metadata() {
        let canonical_repo = CanonicalRepoName::new("generated+").unwrap();
        let route = HostCanonicalRepositoryRoute::generated(
            NormalizedAbsolutePath::new("/canonical-route").unwrap(),
            canonical_repo.clone(),
            Arc::new(HostSelectedExtensionOwner::testing("+extension")),
            0,
            "generated",
            RepoSpec {
                rule_id: RepoRuleId {
                    bzl_file: CanonicalLabel::parse("@@//:repo.bzl").unwrap(),
                    rule_name: "repo".into(),
                },
                attributes: Arc::new(SmallMap::new()),
            },
            canonical_repo,
            SmallMap::new(),
        )
        .unwrap();
        assert_eq!(
            route.view().kind(),
            HostCanonicalRepositoryRouteKind::Generated
        );
        assert_eq!(route.view().associated_module_metadata(), None);
    }

    #[test]
    fn canonical_route_identity_has_no_apparent_spelling() {
        let source = include_str!("canonical_repository_route.rs");
        let start = source
            .find("pub struct HostCanonicalRepositoryRoute {")
            .unwrap();
        let end = source[start..]
            .find("pub struct HostCanonicalRepositoryRouteView")
            .map(|offset| start + offset)
            .unwrap();
        let carrier = &source[start..end];
        assert!(carrier.contains("workspace: NormalizedAbsolutePath"));
        assert!(carrier.contains("canonical_repo: CanonicalRepoName"));
        assert!(carrier.contains("source: HostCanonicalRepositoryRouteSource"));
        assert!(!carrier.contains("ApparentRepoName"));
        assert!(!carrier.contains("apparent"));
    }
}
