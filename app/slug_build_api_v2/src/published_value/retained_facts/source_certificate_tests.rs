use super::*;

#[test]
fn one_paid_source_certificate_read_keeps_full_retained_count() {
    let authority = source(2048);
    let mut work = 0;
    let mut bytes = 0;
    let mut failed = false;
    let mut meter = Meter {
        work: &mut work,
        work_limit: NODE_LIMIT,
        bytes: &mut bytes,
        scratch: &mut 0,
        failed: &mut failed,
        retained: 0,
        source: 0,
        native: 0,
    };
    let mut sources = sources::LocalSources::new(1, &mut meter).unwrap();
    let table = 2 * (4 * (std::mem::size_of::<usize>() + 1) + 32);
    assert_eq!(*meter.scratch, table);
    assert_eq!(
        *meter.bytes - *meter.scratch,
        std::mem::size_of::<fxhash::FxHashSet<usize>>()
            + 3 * std::mem::size_of::<CallableSourceAuthority>(),
        "fixed header and all source handles remain retained"
    );
    // Exactly two remaining operations: incoming lookup and certificate read.
    *meter.work = NODE_LIMIT - 2;
    let scratch_bytes = *meter.bytes;
    sources.observe(&authority, &mut meter).unwrap();
    assert_eq!(*meter.work, NODE_LIMIT);
    assert_eq!(*meter.bytes - scratch_bytes, std::mem::size_of::<usize>());
    assert_eq!(
        *meter.scratch, table,
        "certificate and payload facts are not scratch"
    );
    assert_eq!(
        meter.retained,
        2 * (2048 + 1),
        "full original source payload, not the scalar work count"
    );
    assert_eq!(
        sources.values()[0].storage_identity(),
        authority.storage_identity()
    );
    assert_eq!(meter.source, authority.fact_count());
    assert_eq!(meter.native, 0);
    assert!(!*meter.failed);
}

#[test]
fn source_read_refusal_precedes_guard_clone_and_poisons_reuse() {
    let authority = source(4);
    // Independent work and byte refusal, after source-table scratch preflight.
    for bytes_limited in [false, true] {
        let mut work = 0;
        let mut bytes = 0;
        let mut failed = false;
        let mut meter = Meter {
            work: &mut work,
            work_limit: NODE_LIMIT,
            bytes: &mut bytes,
            scratch: &mut 0,
            failed: &mut failed,
            retained: 0,
            source: 0,
            native: 0,
        };
        let mut sources = sources::LocalSources::new(1, &mut meter).unwrap();
        if bytes_limited {
            *meter.bytes = BYTE_LIMIT - std::mem::size_of::<usize>() + 1;
        } else {
            *meter.work = NODE_LIMIT - 1;
        }
        assert!(sources.observe(&authority, &mut meter).is_err());
        assert!(*meter.failed);
        assert_eq!(meter.retained, 0);
        assert_eq!((meter.source, meter.native), (0, 0));
        assert!(
            sources.values().is_empty(),
            "failed read cannot retain a new source guard"
        );
        assert!(sources.observe(&authority, &mut meter).is_err());
        assert!(sources.values().is_empty());
    }
}

#[test]
fn sealed_source_count_survives_scalar_reuse_with_independent_import_work() {
    let authority = source(2048);
    let mut builder = PublishedValueArenaBuilder::new();
    code(&mut builder, authority.clone());
    let prior = seal(builder, 0);
    assert_eq!(prior.sources().len(), 1);
    assert_eq!(prior.sources()[0], authority);
    let full_facts = prior.0.local_shape.visits;
    assert_eq!(full_facts, authority.fact_count() + 4);
    // Two arena/registration visits, one source header and two backing probes.
    for remaining in [5, 4] {
        let mut imported = PublishedValueArenaBuilder::new();
        for _ in 0..NODE_LIMIT - remaining {
            imported.charge_visit().unwrap();
        }
        let result = imported.import(prior.clone());
        assert_eq!(result.is_ok(), remaining == 5);
        assert_eq!(imported.charged_visits(), NODE_LIMIT);
        assert_eq!(imported.import_visits, full_facts);
        assert_eq!(imported.cached_import_visits(), Some(full_facts - 2048));
        assert_eq!(imported.sources[0], authority);
        if remaining == 5 {
            assert_eq!(
                imported.complete_shape().unwrap().visits,
                NODE_LIMIT + full_facts
            );
        } else {
            assert!(imported.imports.is_empty());
            assert!(imported.charge_bytes(0).is_err());
        }
    }
}

#[test]
fn complete_large_source_seals_with_exact_scalar_read_work_allowance() {
    // The unchanged raw source walk takes seven operations. Consuming seal
    // also pays view setup, the row summary and its deferred bitmap word, and
    // the empty-backing length read.
    let mut probe = PublishedValueArenaBuilder::new();
    code(&mut probe, source(2048));
    let mut raw_work = 0;
    local_visits(
        &probe.rows,
        &probe.edges,
        &probe.slots,
        &probe.imports,
        0,
        0,
        &mut raw_work,
        &mut 0,
        &mut 0,
        &mut false,
    )
    .unwrap();
    assert_eq!(raw_work, 7);
    let mut setup_work = 0;
    super::prepare_checked_draft(&mut setup_work, NODE_LIMIT, &mut 0, &mut 0, &mut false).unwrap();
    assert_eq!(setup_work, 10);
    let backing_work = 3; // Source header, one descriptor read and one mapping read.
    let required = raw_work + setup_work + 3 + backing_work;
    assert_eq!(required, 23);
    for (remaining, succeeds) in [(required, true), (required - 1, false)] {
        let authority = source(2048);
        let mut builder = PublishedValueArenaBuilder::new();
        code(&mut builder, authority.clone());
        while builder.charged_visits() < NODE_LIMIT - remaining {
            builder.charge_visit().unwrap();
        }
        let result = builder.seal(Arc::new(Originals {
            count: 0,
            imports: vec![],
        }));
        assert_eq!(result.is_ok(), succeeds, "remaining seal work {remaining}");
        if let Ok(arena) = result {
            assert_eq!(arena.sources()[0], authority);
            assert_eq!(arena.0.local_shape.visits, authority.fact_count() + 4);
            assert_eq!(arena.shape().visits, arena.0.local_shape.visits - 2048);
        }
    }
}

#[test]
fn source_partition_counts_successful_actual_guard_bodies_and_preserves_foreign_equality() {
    let authority = source(2048);
    let foreign = source(2048);
    assert_eq!(authority, foreign);
    assert_ne!(authority.storage_identity(), foreign.storage_identity());
    let mut meter = Meter {
        work: &mut 0,
        work_limit: NODE_LIMIT,
        bytes: &mut 0,
        scratch: &mut 0,
        failed: &mut false,
        retained: 0,
        source: 0,
        native: 0,
    };
    let mut sources = sources::LocalSources::new(2, &mut meter).unwrap();
    sources.observe(&authority, &mut meter).unwrap();
    sources.observe(&authority, &mut meter).unwrap();
    assert_eq!(meter.source, authority.fact_count());
    sources.observe(&foreign, &mut meter).unwrap();
    assert_eq!(meter.source, 2 * authority.fact_count());
    assert_eq!(meter.retained, meter.source);
    assert_eq!(meter.native, 0);
    assert_eq!(*meter.work, 6); // Setup, two successful reads, and one alias lookup.
    assert_eq!(sources.values().len(), 2);
}

#[test]
fn retained_closures_pay_shared_source_backings_once_across_imports() {
    let authority = || {
        let mut data = source(128).data().clone();
        data.direct_children = Arc::from([data.root.clone()]);
        data.environment_bindings = Arc::from([crate::CallableEnvironmentBinding {
            global: "tool".into(),
            export: "tool_impl".into(),
            module: data.root.clone(),
        }]);
        CallableSourceAuthority::new(data).unwrap()
    };
    let original = authority();
    let shared = CallableSourceAuthority::new(original.data().clone()).unwrap();
    let mut data = original.data().clone();
    data.direct_children = data.direct_children.to_vec().into();
    data.environment_bindings = data.environment_bindings.to_vec().into();
    data.reachable = data.reachable.to_vec().into();
    let separate_descriptors = CallableSourceAuthority::new(data).unwrap();
    let foreign = authority();
    assert_eq!(original, shared);
    assert_eq!(original, separate_descriptors);
    assert_eq!(shared, foreign);
    assert_ne!(original.storage_identity(), shared.storage_identity());

    let arena = |source| {
        let mut builder = PublishedValueArenaBuilder::new();
        code(&mut builder, source);
        seal(builder, 0)
    };
    let repeated = arena(original.clone());
    let authority_facts = original.fact_count()
        - original.repeated_mapping_rows() as usize
        - original
            .mapping_backings()
            .map(|mapping| mapping.len())
            .sum::<usize>();
    let descriptor_facts = 5; // One child, three binding fields and one reachable module.
    let first = arena(original);
    let shared = arena(shared);
    let separate_descriptors = arena(separate_descriptors);
    let foreign = arena(foreign);
    assert_eq!(shared.0.local_shape.visits, foreign.0.local_shape.visits);

    let seal_with = |second: &PublishedValueArena| {
        let mut builder = PublishedValueArenaBuilder::new();
        builder.import(first.clone()).unwrap();
        builder.import(second.clone()).unwrap();
        seal(builder, 0)
    };
    let shared_seal = seal_with(&shared);
    let separate_seal = seal_with(&separate_descriptors);
    let foreign_seal = seal_with(&foreign);
    let repeated_seal = seal_with(&repeated);
    assert_eq!(shared_seal.imports().len(), 2);
    assert_eq!(
        foreign_seal.shape().visits - separate_seal.shape().visits,
        128
    );
    assert_eq!(
        separate_seal.shape().visits - shared_seal.shape().visits,
        descriptor_facts
    );
    assert_eq!(
        shared_seal.shape().visits - repeated_seal.shape().visits,
        authority_facts - descriptor_facts
    );
    assert_eq!(repeated_seal.imports().len(), 2);
    let body_bytes =
        std::mem::size_of_val(first.sources()[0].data().root.repository_mapping.as_ref());
    assert_eq!(
        foreign_seal.shape().bytes - shared_seal.shape().bytes,
        body_bytes
    );

    let owner_visits = |second: &PublishedValueArena| {
        let mut audit = PublishedValueArenaBuilder::new_strict_shared_audit();
        audit.audit_arena_closure(&first, 1).unwrap();
        audit.audit_arena_closure(second, 1).unwrap();
        audit
            .complete_owner_shape(&Part, &Part, 0)
            .unwrap()
            .shape
            .visits
    };
    assert_eq!(
        owner_visits(&foreign) - owner_visits(&separate_descriptors),
        128
    );
    assert_eq!(
        owner_visits(&separate_descriptors) - owner_visits(&shared),
        descriptor_facts
    );
    assert_eq!(
        owner_visits(&shared) - owner_visits(&repeated),
        authority_facts - descriptor_facts
    );
}

#[test]
fn imported_source_guard_has_no_local_mapping_byte_credit() {
    let authority = source(128);
    let mut leaf = PublishedValueArenaBuilder::new();
    code(&mut leaf, authority.clone());
    let leaf = seal(leaf, 0);
    let mut parent = PublishedValueArenaBuilder::new();
    parent.import(leaf.clone()).unwrap();
    code(&mut parent, authority);
    let parent = seal(parent, 0);
    assert!(leaf.0.source_body_paid.is_empty());
    assert_eq!(&*parent.0.source_body_paid, &[false]);
    for import_leaf_first in [false, true] {
        let mut consumer = PublishedValueArenaBuilder::new();
        if import_leaf_first {
            consumer.import(leaf.clone()).unwrap();
        }
        consumer.import(parent.clone()).unwrap();
        assert_eq!(
            consumer.import_bytes,
            parent.0.local_shape.bytes + leaf.shape().bytes
        );
    }
}
