//! Pure route identity/cache controls. Actual source production is covered by
//! Loading's registry-route DICE test; these fixtures mint no IO authority.
use std::collections::hash_map::DefaultHasher;
use std::hash::Hash;
use std::hash::Hasher;
use std::sync::Arc;

use compact_str::CompactString;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;
use slug_workspace_v2::NormalizedAbsolutePath;
use starlark_map::small_map::SmallMap;

use super::*;
use crate::HostSelectedExtensionDefinitionSource;
use crate::OverrideAttributeKey;
use crate::RepoRuleId;

#[derive(Default)]
struct HashWork {
    writes: usize,
    bytes: usize,
}
impl Hasher for HashWork {
    fn finish(&self) -> u64 {
        0
    }
    fn write(&mut self, bytes: &[u8]) {
        self.writes += 1;
        self.bytes += bytes.len();
    }
}
fn digest(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}
fn workspace() -> NormalizedAbsolutePath {
    NormalizedAbsolutePath::new("/canonical-route-cache").unwrap()
}
fn spec(reverse_attrs: bool, reverse_map: bool, reverse_list: bool) -> RepoSpec {
    let mut nested = vec![
        (
            OverrideAttributeKey::String("alpha".into()),
            OverrideAttributeValue::Int(1),
        ),
        (
            OverrideAttributeKey::String("beta".into()),
            OverrideAttributeValue::Int(2),
        ),
    ];
    if reverse_map {
        nested.reverse();
    }
    let mut list = vec![
        OverrideAttributeValue::Int(3),
        OverrideAttributeValue::Int(4),
    ];
    if reverse_list {
        list.reverse();
    }
    let mut attrs = vec![
        (
            CompactString::new("path"),
            OverrideAttributeValue::String("/local-route".into()),
        ),
        (
            CompactString::new("nested"),
            OverrideAttributeValue::Map(Arc::new(nested.into_iter().collect())),
        ),
        (
            CompactString::new("list"),
            OverrideAttributeValue::Iterable(list.into()),
        ),
    ];
    if reverse_attrs {
        attrs.reverse();
    }
    RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/build_defs/repo:local.bzl")
                .unwrap(),
            rule_name: "local_repository".into(),
        },
        attributes: Arc::new(attrs.into_iter().collect()),
    }
}
fn mapping(count: usize, reverse: bool) -> SmallMap<ApparentRepoName, CanonicalRepoName> {
    let mut pairs = (0..count)
        .map(|i| {
            (
                ApparentRepoName::new(format!("dep{i}")).unwrap(),
                CanonicalRepoName::new(format!("selected{i}+")).unwrap(),
            )
        })
        .collect::<Vec<_>>();
    if reverse {
        pairs.reverse();
    }
    pairs.into_iter().collect()
}
fn generated(
    spec: RepoSpec,
    mapping: impl Into<HostGeneratedRepositoryMappingEntries>,
) -> HostCanonicalRepositoryRoute {
    let canonical = CanonicalRepoName::new("generated+").unwrap();
    HostCanonicalRepositoryRoute::generated(
        workspace(),
        canonical.clone(),
        Arc::new(HostSelectedExtensionOwner::testing("+extension")),
        0,
        "generated",
        spec,
        canonical,
        mapping,
    )
    .unwrap()
}
fn selected(
    spec: RepoSpec,
    pairs: &[(&str, &str)],
    policy: HostRepositoryLocalPathPolicy,
) -> HostCanonicalRepositoryRoute {
    // Existing pure selected-owner fixture retains the complete definition,
    // including its explicit mapping order. It supplies no source certificate.
    let HostSelectedExtensionDefinitionSource::Selected { definition, .. } =
        crate::selected_repo_spec::testing_selected_command_local_source(spec, policy, pairs)
    else {
        panic!("selected owner fixture")
    };
    HostCanonicalRepositoryRoute::from_selected(workspace(), definition)
}
fn builtin() -> HostCanonicalRepositoryRoute {
    HostCanonicalRepositoryRoute::builtin(
        workspace(),
        HostBuiltinBazelToolsRepositoryMapping::testing(),
    )
}

#[test]
fn cached_route_hash_is_fixed_for_all_variants_after_construction() {
    let routes = [
        builtin(),
        selected(
            spec(false, false, false),
            &[("a", "a+"), ("b", "b+")],
            HostRepositoryLocalPathPolicy::CommandAbsolute,
        ),
        generated(spec(false, false, false), mapping(0, false)),
        generated(spec(false, false, false), mapping(64, false)),
    ];
    for route in routes {
        let mut full = StarlarkHasher::new();
        route.hash_fields(&mut full);
        assert_eq!(
            route.cached_hash,
            full.finish(),
            "every constructor caches its complete original field hash"
        );
        let cloned = route.clone();
        let mut structural = HashWork::default();
        route.hash_fields(&mut structural);
        assert!(structural.writes > 1);
        let mut repeated = HashWork::default();
        for _ in 0..64 {
            route.hash(&mut repeated);
            cloned.hash(&mut repeated);
        }
        assert_eq!(
            (repeated.writes, repeated.bytes),
            (128, 128 * std::mem::size_of::<u64>())
        );
        assert_eq!(route, cloned);
        assert_eq!(digest(&route), digest(&cloned));
    }
}

#[test]
fn cached_route_hash_preserves_unordered_membership_and_nested_publication_order() {
    let first = generated(spec(false, false, false), mapping(8, false));
    let reordered = generated(spec(true, false, false), mapping(8, true));
    assert_eq!(first, reordered);
    assert_eq!(digest(&first), digest(&reordered));
    let (
        HostCanonicalRepositoryRouteSource::Generated(left),
        HostCanonicalRepositoryRouteSource::Generated(right),
    ) = (&first.source, &reordered.source)
    else {
        unreachable!()
    };
    assert!(!Arc::ptr_eq(&left.mapping.0, &right.mapping.0));
    assert!(!Arc::ptr_eq(
        &left.repo_spec.attributes,
        &right.repo_spec.attributes
    ));
    for changed in [
        generated(spec(false, true, false), mapping(8, false)),
        generated(spec(false, false, true), mapping(8, false)),
    ] {
        // Nested publication Map order and Iterable order were already semantic.
        assert_ne!(first, changed);
        assert_ne!(digest(&first), digest(&changed));
    }
    let pairs = [("a", "a+"), ("b", "b+")];
    let a = selected(
        spec(false, false, false),
        &pairs,
        HostRepositoryLocalPathPolicy::CommandAbsolute,
    );
    let equal = selected(
        spec(true, false, false),
        &pairs,
        HostRepositoryLocalPathPolicy::CommandAbsolute,
    );
    assert_eq!(a, equal);
    assert_eq!(digest(&a), digest(&equal));
    let reordered = selected(
        spec(false, false, false),
        &[("b", "b+"), ("a", "a+")],
        HostRepositoryLocalPathPolicy::CommandAbsolute,
    );
    // Selected definitions retain an explicit ordered mapping owner: do not
    // silently replace that full equality with unordered hash equivalence.
    assert_ne!(a, reordered);
}

#[test]
fn selected_route_reuses_the_ordered_rows_for_its_mapping_owner() {
    let pairs = [("b", "b+"), ("a", "a+")];
    let mut local_spec = spec(false, false, false);
    local_spec.attributes = Arc::new(SmallMap::from_iter([(
        CompactString::new("path"),
        OverrideAttributeValue::String("/local-route".into()),
    )]));
    let source = crate::selected_repo_spec::testing_selected_command_local_source(
        local_spec.clone(),
        HostRepositoryLocalPathPolicy::CommandAbsolute,
        &pairs,
    );
    let root = crate::RootRepositoryRoute::for_selected_extension_definition(workspace(), &source)
        .unwrap();
    let HostSelectedExtensionDefinitionSource::Selected { definition, .. } = source else {
        panic!("selected owner fixture")
    };
    let first = HostCanonicalRepositoryRoute::from_selected(workspace(), definition);
    let clone = first.clone();
    let independent = selected(
        local_spec,
        &pairs,
        HostRepositoryLocalPathPolicy::CommandAbsolute,
    );
    let rows = first.bzl_repository_mapping();
    assert!(Arc::ptr_eq(&rows, &first.bzl_repository_mapping()));
    assert!(Arc::ptr_eq(&rows, &clone.bzl_repository_mapping()));
    assert!(Arc::ptr_eq(&rows, &root.bzl_repository_mapping()));
    assert_eq!(first, independent);
    assert_eq!(digest(&first), digest(&independent));
    assert_eq!(
        rows.iter()
            .map(|(a, c)| (a.as_str(), c.as_str()))
            .collect::<Vec<_>>(),
        [("b", "b+"), ("a", "a+")],
    );
    let independent_rows = independent.bzl_repository_mapping();
    assert_eq!(rows, independent_rows);
    assert!(!Arc::ptr_eq(&rows, &independent_rows));
    let weak = Arc::downgrade(&rows);
    drop(rows);
    drop(first);
    drop(root);
    assert!(weak.upgrade().is_some());
    drop(clone);
    assert!(weak.upgrade().is_none());
}

#[test]
fn generated_mapping_routing_hash_is_lazy_and_fixed_width() {
    let empty = HostGeneratedRepositoryMappingEntries::from(mapping(0, false));
    let (_, empty_bytes) = empty.ordered_fingerprint_and_retained_bytes().unwrap();
    assert_eq!(
        empty_bytes,
        std::mem::size_of::<GeneratedRepositoryMapping>()
            + 4 * std::mem::size_of::<usize>()
            + empty.as_ref().retained_storage_bytes_upper_bound().unwrap()
    );
    assert!(empty.0.routing_hash.get().is_none());

    let wide = HostGeneratedRepositoryMappingEntries::from(mapping(512, false));
    let reversed = HostGeneratedRepositoryMappingEntries::from(mapping(512, true));
    let ordered_before = wide.ordered_fingerprint_and_retained_bytes().unwrap();
    assert!(wide.0.routing_hash.get().is_none());
    assert!(wide.0.ordered.get().is_none());

    let empty_route = generated(spec(false, false, false), empty);
    let wide_route = generated(spec(false, false, false), wide.clone());
    let reversed_route = generated(spec(false, false, false), reversed.clone());
    assert_eq!(wide_route, reversed_route);
    assert_eq!(digest(&wide_route), digest(&reversed_route));
    assert_eq!(wide.0.routing_hash.get(), reversed.0.routing_hash.get());
    assert!(wide.0.routing_hash.get().is_some());
    assert!(wide.0.ordered.get().is_none());
    assert_eq!(
        wide.ordered_fingerprint_and_retained_bytes(),
        Some(ordered_before)
    );

    let mut empty_work = HashWork::default();
    let mut wide_work = HashWork::default();
    empty_route.hash_fields(&mut empty_work);
    wide_route.hash_fields(&mut wide_work);
    assert_eq!(
        (wide_work.writes, wide_work.bytes),
        (empty_work.writes, empty_work.bytes),
    );
}

#[test]
fn sibling_generated_routes_share_ordered_namespace_with_separate_contexts() {
    let entries = mapping(3, true);
    let expected: Vec<_> = entries
        .iter()
        .map(|(a, c)| (a.clone(), c.clone()))
        .collect();
    let mapping = HostGeneratedRepositoryMappingEntries::from(entries);
    let owner = Arc::new(HostSelectedExtensionOwner::testing("+extension"));
    let route = |ordinal, name| {
        let canonical = CanonicalRepoName::new(format!("+extension+{name}")).unwrap();
        HostCanonicalRepositoryRoute::generated(
            workspace(),
            canonical.clone(),
            owner.clone(),
            ordinal,
            name,
            spec(false, false, false),
            canonical,
            mapping.clone(),
        )
        .unwrap()
    };
    assert!(mapping.0.routing_hash.get().is_none());
    let a = route(0, "a");
    let first_hash = mapping.0.routing_hash.get().copied().unwrap();
    let b = route(1, "b");
    assert_eq!(mapping.0.routing_hash.get(), Some(&first_hash));
    assert_ne!(a, b);
    assert_ne!(a.view().mapping_context(), b.view().mapping_context());
    let rows = a.bzl_repository_mapping();
    assert!(Arc::ptr_eq(&rows, &b.bzl_repository_mapping()));
    let a_checked = a.checked_runfiles_mapping().unwrap();
    let b_checked = b.checked_runfiles_mapping().unwrap();
    assert!(Arc::ptr_eq(&rows, a_checked.entries_owner()));
    assert!(Arc::ptr_eq(&rows, b_checked.entries_owner()));
    assert_eq!(rows.as_ref(), expected);
    for (apparent, canonical) in rows.iter() {
        assert_eq!(a.mapping_target(apparent), Some(canonical));
        assert_eq!(b.mapping_target(apparent), Some(canonical));
    }
}

#[test]
fn generated_mapping_guard_prices_only_the_shell_and_does_not_keep_rows_live() {
    let route = generated(spec(false, false, false), mapping(512, false));
    assert!(route.weak_generated_mapping(&Arc::from([])).is_none());
    let ordered = route.checked_runfiles_mapping().unwrap();
    let rows = ordered.entries_owner();
    let weak_rows = Arc::downgrade(rows);
    let guard = route.weak_generated_mapping(rows).unwrap();
    let mut addresses = [std::ptr::null(); 32];
    let bytes = allocative::size_of_reachable_up_to(&guard, 1 << 20, 64, &mut addresses).unwrap();
    assert!(bytes < std::mem::size_of_val(rows.as_ref()));
    assert!(guard.matches_ordered_entries(rows));

    let mut foreign = rows.to_vec();
    let equal: Arc<[_]> = foreign.clone().into();
    assert!(route.weak_generated_mapping(&equal).is_none());
    assert!(guard.matches_ordered_entries(&equal));
    foreign.swap(0, 1);
    assert!(!guard.matches_ordered_entries(&foreign.clone().into()));
    foreign.swap(0, 1);
    foreign[1].1 = CanonicalRepoName::new("different+").unwrap();
    assert!(!guard.matches_ordered_entries(&foreign.into()));

    drop((ordered, route));
    assert_eq!(weak_rows.strong_count(), 0);
    assert!(!guard.matches_ordered_entries(&equal));
}

#[test]
fn cached_route_hash_collisions_keep_full_structural_equality_and_lookup() {
    let base = generated(spec(false, false, false), mapping(2, false));
    let mut variants = vec![
        base.clone(),
        builtin(),
        selected(
            spec(false, false, false),
            &[("a", "a+")],
            HostRepositoryLocalPathPolicy::CommandAbsolute,
        ),
    ];
    let mut other_workspace = base.clone();
    other_workspace.workspace = NormalizedAbsolutePath::new("/other-route").unwrap();
    variants.push(other_workspace);
    for field in 0..8 {
        let mut changed = base.clone();
        let HostCanonicalRepositoryRouteSource::Generated(g) = &mut changed.source else {
            unreachable!()
        };
        match field {
            0 => g.owner = Arc::new(HostSelectedExtensionOwner::testing("+other-extension")),
            1 => g.ordinal += 1,
            2 => g.internal_name = "other-internal".into(),
            3 => g.repo_spec.rule_id.rule_name = "other_rule".into(),
            4 => {
                Arc::make_mut(&mut g.repo_spec.attributes)
                    .insert("extra".into(), OverrideAttributeValue::Bool(true));
            }
            5 => {
                let mut entries = g.mapping.as_ref().clone();
                entries.insert(
                    ApparentRepoName::new("dep0").unwrap(),
                    CanonicalRepoName::new("different+").unwrap(),
                );
                g.mapping = entries.into();
            }
            // Private-field corruptions independently discriminate every Eq
            // field; neither change can be masked by another changed field.
            6 => changed.canonical_repo = CanonicalRepoName::new("other-generated+").unwrap(),
            7 => g.mapping_context = CanonicalRepoName::new("other-context+").unwrap(),
            _ => unreachable!(),
        }
        variants.push(changed);
    }
    variants.push(HostCanonicalRepositoryRoute::builtin(
        NormalizedAbsolutePath::new("/other-builtin").unwrap(),
        HostBuiltinBazelToolsRepositoryMapping::testing(),
    ));
    variants.push(selected(
        spec(false, true, false),
        &[("a", "a+")],
        HostRepositoryLocalPathPolicy::CommandAbsolute,
    ));
    variants.push(selected(
        spec(false, false, false),
        &[("a", "other+")],
        HostRepositoryLocalPathPolicy::CommandAbsolute,
    ));
    variants.push(selected(
        spec(false, false, false),
        &[("a", "a+")],
        HostRepositoryLocalPathPolicy::WorkspaceRelative,
    ));
    // Test-only corruption of the private derived cache creates deliberate
    // collisions. The actual semantic fields and complete Eq remain intact.
    for route in &mut variants {
        route.cached_hash = 7;
    }
    let mut indexed = SmallMap::new();
    for (index, route) in variants.iter().enumerate() {
        assert!(indexed.insert(route.clone(), index).is_none());
    }
    assert_eq!(indexed.len(), variants.len());
    for (index, route) in variants.iter().enumerate() {
        assert_eq!(indexed.get(route), Some(&index));
        for other in &variants[..index] {
            assert_eq!(digest(route), digest(other));
            assert_ne!(route, other);
        }
    }
}

#[test]
fn cached_route_clone_keeps_only_existing_payload_owners_and_positive_inline_layout() {
    #[allow(dead_code)]
    struct LegacyLayout {
        workspace: NormalizedAbsolutePath,
        canonical_repo: CanonicalRepoName,
        source: HostCanonicalRepositoryRouteSource,
    }
    let old = std::mem::size_of::<LegacyLayout>();
    let new = std::mem::size_of::<HostCanonicalRepositoryRoute>();
    let added = new
        .checked_sub(old)
        .expect("cached route cannot shrink original fields");
    println!("CANONICAL_ROUTE_LAYOUT legacy={old} cached={new} positive_delta={added}");
    assert!(added > 0 && added <= std::mem::size_of::<u64>());
    let route = generated(spec(false, false, false), mapping(2, false));
    let HostCanonicalRepositoryRouteSource::Generated(g) = &route.source else {
        unreachable!()
    };
    let owner = Arc::downgrade(&g.owner);
    let attrs = Arc::downgrade(&g.repo_spec.attributes);
    let mapping = Arc::downgrade(&g.mapping.0);
    assert_eq!(
        (
            owner.strong_count(),
            attrs.strong_count(),
            mapping.strong_count()
        ),
        (1, 1, 1)
    );
    let clone = route.clone();
    assert_eq!(route.cached_hash, clone.cached_hash);
    assert_eq!(
        (
            owner.strong_count(),
            attrs.strong_count(),
            mapping.strong_count()
        ),
        (2, 2, 2)
    );
    drop(route);
    assert!(owner.upgrade().is_some() && attrs.upgrade().is_some() && mapping.upgrade().is_some());
    drop(clone);
    assert!(owner.upgrade().is_none() && attrs.upgrade().is_none() && mapping.upgrade().is_none());
}
