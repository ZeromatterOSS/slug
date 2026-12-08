use std::mem::size_of;

use slug_build_api_v2::CallableSourceAuthorityData;
use slug_identity_v2::ApparentLabel;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;
use slug_identity_v2::RepositoryMapping;
use slug_identity_v2::RepositoryMappingId;

use super::*;

fn fixture() -> BzlLoadManifest {
    let mut manifest = super::super::tests::manifest("@@//pkg:source.bzl", [3; 32]);
    manifest.direct_children = Arc::from([manifest.root.clone()]);
    manifest
}

fn cost(manifest: &BzlLoadManifest) -> usize {
    let mut builder = PublishedValueArenaBuilder::new();
    convert(manifest, &mut builder, &mut 65536).unwrap();
    builder.charged_bytes()
}

// Observe the ordinary unprepared native binding path, not a second copy of
// the private authority layout formula. Row/name and reference costs stay
// independently admitted; the remaining delta is the native payload Q.
pub(super) fn native_cost(authority: &CallableSourceAuthority) -> usize {
    use slug_build_api_v2::published_value::PublishedCode;
    use slug_build_api_v2::published_value::PublishedNode;
    let mut builder = PublishedValueArenaBuilder::new();
    let node = builder.reserve().unwrap();
    let dependencies = builder.append_edges(&[]).unwrap();
    let before = builder.charged_bytes();
    builder
        .set_node(
            node,
            PublishedNode::Code(PublishedCode {
                source: authority.clone(),
                name: "source".into(),
                definition: slug_build_api_v2::CallableDefinitionSpan { start: 0, end: 1 },
                dependencies,
                globals: Arc::from([]),
            }),
        )
        .unwrap();
    let reference_bytes = PublishedValueArenaBuilder::source_reference_storage_bytes();
    builder.charged_bytes() - before - "source".len() - reference_bytes
}

#[test]
fn mapping_ids_in_each_source_position_refuse_before_conversion_clones() {
    let plain = fixture();
    let mapping = RepositoryMapping::new(RepositoryMappingId::new("m".repeat(257)).unwrap());
    let mapped = ApparentLabel::parse("//pkg:source.bzl")
        .unwrap()
        .resolve(&mapping);
    let plain_cost = cost(&plain);
    for slot in 0..3 {
        let mut changed = plain.clone();
        match slot {
            0 => changed.root.label = mapped.clone(),
            1 => {
                let mut child = changed.direct_children[0].clone();
                child.label = mapped.clone();
                changed.direct_children = Arc::from([child]);
            }
            _ => {
                let mut source = changed.reachable[0].clone();
                source.identity.label = mapped.clone();
                changed.reachable = Arc::from([source]);
            }
        }
        assert_eq!(
            cost(&changed) - plain_cost,
            mapping.id().retained_capacity_bytes()
        );
        for (manifest, succeeds) in [(&plain, true), (&changed, false)] {
            let mut builder = PublishedValueArenaBuilder::new();
            builder
                .charge_bytes(slug_build_api_v2::published_value::BYTE_LIMIT - plain_cost)
                .unwrap();
            let references = Arc::strong_count(&manifest.root.repository_mapping);
            let result = convert(manifest, &mut builder, &mut 65536);
            assert_eq!(result.is_ok(), succeeds, "source position {slot}");
            drop(result);
            assert_eq!(
                Arc::strong_count(&manifest.root.repository_mapping),
                references + usize::from(succeeds)
            );
            if !succeeds {
                assert!(builder.charge_bytes(0).is_err());
            }
            drop(builder);
            assert_eq!(
                Arc::strong_count(&manifest.root.repository_mapping),
                references
            );
        }
    }
}

#[test]
fn complete_authority_is_admitted_before_sharing_its_arrays() {
    let manifest = fixture();
    let bytes = cost(&manifest);
    let authority = convert(
        &manifest,
        &mut PublishedValueArenaBuilder::new(),
        &mut 65536,
    )
    .unwrap();
    assert!(Arc::ptr_eq(
        &authority.data().direct_children,
        &manifest.direct_children
    ));
    assert!(Arc::ptr_eq(
        &authority.data().reachable,
        &manifest.reachable
    ));
    let arrays = std::mem::size_of_val(authority.data().direct_children.as_ref())
        + std::mem::size_of_val(authority.data().reachable.as_ref());
    let allocation_floor = size_of::<CallableSourceAuthorityData>()
        + CallableSourceAuthority::storage_overhead_bytes()
        + 4 * size_of::<usize>()
        + arrays;
    assert!(bytes >= allocation_floor);
    for (allowance, succeeds) in [(bytes - 1, false), (bytes, true)] {
        let mut builder = PublishedValueArenaBuilder::new();
        builder
            .charge_bytes(slug_build_api_v2::published_value::BYTE_LIMIT - allowance)
            .unwrap();
        let references = Arc::strong_count(&manifest.root.repository_mapping);
        let result = convert(&manifest, &mut builder, &mut 65536);
        assert_eq!(result.is_ok(), succeeds);
        drop(result);
        assert_eq!(
            Arc::strong_count(&manifest.root.repository_mapping),
            references + usize::from(succeeds)
        );
        if !succeeds {
            assert!(builder.charge_bytes(0).is_err());
        }
        drop(builder);
        assert_eq!(
            Arc::strong_count(&manifest.root.repository_mapping),
            references
        );
    }
}

#[test]
fn private_source_envelope_is_prepaid_before_any_conversion_guard_clone() {
    let manifest = fixture();
    let full = cost(&manifest);
    let added = CallableSourceAuthority::storage_overhead_bytes() - 2 * size_of::<usize>();
    assert!(added >= size_of::<usize>());
    let references = Arc::strong_count(&manifest.root.repository_mapping);
    let mut builder = PublishedValueArenaBuilder::new();
    // The entire previous pre-copy allowance lacks the newly retained envelope.
    builder
        .charge_bytes(slug_build_api_v2::published_value::BYTE_LIMIT - (full - added))
        .unwrap();
    assert!(convert(&manifest, &mut builder, &mut 65536).is_err());
    assert_eq!(
        Arc::strong_count(&manifest.root.repository_mapping),
        references
    );
    assert!(builder.charge_bytes(0).is_err());
}

type Mapping = Arc<[(ApparentRepoName, CanonicalRepoName)]>;

fn mapping(entries: usize) -> Mapping {
    (0..entries)
        .map(|n| {
            (
                // Equal mappings keep the same capacity when cloned into separate slices.
                slug_identity_v2::ApparentRepoName::new(format!("apparent{n}").into_boxed_str())
                    .unwrap(),
                slug_identity_v2::CanonicalRepoName::new(format!("canonical{n}+")).unwrap(),
            )
        })
        .collect::<Vec<_>>()
        .into()
}
fn mapping_manifest(mapping: &Mapping) -> BzlLoadManifest {
    let mut value = super::super::tests::manifest("@@root//:source.bzl", [1; 32]);
    value.root.repository_mapping = mapping.clone();
    value.direct_children = Arc::from([value.root.clone()]);
    value.reachable = Arc::from([slug_loading_v2::BzlModuleSourceProvenance::new(
        value.root.clone(),
        [1; 32],
    )]);
    value
}
fn seal_source(
    mut builder: PublishedValueArenaBuilder,
    authority: CallableSourceAuthority,
) -> slug_build_api_v2::published_value::PublishedValueArena {
    use slug_build_api_v2::published_value::PublishedCode;
    use slug_build_api_v2::published_value::PublishedNode;
    let node = builder.reserve().unwrap();
    let dependencies = builder.append_edges(&[]).unwrap();
    builder
        .set_node(
            node,
            PublishedNode::Code(PublishedCode {
                source: authority,
                name: "source".into(),
                definition: slug_build_api_v2::CallableDefinitionSpan { start: 0, end: 1 },
                dependencies,
                globals: Arc::from([]),
            }),
        )
        .unwrap();
    let module = starlark::environment::Module::new();
    module.set_extra_value(
        module
            .heap()
            .alloc(starlark::values::tuple::AllocTuple(Vec::<
                starlark::values::Value<'_>,
            >::new())),
    );
    let frozen = module.freeze().unwrap();
    let originals = crate::analysis_value::published::StarlarkPublishedOriginals::new(
        frozen.owned_extra_value().unwrap(),
        builder.imports().to_vec().into(),
    )
    .unwrap();
    builder.seal(Arc::new(originals)).unwrap()
}

#[test]
fn borrowed_source_seals_and_imports_with_the_ordinary_source_shape() {
    let shared = mapping(8);
    let value = mapping_manifest(&shared);
    let mut builder = PublishedValueArenaBuilder::new();
    let authority = convert(&value, &mut builder, &mut 65536).unwrap();
    let ordinary = CallableSourceAuthority::new(authority.data().clone()).unwrap();
    assert_eq!(native_cost(&authority), native_cost(&ordinary));
    let reference = PublishedValueArenaBuilder::new();
    let actual = seal_source(builder, authority.clone());
    let baseline = seal_source(reference, ordinary.clone());
    assert_eq!(
        actual.shape().bytes,
        baseline.shape().bytes,
        "the prepared source retains the admitted native body"
    );
    assert_eq!(actual.sources(), baseline.sources());
    assert_eq!(actual.sources()[0], authority);
    assert_eq!(actual.shape().visits, baseline.shape().visits);
    let mut imported_actual = PublishedValueArenaBuilder::new();
    imported_actual.import(actual.clone()).unwrap();
    let paid_import = imported_actual.charged_bytes();
    assert!(paid_import >= actual.shape().bytes);
    let mut imported_baseline = PublishedValueArenaBuilder::new();
    imported_baseline.import(baseline.clone()).unwrap();
    assert_eq!(paid_import, imported_baseline.charged_bytes());
    let resealed_actual = seal_source(imported_actual, authority.clone());
    let resealed_baseline = seal_source(imported_baseline, ordinary);
    let shape = |shape: slug_build_api_v2::published_value::PublicationShape| {
        (
            shape.nodes,
            shape.edges,
            shape.bytes,
            shape.visits,
            shape.depth,
        )
    };
    assert_eq!(
        shape(resealed_actual.shape()),
        shape(resealed_baseline.shape())
    );
    assert_eq!(resealed_actual.sources(), resealed_baseline.sources());
    assert_eq!(
        shape(resealed_actual.imports()[0].shape()),
        shape(actual.shape())
    );
}

#[test]
fn borrowed_source_work_refusal_preserves_only_previously_admitted_guards() {
    let mapping = mapping(8);
    let weak = Arc::downgrade(&mapping);
    let value = mapping_manifest(&mapping);
    let mut control = PublishedValueArenaBuilder::new();
    drop(convert(&value, &mut control, &mut 65536).unwrap());
    let work = control.charged_visits();
    assert_eq!(work, 24);
    drop(control);

    let mut builder = PublishedValueArenaBuilder::new();
    let first = convert(&value, &mut builder, &mut 65536).unwrap();
    let before_reuse = builder.charged_visits();
    let repeated = convert(&value, &mut builder, &mut 65536).unwrap();
    let repeated_work = builder.charged_visits() - before_reuse;
    assert_eq!(repeated_work, work - mapping.len());
    assert_eq!(native_cost(&first), native_cost(&repeated));
    assert_eq!(first, repeated);

    let foreign = mapping_manifest(&mapping.to_vec().into());
    let before_foreign = builder.charged_visits();
    let equal = convert(&foreign, &mut builder, &mut 65536).unwrap();
    assert_eq!(builder.charged_visits() - before_foreign, work);
    assert_eq!(equal, first);

    let before = builder.charged_visits();
    for _ in before..slug_build_api_v2::published_value::NODE_LIMIT - repeated_work + 1 {
        builder.charge_visit().unwrap();
    }
    let references = Arc::strong_count(&mapping);
    assert!(convert(&value, &mut builder, &mut 65536).is_err());
    assert_eq!(Arc::strong_count(&mapping), references);
    assert!(builder.charge_visit().is_err());
    drop((mapping, value, first, repeated));
    assert!(weak.upgrade().is_some());
    drop(builder);
    assert!(weak.upgrade().is_none());
}
