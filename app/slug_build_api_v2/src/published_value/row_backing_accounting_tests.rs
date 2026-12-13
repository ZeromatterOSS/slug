use std::num::NonZeroU64;

use slug_identity_v2::CanonicalLabel;

use super::super::import_accounting::tests::finish;
use super::*;
use crate::AnalysisArtifact;
use crate::AnalysisDepset;
use crate::AnalysisValue;
use crate::DefaultInfo;
use crate::DepsetOrder;
use crate::RunfilesOccurrence;

fn files() -> AnalysisDepset {
    AnalysisDepset::new(
        DepsetOrder::Default,
        vec![AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse("@@//pkg:file").unwrap(),
        ))],
        Vec::new(),
    )
    .unwrap()
}

fn row(builder: &mut PublishedValueArenaBuilder, node: PublishedNode) -> PublishedNodeId {
    let id = builder.reserve().unwrap();
    builder.set_node(id, node).unwrap();
    builder
        .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
        .unwrap();
    id
}

fn file_store_backings(backings: &RowBackings) -> usize {
    backings
        .entries
        .iter()
        .filter(|entry| entry.body.kind == RowBackingKind::FileStore)
        .count()
        + backings
            .backing_words
            .iter()
            .filter(|(key, _)| key.kind == BackingWordKind::FileStore)
            .map(|(_, bits)| bits.count_ones() as usize)
            .sum::<usize>()
}

#[test]
fn sealing_packed_backings_transfers_the_dense_words() {
    let mut builder = PublishedValueArenaBuilder::new();
    let word = |index, bit| {
        backing_bit(
            (0, index * u64::BITS + bit),
            BackingWordKind::ArtifactOutput,
            1,
        )
    };
    for block in 0..8 {
        builder.index_backing_word(word(block, 0)).unwrap();
    }
    let work = builder.charged_visits();
    builder.index_backing_word(word(0, 0)).unwrap();
    assert_eq!(builder.charged_visits(), work);
    builder.index_backing_word(word(8, 0)).unwrap();
    let allocation = builder.local_row_backings.proofs.backing_words.as_ptr();
    builder.visits = NODE_LIMIT;
    builder.index_backing_word(word(7, 1)).unwrap();
    builder.index_backing_word(word(0, 1)).unwrap();
    let words = builder.finish_row_backings();
    assert_eq!(builder.charged_visits(), NODE_LIMIT);
    assert!(builder.local_row_backings.backing_word_index.is_empty());
    assert_eq!(words.backing_words.as_ptr(), allocation);
    assert_eq!(words.repeated_visits, 1);
    assert_eq!(words.backing_words.len(), 9);
    for block in 0..9 {
        let expected = if matches!(block, 0 | 7) { 3 } else { 1 };
        assert_eq!(
            words.backing_words[block],
            (word(block as u32, 0).0, expected)
        );
    }
}

#[test]
fn packed_identity_word_charges_bytes_for_each_new_bit() {
    let mut builder = PublishedValueArenaBuilder::new();
    let first = backing_bit((0, 1), BackingWordKind::ProviderIdentity, 1);
    let second = backing_bit((0, 2), BackingWordKind::ProviderIdentity, 1);
    builder.index_backing_word_with_bytes(first, 17).unwrap();
    let before = builder.charged_bytes();
    builder.index_backing_word_with_bytes(first, 17).unwrap();
    assert_eq!(builder.charged_bytes(), before);
    builder.index_backing_word_with_bytes(second, 53).unwrap();
    assert_eq!(builder.charged_bytes(), before + 53);
    let rows = builder.finish_row_backings();
    assert_eq!(rows.backing_words, [(first.0, first.1 | second.1)]);
    assert_eq!(rows.repeated_visits, 1);
}

#[test]
fn a_sealed_closure_keeps_addressed_imports_and_owner_guards() {
    #[derive(Debug, allocative::Allocative)]
    struct OwnerInput(Vec<PublishedValueArena>);
    impl StructuralFunctionOwnerPart for OwnerInput {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn eq_part(&self, other: &dyn StructuralFunctionOwnerPart) -> bool {
            other
                .as_any()
                .downcast_ref::<Self>()
                .is_some_and(|other| self.0.len() == other.0.len())
        }
        fn hash_part(&self, state: &mut dyn std::hash::Hasher) {
            state.write_usize(self.0.len());
        }
        fn retained_bytes(&self) -> usize {
            size_of::<Self>() + self.0.capacity() * size_of::<PublishedValueArena>()
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &self.0
        }
    }

    let hidden = finish(PublishedValueArenaBuilder::new()).unwrap();
    let owner = FunctionEvaluationOwner::new(
        FunctionOwnerDomain::ConfiguredRule,
        Arc::new(OwnerInput(Vec::new())),
        Arc::new(OwnerInput(vec![hidden.clone()])),
    )
    .unwrap();
    let mut sibling = PublishedValueArenaBuilder::new();
    sibling.track_regional_row_overlaps();
    sibling.keep_region_row_backing_index = true;
    sibling.audit_owner_shape(&owner).unwrap();
    let prepared = sibling.prepare_for_originals(0, 0).unwrap();
    let index = prepared.region_row_backing_index.clone().unwrap();
    let sibling = prepared
        .bind(Arc::new(EmptyRegionOriginals(Arc::from([]))))
        .unwrap();
    let direct = finish(PublishedValueArenaBuilder::new()).unwrap();
    let build = |seed: bool| {
        let mut child = PublishedValueArenaBuilder::new();
        child.track_regional_row_overlaps();
        child.register_import(&direct).unwrap();
        child.register_import(&sibling).unwrap();
        if seed {
            child.audit_first_regional_import(&sibling, &index).unwrap();
            assert!(
                child
                    .inherited_guard(ClosureKey::Arena(&hidden.identity()))
                    .unwrap()
            );
            assert!(
                child
                    .inherited_guard(ClosureKey::Owner(owner.storage_identity()))
                    .unwrap()
            );
        } else {
            child.audit_arena_closure(&sibling, 0).unwrap();
        }
        child.audit_arena_closure(&direct, 0).unwrap();
        child.audit_owner_shape(&owner).unwrap();
        child.audit_owner_shape(&owner).unwrap();
        child.prepare_for_originals(0, 0).unwrap()
    };
    let regular = build(false);
    let borrowed = build(true);
    let imports = |draft: &PreparedPublishedValueArena| {
        draft
            .imported_arenas()
            .iter()
            .map(PublishedValueArena::identity)
            .collect::<Vec<_>>()
    };
    let expected = [direct.identity(), sibling.identity()];
    assert_eq!(imports(&borrowed), expected);
    assert_eq!(imports(&regular), expected);
    assert_eq!(borrowed.storage.owners.len(), 1);
    assert_eq!(
        borrowed.storage.owners[0]
            .imported_arenas()
            .next()
            .unwrap()
            .identity(),
        hidden.identity()
    );
    assert_eq!(borrowed.storage.shape.visits, regular.storage.shape.visits);
}

#[derive(Debug)]
struct EmptyRegionOriginals(Arc<[PublishedValueArena]>);
impl PublishedOriginalBinding for EmptyRegionOriginals {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn root_count(&self) -> usize {
        0
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &self.0
    }
}

#[test]
fn regional_overlap_uses_the_admitted_row_proof_in_either_order() {
    let files = files();
    let install = |draft: &mut PublishedValueArenaBuilder| {
        let atom = draft.depset_atom_borrowed(&files).unwrap();
        row(draft, PublishedNode::Native(atom));
    };
    let mut imported = PublishedValueArenaBuilder::new();
    install(&mut imported);
    let imported = finish(imported).unwrap();
    let build = |regional: bool, local_first: bool| {
        let mut draft = PublishedValueArenaBuilder::new();
        if regional {
            draft.track_regional_row_overlaps();
        }
        if local_first {
            install(&mut draft);
        }
        draft.import(imported.clone()).unwrap();
        if !local_first {
            install(&mut draft);
        }
        draft.prepare_for_originals(1, 1).unwrap()
    };
    for local_first in [false, true] {
        let baseline = build(false, local_first);
        let region = build(true, local_first);
        assert_eq!(region.storage.shape.visits, baseline.storage.shape.visits);
        assert_eq!(
            region.storage.local_shape.visits,
            baseline.storage.local_shape.visits
        );
        assert!(region.preparation_cost.0 < baseline.preparation_cost.0);
    }
}

#[test]
fn a_sealed_sibling_row_union_matches_aliases_through_an_inherited_proof() {
    let local_files = files();
    let install = |draft: &mut PublishedValueArenaBuilder| {
        let atom = draft.depset_atom_borrowed(&local_files).unwrap();
        row(draft, PublishedNode::Native(atom));
    };
    let mut leaf = PublishedValueArenaBuilder::new();
    for n in 0..8 {
        let label = CanonicalLabel::parse(&format!("@@//pkg:file{n}")).unwrap();
        let atom = leaf
            .native_atom(AnalysisValue::artifact(AnalysisArtifact::Source(label)))
            .unwrap();
        row(&mut leaf, PublishedNode::Native(atom));
    }
    install(&mut leaf);
    let leaf = finish(leaf).unwrap();
    let bind = |prepared: PreparedPublishedValueArena, count| {
        #[derive(Debug)]
        struct Originals(usize, Arc<[PublishedValueArena]>);
        impl PublishedOriginalBinding for Originals {
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
            fn root_count(&self) -> usize {
                self.0
            }
            fn imported_arenas(&self) -> &[PublishedValueArena] {
                &self.1
            }
        }
        let imports = prepared.imported_arenas();
        prepared.bind(Arc::new(Originals(count, imports))).unwrap()
    };
    let mut middle = PublishedValueArenaBuilder::new();
    middle.track_regional_row_overlaps();
    middle.keep_region_row_backing_index = true;
    middle.import(leaf).unwrap();
    install(&mut middle);
    let middle = middle.prepare_for_originals(1, 1).unwrap();
    let middle_index = middle.region_row_backing_index.clone().unwrap();
    let middle = bind(middle, 1);

    let mut normal = PublishedValueArenaBuilder::new();
    normal.track_regional_row_overlaps();
    normal.import(middle.clone()).unwrap();
    let mut sibling = PublishedValueArenaBuilder::new();
    sibling.track_regional_row_overlaps();
    sibling.keep_region_row_backing_index = true;
    sibling.register_import(&middle).unwrap();
    sibling
        .audit_first_regional_import(&middle, &middle_index)
        .unwrap();
    assert!(sibling.charged_visits() < normal.charged_visits());
    assert_eq!(
        sibling.checked_cached_visits(),
        normal.checked_cached_visits()
    );
    let sibling = sibling.prepare_for_originals(0, 0).unwrap();
    let sibling_index = sibling.region_row_backing_index.clone().unwrap();
    let sibling = bind(sibling, 0);

    let mut reuse = PublishedValueArenaBuilder::new();
    reuse.track_regional_row_overlaps();
    reuse.register_import(&sibling).unwrap();
    reuse
        .audit_first_regional_import(&sibling, &sibling_index)
        .unwrap();
    reuse
        .import(finish(PublishedValueArenaBuilder::new()).unwrap())
        .unwrap();
    let facts = reuse.checked_cached_visits();
    let before = reuse.charged_visits();
    let before_memos = reuse.retained_backings.inherited_arena_memos;
    reuse.audit_prepaid_arena_closure(&middle).unwrap();
    let found = reuse.charged_visits();
    assert_eq!(found - before, 1);
    reuse.audit_prepaid_arena_closure(&middle).unwrap();
    assert_eq!(reuse.charged_visits() - found, 1);
    assert_eq!(
        reuse.retained_backings.inherited_arena_memos - before_memos,
        1
    );
    let foreign = finish(PublishedValueArenaBuilder::new()).unwrap();
    let admitted_edges = reuse.owner_edges;
    assert!(matches!(
        reuse.audit_prepaid_arena_closure(&foreign),
        Err(PublishedValueError::Invalid("unpaid regional arena"))
    ));
    assert_eq!(reuse.owner_edges, admitted_edges);
    assert_eq!(reuse.checked_cached_visits(), facts);

    let build = |seed: bool| {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.track_regional_row_overlaps();
        draft.register_import(&sibling).unwrap();
        if seed {
            draft
                .audit_first_regional_import(&sibling, &sibling_index)
                .unwrap();
        } else {
            draft.audit_arena_closure(&sibling, 0).unwrap();
        }
        install(&mut draft);
        draft.prepare_for_originals(1, 1).unwrap()
    };
    let expected = build(false);
    let seeded = build(true);
    assert_eq!(seeded.storage.shape.visits, expected.storage.shape.visits);
    assert!(seeded.preparation_cost.0 < expected.preparation_cost.0);

    // Borrowing the first pair of filters needs no visits. A deeper fold
    // can omit the filter and still retain the inherited exact index.
    let mut limited = PublishedValueArenaBuilder::new();
    limited.track_regional_row_overlaps();
    limited.keep_region_row_backing_index = true;
    limited.register_import(&sibling).unwrap();
    limited
        .audit_first_regional_import(&sibling, &sibling_index)
        .unwrap();
    install(&mut limited);
    let rows = limited.finish_row_backings();
    limited.visits = NODE_LIMIT;
    let index = limited
        .take_region_row_backing_index(&rows)
        .unwrap()
        .unwrap();
    assert!(matches!(index.presence, ProofMembership::Union(_)));
    assert!(index.closure_presence.is_none());
    assert!(index.previous.is_some());
    let mut mask = ProofPresence::default();
    mask.add(RowFingerprint::new(37, RowBackingKind::FileStore));
    let folded = limited
        .merge_proof_presence(ProofMembership::Filter(Arc::new(mask)), &index.presence)
        .unwrap();
    assert!(matches!(folded, ProofMembership::Unavailable));
    assert_eq!(limited.charged_visits(), NODE_LIMIT);
}

#[test]
fn regional_membership_borrows_the_denser_prior_filter() {
    let sparse_row = RowFingerprint([(32, 1), (72, 2)]);
    let dense_rows = [
        RowFingerprint([(64, 1), (65, 2)]),
        RowFingerprint([(128, 1), (129, 2)]),
    ];
    let local_row = RowFingerprint([(192, 1), (193, 2)]);
    let mut sparse = ProofPresence::default();
    sparse.add(sparse_row);
    let sparse = Arc::new(sparse);
    let mut dense = ProofPresence::default();
    for row in dense_rows {
        dense.add(row);
    }
    let dense = Arc::new(dense);

    for prior in [
        [sparse.clone(), dense.clone()],
        [dense.clone(), sparse.clone()],
    ] {
        let mut local = ProofPresence::default();
        local.add(local_row);
        let mut builder = PublishedValueArenaBuilder::new();
        builder.visits = NODE_LIMIT - 2;
        let previous = ProofMembership::Union(prior);
        let merged = builder
            .merge_proof_presence(ProofMembership::Filter(Arc::new(local)), &previous)
            .unwrap();

        assert_eq!(builder.charged_visits(), NODE_LIMIT);
        let [folded, retained] = merged.filters() else {
            panic!("the sparser filter fits the remaining visit budget");
        };
        assert!(Arc::ptr_eq(retained, &dense));
        assert!(folded.might_contain(sparse_row));
        assert!(folded.might_contain(local_row));
        for row in dense_rows {
            assert!(merged.might_contain(row));
        }
    }
}

#[test]
fn reuses_interleaved_local_proofs_with_exact_body_checks() {
    let mut builder = PublishedValueArenaBuilder::new();
    builder.track_regional_row_overlaps();
    let provider = RowBackingKind::ProviderIdentity;
    for key in [8, 16, 24] {
        builder
            .index_row_backing(RowBacking::new(key, provider, 1))
            .unwrap();
    }
    let before = builder.charged_visits();
    for key in [8, 16, 24, 8] {
        builder
            .index_row_backing(RowBacking::new(key, provider, 1))
            .unwrap();
    }
    assert_eq!(builder.charged_visits(), before);
    assert!(matches!(
        builder.index_row_backing(RowBacking::new(8, provider, 2)),
        Err(PublishedValueError::Invalid(
            "local row backing certificate"
        ))
    ));
    let rows = builder.finish_row_backings();
    assert_eq!(rows.entries.len(), 3);
    assert_eq!(rows.repeated_visits, 4);
}

#[test]
fn regional_membership_allocation_is_optional_scratch() {
    let mut builder = PublishedValueArenaBuilder::new();
    builder.track_regional_row_overlaps();
    builder.keep_region_row_backing_index = true;
    builder.bytes = BYTE_LIMIT;
    let row = RowBacking::new(1, RowBackingKind::ArtifactOutput, 1);
    builder.record_regional_row_presence(&row).unwrap();
    assert!(matches!(
        builder.local_row_backings.presence,
        ProofMembership::Unavailable
    ));
    assert!(!builder.failed_budget);
}

#[test]
fn regional_row_fingerprint_spreads_aligned_allocations() {
    let mut filter = ProofPresence::default();
    let kind = RowBackingKind::SourceArtifact;
    let address = |index: usize| 0x3712_0000 + index * 64;
    for index in 0..800 {
        filter.add(RowFingerprint::new(address(index), kind));
    }
    for index in 0..800 {
        assert!(filter.might_contain(RowFingerprint::new(address(index), kind)));
    }
    let absent = 800..7200;
    let rejected = absent
        .filter(|&index| !filter.might_contain(RowFingerprint::new(address(index), kind)))
        .count();
    assert!(
        rejected > 5400,
        "the filter rejected {rejected} absent aligned addresses"
    );
}

#[test]
fn inherited_row_miss_can_exclude_the_rest_of_the_index_chain() {
    let row = RowBacking::new(37, RowBackingKind::FileStore, 1);
    let index = |presence, previous| ImportedRowIndex {
        arena: None,
        lookup: Arc::new(RegionRowBackingIndex {
            index: RowBackingIndex::default(),
            closure: None,
            coverage: 0,
            paid_prefix_bytes: 0,
            presence,
            allocation_presence: ProofMembership::Unavailable,
            closure_presence: None,
            previous,
        }),
        full_closure: true,
    };
    let mut head = ProofPresence::default();
    head.add(RowFingerprint::new(row.key, row.body.kind));
    let mut builder = PublishedValueArenaBuilder::new();
    builder.retained_backings.first_row_index = Some(index(
        ProofMembership::Filter(Arc::new(head)),
        Some(index(ProofMembership::Empty, None)),
    ));
    builder.visits = NODE_LIMIT;
    assert!(!builder.matches_previous_regional_row(&row, false).unwrap());
    assert_eq!(builder.charged_visits(), NODE_LIMIT);
    assert!(!builder.failed_budget);
}

#[test]
fn inherited_guard_misses_can_exclude_the_rest_of_the_index_chain() {
    let arena = finish(PublishedValueArenaBuilder::new()).unwrap();
    let index = |closure_presence, previous| ImportedRowIndex {
        arena: None,
        lookup: Arc::new(RegionRowBackingIndex {
            index: RowBackingIndex::default(),
            closure: Some(PublishedValueArenaBuilder::new().freeze_region_closure_index(None)),
            coverage: 0,
            paid_prefix_bytes: 0,
            presence: ProofMembership::Empty,
            allocation_presence: ProofMembership::Unavailable,
            closure_presence,
            previous,
        }),
        full_closure: true,
    };
    let tail = index(Some(ClosurePresence::default()), None);
    let mut builder = PublishedValueArenaBuilder::new();
    builder.retained_backings.first_row_index = Some(index(None, Some(tail)));
    builder.visits = NODE_LIMIT;
    for key in [
        ClosureKey::Arena(&arena.identity()),
        ClosureKey::Owner(1),
        ClosureKey::Shared(1),
        ClosureKey::Source(1),
    ] {
        assert!(!builder.inherited_guard(key).unwrap());
    }
    assert_eq!(builder.charged_visits(), NODE_LIMIT);
    assert!(!builder.failed_budget);
}

#[test]
fn merged_guard_membership_keeps_shared_and_source_proofs_reachable() {
    #[derive(Debug, Allocative)]
    struct Shared;
    impl ImmutablePublicationInput for Shared {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn retained_shape(&self) -> PublicationShape {
            PublicationShape {
                bytes: 1,
                visits: 1,
                ..PublicationShape::default()
            }
        }
    }

    let shared = SharedPublicationInput::new(Arc::new(Shared));
    let source = retained_facts::tests::source(1);
    let new_draft = || {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.keep_region_row_backing_index = true;
        draft.track_regional_row_overlaps();
        draft
    };
    let seal = |mut draft: PublishedValueArenaBuilder| ImportedRowIndex {
        arena: None,
        lookup: draft.finish_regional_import_seed().unwrap().unwrap(),
        full_closure: true,
    };

    let mut tail = new_draft();
    tail.audit_shared_input(&shared, 0).unwrap();
    tail.admit_row_source(&source, None).unwrap();
    let mut head = new_draft();
    head.retained_backings.first_row_index = Some(seal(tail));
    let arena = finish(PublishedValueArenaBuilder::new()).unwrap();
    head.audit_arena_closure(&arena, 0).unwrap();
    let mut reader = PublishedValueArenaBuilder::new();
    reader.retained_backings.first_row_index = Some(seal(head));
    // The head has an arena guard and no guards of either queried kind.
    // Each encounter can use the inherited table with no extra probe.
    reader.visits = NODE_LIMIT;
    for key in [
        ClosureKey::Shared(shared.storage_identity()),
        ClosureKey::Source(source.storage_identity()),
    ] {
        assert!(reader.inherited_guard(key).unwrap());
    }
    assert_eq!(reader.charged_visits(), NODE_LIMIT);
}

#[test]
fn sealed_source_guard_lends_the_same_mapping_memo_as_a_walked_import() {
    use retained_facts::tests::code;
    use retained_facts::tests::source;

    let authority = source(128);
    let mut seed = PublishedValueArenaBuilder::new();
    seed.keep_region_row_backing_index = true;
    seed.track_regional_row_overlaps();
    code(&mut seed, authority.clone());
    let seed = finish(seed).unwrap();
    let index = seed.0.sealed_row_index.clone().unwrap().owned_proof();
    let mut repeated = PublishedValueArenaBuilder::new();
    code(&mut repeated, authority.clone());
    let repeated = finish(repeated).unwrap();

    let audit = |borrow_seed| {
        let mut reader = PublishedValueArenaBuilder::new();
        reader.track_regional_row_overlaps();
        reader.register_import(&seed).unwrap();
        if borrow_seed {
            reader.audit_first_regional_import(&seed, &index).unwrap();
        } else {
            reader.audit_arena_closure(&seed, 0).unwrap();
        }
        reader.register_import(&repeated).unwrap();
        let before = reader.charged_visits();
        reader.audit_arena_closure(&repeated, 0).unwrap();
        let work = reader.charged_visits() - before;
        let import_facts = reader.cached_import_visits();
        let import_bytes = reader.import_bytes;
        code(&mut reader, authority.clone());
        let arena = finish(reader).unwrap();
        assert_eq!(&*arena.0.source_body_paid, &[false]);
        (work, import_facts, import_bytes, arena.shape().visits)
    };
    assert_eq!(audit(true), audit(false));
}

#[test]
fn repeated_import_reuses_an_inherited_row_already_found_in_this_region() {
    let mut base = PublishedValueArenaBuilder::new();
    base.track_regional_row_overlaps();
    base.keep_region_row_backing_index = true;
    let value = AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//pkg:base").unwrap(),
    ));
    let node = base.reserve().unwrap();
    base.set_source_artifact(node, &value).unwrap();
    base.set_original_slot(node, PublishedRootSlot::new(0).unwrap())
        .unwrap();
    let base = finish(base).unwrap();
    let base_index = base
        .0
        .sealed_row_index
        .as_ref()
        .unwrap()
        .clone()
        .owned_proof();

    let mut middle = PublishedValueArenaBuilder::new();
    middle.track_regional_row_overlaps();
    middle.keep_region_row_backing_index = true;
    middle.register_import(&base).unwrap();
    middle
        .audit_first_regional_import(&base, &base_index)
        .unwrap();
    let middle = finish(middle).unwrap();
    let middle_index = middle
        .0
        .sealed_row_index
        .as_ref()
        .unwrap()
        .clone()
        .owned_proof();

    let mut child = PublishedValueArenaBuilder::new();
    child.track_regional_row_overlaps();
    child.register_import(&middle).unwrap();
    child
        .audit_first_regional_import(&middle, &middle_index)
        .unwrap();
    let distinct = AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//pkg:distinct").unwrap(),
    ));
    child
        .register_regional_import_row(&RowBacking::source_artifact(&distinct).unwrap().0)
        .unwrap();
    let (inherited, _, _) = RowBacking::source_artifact(&value).unwrap();
    let before = child.charged_visits();
    assert!(matches!(
        child.register_regional_import_row(&inherited).unwrap(),
        Some(RegionalImportRow::Repeated)
    ));
    assert_eq!(child.charged_visits(), before + 1);
    child.visits = NODE_LIMIT;
    assert!(matches!(
        child.register_regional_import_row(&inherited).unwrap(),
        Some(RegionalImportRow::Repeated)
    ));
    assert!(!child.failed_budget);
}

#[test]
fn packed_source_absence_skips_the_inherited_word_chain() {
    let first_scope = crate::SourceArtifactOrdinals::default();
    let second_scope = crate::SourceArtifactOrdinals::default();
    let make_file = |scope| {
        AnalysisValue::native_source_artifact(
            CanonicalLabel::parse("@@//pkg:file").unwrap(),
            Some(scope),
        )
    };
    let first = make_file(&first_scope);
    let second = make_file(&second_scope);
    let install = |draft: &mut PublishedValueArenaBuilder, file| {
        let node = draft.reserve().unwrap();
        draft.set_source_artifact(node, file).unwrap();
        draft
            .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
            .unwrap();
    };
    let builder = || {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.track_regional_row_overlaps();
        draft.keep_region_row_backing_index = true;
        draft
    };
    let seed = |draft: &mut PublishedValueArenaBuilder, arena: &PublishedValueArena| {
        let proof = arena
            .0
            .sealed_row_index
            .as_ref()
            .unwrap()
            .clone()
            .owned_proof();
        draft.register_import(arena).unwrap();
        draft.audit_first_regional_import(arena, &proof).unwrap();
        proof
    };

    let mut base = builder();
    install(&mut base, &first);
    let ordinary = AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//pkg:ordinary").unwrap(),
    ));
    install(&mut base, &ordinary);
    let base = finish(base).unwrap();
    let mut middle = builder();
    seed(&mut middle, &base);
    install(&mut middle, &second);
    let middle = finish(middle).unwrap();
    let mut reader = builder();
    reader.keep_region_row_backing_index = false;
    let proof = seed(&mut reader, &middle);
    let mut words = BackingWords::with_capacity_and_hasher(4, Default::default());
    let (key, bits) = RowBacking::source_artifact(&first)
        .unwrap()
        .2
        .artifact
        .unwrap();
    assert_ne!(proof.previous.as_ref().unwrap().lookup.coverage(), 0);
    assert!(proof.might_contain_backing(RowFingerprint::backing_word(key)));
    assert_eq!(
        reader.merge_imported_word(&mut words, key, bits).unwrap(),
        bits.count_ones()
    );

    let absent = (1..64)
        .map(|offset| BackingWordKey {
            word: key.word + offset,
            ..key
        })
        .find(|key| !proof.might_contain_backing(RowFingerprint::backing_word(*key)))
        .unwrap();
    reader.visits = NODE_LIMIT - 1;
    assert_eq!(
        reader.merge_imported_word(&mut words, absent, 1).unwrap(),
        0
    );
    assert_eq!(reader.charged_visits(), NODE_LIMIT);
}

#[test]
fn pooled_source_target_names_compose_across_sealed_predecessors() {
    let names = slug_identity_v2::SourceTargetNames::new(64, 8192);
    let install = |draft: &mut PublishedValueArenaBuilder, label: &str, pool| {
        let label = CanonicalLabel::parse(label).unwrap();
        let label = if pool {
            label.with_target(names.share(label.target()).unwrap())
        } else {
            label
        };
        let node = draft.reserve().unwrap();
        let value = AnalysisValue::artifact(AnalysisArtifact::Source(label));
        draft.set_source_artifact(node, &value).unwrap();
        draft
            .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
            .unwrap();
    };
    let builder = || {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.track_regional_row_overlaps();
        draft.keep_region_row_backing_index = true;
        draft
    };
    let add_seed = |draft: &mut PublishedValueArenaBuilder, arena: &PublishedValueArena| {
        let index = arena
            .0
            .sealed_row_index
            .as_ref()
            .unwrap()
            .clone()
            .owned_proof();
        draft.register_import(arena).unwrap();
        draft.audit_first_regional_import(arena, &index).unwrap();
    };
    let build = |pool: bool, seeded: bool| {
        let mut leaf = builder();
        install(&mut leaf, "@@one//:src/lib.rs", pool);
        let leaf = finish(leaf).unwrap();
        let mut middle = builder();
        if seeded {
            add_seed(&mut middle, &leaf);
        } else {
            middle.import(leaf).unwrap();
        }
        install(&mut middle, "@@two//:src/main.rs", pool);
        let middle = finish(middle).unwrap();
        let mut sink = builder();
        if seeded {
            add_seed(&mut sink, &middle);
        } else {
            sink.import(middle).unwrap();
        }
        let mut sibling = builder();
        install(&mut sibling, "@@three//:src/lib.rs", pool);
        install(&mut sibling, "@@four//:src/main.rs", pool);
        sink.import(finish(sibling).unwrap()).unwrap();
        finish(sink).unwrap().shape().visits
    };
    let plain = build(false, false);
    assert_eq!(build(true, false), plain - 2);
    assert_eq!(build(true, true), plain - 2);
}

#[test]
fn source_arenas_share_only_guarded_package_text() {
    let source = |owner: &slug_identity_v2::PackageIdentifier, name: &str, share: bool| {
        let mut label = CanonicalLabel::parse(&format!("{owner}:{name}")).unwrap();
        if share {
            label.share_package_backing(owner);
        }
        let value = AnalysisValue::artifact(AnalysisArtifact::Source(label));
        let mut draft = PublishedValueArenaBuilder::new();
        let node = draft.reserve().unwrap();
        draft.set_source_artifact(node, &value).unwrap();
        draft
            .set_original_slot(node, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        finish(draft).unwrap()
    };
    for (package, saved) in [("", 1), ("src/core", 2)] {
        let owner = slug_identity_v2::PackageIdentifier::parse_bazel_package_identifier(&format!(
            "@@project+//{package}"
        ))
        .unwrap();
        let left = source(&owner, "one", true);
        let shared = source(&owner, "two", true);
        let distinct = source(&owner, "two", false);
        assert_eq!(shared.shape().visits, distinct.shape().visits);
        let compose = |right| {
            let mut draft = PublishedValueArenaBuilder::new();
            draft.import(left.clone()).unwrap();
            draft.import(right).unwrap();
            finish(draft).unwrap().shape()
        };
        let shared = compose(shared);
        let distinct = compose(distinct);
        assert_eq!(shared.nodes, distinct.nodes);
        assert_eq!(shared.edges, distinct.edges);
        assert_eq!(shared.visits + saved, distinct.visits);
    }
}

#[test]
fn sealed_providers_share_the_descriptor_and_keep_each_row_paid() {
    let mut b = PublishedValueArenaBuilder::new();
    let new_identity =
        || crate::ProviderIdentity::user(crate::ProviderId::new("//pkg:defs.bzl", "Info").unwrap());
    let identity = new_identity();
    for (identity, has_schema) in [
        (identity.clone(), false),
        (identity, true),
        (new_identity(), false),
    ] {
        let values = b.append_edges(&[]).unwrap();
        row(
            &mut b,
            PublishedNode::Provider(PublishedProvider {
                identity: identity.into(),
                has_schema,
                names: Arc::<[_]>::from([]).into(),
                values,
                files_to_run: None,
            }),
        );
    }
    let arena = finish(b).unwrap();
    let rows = arena.local_nodes().map(|(_, row)| row).collect::<Vec<_>>();
    let [
        PublishedNode::Provider(first),
        PublishedNode::Provider(second),
        PublishedNode::Provider(other),
    ] = rows.as_slice()
    else {
        panic!("expected the three installed provider rows");
    };
    assert_eq!(first.identity, second.identity);
    assert_eq!(first.identity, other.identity);
    assert_ne!(first.has_schema, second.has_schema);
    let [first_id, second_id, other_id] =
        [first, second, other].map(|row| row.identity.as_ref().user_id().unwrap());
    assert_eq!(first_id.cmp(other_id), std::cmp::Ordering::Equal);
    assert_eq!(fxhash::hash64(first_id), fxhash::hash64(other_id));
    assert_eq!(first_id.backing_ordinal(), second_id.backing_ordinal());
    assert_ne!(first_id.backing_ordinal(), other_id.backing_ordinal());
    assert_eq!(arena.0.local_shape.visits - arena.shape().visits, 1);
    assert!(arena.0.row_backings.entries.is_empty());
    let count = arena
        .0
        .row_backings
        .backing_words
        .iter()
        .map(|(key, mask)| {
            assert_eq!(key.kind, BackingWordKind::ProviderIdentity);
            mask.count_ones()
        })
        .sum::<u32>();
    assert_eq!(count, 2);
}

#[test]
fn constructors_and_instances_share_their_exact_provider_backing_across_imports() {
    let id = || crate::ProviderId::new("//pkg:defs.bzl", "Info").unwrap();
    let shared_id = id();
    let constructor = {
        let mut draft = PublishedValueArenaBuilder::new();
        row(
            &mut draft,
            PublishedNode::ProviderConstructor(PublishedProviderConstructor {
                id: shared_id.clone(),
                schema: PublishedProviderSchema::Schemaless,
                init: None,
            }),
        );
        finish(draft).unwrap()
    };
    let instance = |identity| {
        let mut draft = PublishedValueArenaBuilder::new();
        let values = draft.append_edges(&[]).unwrap();
        row(
            &mut draft,
            PublishedNode::Provider(PublishedProvider {
                identity: crate::ProviderIdentity::user(identity).into(),
                has_schema: false,
                names: Arc::<[_]>::from([]).into(),
                values,
                files_to_run: None,
            }),
        );
        finish(draft).unwrap()
    };
    let same = instance(shared_id.clone());
    let distinct_id = id();
    assert_eq!(shared_id, distinct_id);
    let distinct = instance(distinct_id);
    let closure = |imports: [&PublishedValueArena; 2]| {
        let mut draft = PublishedValueArenaBuilder::new();
        for arena in imports {
            draft.import(arena.clone()).unwrap();
        }
        finish(draft).unwrap().shape()
    };
    for (shared, separate) in [
        (
            closure([&constructor, &same]),
            closure([&constructor, &distinct]),
        ),
        (
            closure([&same, &constructor]),
            closure([&distinct, &constructor]),
        ),
    ] {
        assert_eq!(shared.nodes, separate.nodes);
        assert_eq!(shared.edges, separate.edges);
        assert_eq!(shared.visits + 1, separate.visits);
    }
}

#[test]
fn fixed_builtin_provider_retains_its_identity_in_the_row() {
    let add_provider = |b: &mut PublishedValueArenaBuilder, identity| {
        let values = b.append_edges(&[]).unwrap();
        row(
            b,
            PublishedNode::Provider(PublishedProvider {
                identity,
                has_schema: false,
                names: Arc::<[_]>::from([]).into(),
                values,
                files_to_run: None,
            }),
        )
    };
    let mut b = PublishedValueArenaBuilder::new();
    let compact = add_provider(
        &mut b,
        PublishedProviderIdentity::Builtin(PublishedBuiltinProviderId::DefaultInfo),
    );
    let arena = finish(b).unwrap();
    assert!(arena.0.row_backings.is_empty());
    assert_eq!(arena.shape().visits, arena.0.local_shape.visits);

    let mut other = PublishedValueArenaBuilder::new();
    let same = add_provider(
        &mut other,
        crate::ProviderIdentity::builtin("DefaultInfo").into(),
    );
    let different = add_provider(
        &mut other,
        PublishedProviderIdentity::Builtin(PublishedBuiltinProviderId::PlatformInfo),
    );
    let other = finish(other).unwrap();
    let compact = arena.value(compact).unwrap();
    assert!(compact.publication_eq(&other.value(same).unwrap()));
    assert!(!compact.publication_eq(&other.value(different).unwrap()));
}

#[test]
fn fixed_provider_names_keep_field_edges_and_omit_name_body() {
    let id = PublishedBuiltinProviderId::DefaultInfo;
    let names = id.fixed_names().unwrap();
    let publish = |names: Arc<[_]>| {
        let mut b = PublishedValueArenaBuilder::new();
        let leaf = b.none_leaf().unwrap();
        let leaf = row(&mut b, leaf);
        let values = b.append_edges(&[PublishedEdge::Local(leaf); 4]).unwrap();
        let root = row(
            &mut b,
            PublishedNode::Provider(PublishedProvider {
                identity: PublishedProviderIdentity::Builtin(id),
                has_schema: false,
                names: names.into(),
                values,
                files_to_run: None,
            }),
        );
        let arena = finish(b).unwrap();
        (arena.shape().visits, arena.value(root).unwrap())
    };
    let (fixed, compact) = publish(names.clone());
    let (copied, ordinary) = publish(Arc::from(names.as_ref()));
    assert!(compact.publication_eq(&ordinary));
    assert_eq!(copied - fixed, names.len());

    let mut b = PublishedValueArenaBuilder::new();
    let root = b.reserve().unwrap();
    let values = b.append_edges(&[]).unwrap();
    let malformed = PublishedNode::Provider(PublishedProvider {
        identity: PublishedProviderIdentity::Builtin(id),
        has_schema: false,
        names: names.clone().into(),
        values,
        files_to_run: None,
    });
    assert_eq!(
        b.set_node(root, malformed),
        Err(PublishedValueError::Invalid("field count"))
    );
}

#[test]
fn partial_providers_share_the_declared_schema_and_keep_their_field_order() {
    let schema: Arc<[compact_str::CompactString]> =
        ["a", "b", "c", "d", "e"].map(Into::into).into();
    let selected = |bits| {
        PublishedProviderNames::from_schema(schema.clone(), NonZeroU64::new(bits).unwrap()).unwrap()
    };
    let left_names = selected(0b11001);
    assert_eq!(left_names.field_index("a"), Some(0));
    assert_eq!(left_names.field_index("b"), None);
    assert_eq!(left_names.field_index("e"), Some(2));
    assert!(
        PublishedProviderNames::from_schema(schema.clone(), NonZeroU64::new(32).unwrap()).is_none()
    );
    let publish = |names: PublishedProviderNames| {
        let mut draft = PublishedValueArenaBuilder::new();
        let leaf = draft.none_leaf().unwrap();
        let leaf = row(&mut draft, leaf);
        let values = draft
            .append_edges(&[PublishedEdge::Local(leaf); 3])
            .unwrap();
        let root = row(
            &mut draft,
            PublishedNode::Provider(PublishedProvider {
                identity: crate::ProviderIdentity::builtin("ToolchainInfo").into(),
                has_schema: true,
                names,
                values,
                files_to_run: None,
            }),
        );
        finish(draft).unwrap().value(root).unwrap()
    };
    let left = publish(left_names);
    let right = publish(selected(0b01101));
    let plain = publish(["a", "d", "e"].map(Into::into).into());
    assert!(left.publication_eq(&plain));
    assert!(!left.publication_eq(&right));
    let mut consumer = PublishedValueArenaBuilder::new();
    consumer.import(left.arena().clone()).unwrap();
    consumer.import(right.arena().clone()).unwrap();
    assert_eq!(
        consumer.cached_import_visits(),
        Some(left.arena().0.local_shape.visits + right.arena().0.local_shape.visits - schema.len())
    );
}

#[test]
fn local_backing_entry_pays_for_the_probes_it_uses() {
    let mut builder = PublishedValueArenaBuilder::new();
    let mut entries = fxhash::FxHashMap::<usize, u32>::default();
    let mut insert = |entries: &mut fxhash::FxHashMap<usize, u32>, key, work, expected| {
        let before = builder.checked_producer_work().unwrap();
        let scratch = builder.producer_scratch_bytes;
        let capacity = entries.capacity();
        let inserted = builder
            .update_backing_entry(entries, key, |_, prior| Ok(prior.is_none().then_some(1)))
            .unwrap();
        assert_eq!(inserted, expected);
        assert_eq!(builder.checked_producer_work().unwrap() - before, work);
        assert_eq!(
            builder.producer_scratch_bytes > scratch,
            entries.capacity() > capacity
        );
    };
    insert(&mut entries, 0, 1, true);
    let capacity = entries.capacity();
    for key in 1..capacity {
        insert(&mut entries, key, 1, true);
    }
    assert_eq!(entries.len(), capacity);
    insert(&mut entries, 0, 1, false);
    assert_eq!(entries.capacity(), capacity);
    insert(&mut entries, capacity, 2, true);
    assert!(entries.capacity() > capacity);
}

#[test]
fn shared_header_dependency_slices_keep_each_incoming_reference_paid() {
    let header = |deps: Vec<CcHeaderInfo>| {
        CcHeaderInfo::create(
            crate::CcHeaderInfoInput {
                deps: deps.into(),
                ..Default::default()
            },
            false,
            &[],
        )
        .unwrap()
    };
    let publish = |child: CcHeaderInfo, row_count: usize| {
        let headers = header(vec![child.clone(), child]);
        assert_eq!(headers.dependency_references(), 8);
        let value = AnalysisValue::cc_header_info(headers);
        // Checked atoms can be admitted by a different arena than the draft
        // that produced them. The proof is derived from the installed value.
        let atom = PublishedValueArenaBuilder::new()
            .native_atom(value)
            .unwrap();
        assert_eq!(atom.retained_visits(), 10);
        let mut builder = PublishedValueArenaBuilder::new();
        for _ in 0..row_count {
            row(&mut builder, PublishedNode::Native(atom.clone()));
        }
        let arena = finish(builder).unwrap();
        assert_eq!(
            arena.0.local_shape.visits - arena.shape().visits,
            (row_count - 1) * 5,
        );
        assert!(arena.0.row_backings.entries.is_empty());
        assert_eq!(
            arena
                .0
                .row_backings
                .backing_words
                .iter()
                .map(|(key, bits)| {
                    assert_eq!(key.kind, BackingWordKind::HeaderDependencies);
                    key.visits() * bits.count_ones()
                })
                .sum::<u32>(),
            5,
        );
        arena
    };

    let branch = || header(vec![header(vec![header(Vec::new()); 2])]);
    let shared = branch();
    let first = publish(shared.clone(), 1);
    let aliased = publish(shared.clone(), 1);
    let distinct = publish(branch(), 1);
    publish(shared, 2);
    for (second, repeated) in [(aliased, 3), (distinct, 0)] {
        let from_imports = first.shape().visits + second.shape().visits;
        let mut b = PublishedValueArenaBuilder::new();
        b.import(first.clone()).unwrap();
        b.import(second).unwrap();
        let combined = finish(b).unwrap();
        assert_eq!(
            combined.shape().visits - combined.0.local_shape.visits,
            from_imports - repeated,
        );
    }
}

#[test]
fn mixed_header_slices_use_the_sealed_branch_positions() {
    let create = |deps| {
        CcHeaderInfo::create(
            crate::CcHeaderInfoInput {
                deps,
                ..Default::default()
            },
            false,
            &[],
        )
        .unwrap()
    };
    let leaf = create(Box::new([]));
    let branch = create(vec![leaf.clone(); 2].into());
    let work = [8, 9].map(|direct| {
        let mut deps = vec![leaf.clone(); direct];
        deps[7] = branch.clone();
        let headers = create(deps.into());
        assert_eq!(headers.dependency_references(), direct as u32 + 2);
        let mut builder = PublishedValueArenaBuilder::new();
        assert_eq!(
            builder.index_header_dependencies(&headers).unwrap(),
            direct + 2
        );
        let work = builder.charged_visits();
        let proofs = builder.finish_row_backings();
        assert_eq!(proofs.repeated_visits, 0);
        assert_eq!(
            proofs
                .backing_words
                .iter()
                .map(|(key, bits)| key.visits() * bits.count_ones())
                .sum::<u32>(),
            direct as u32 + 2,
        );
        work
    });
    assert!(work[0] < work[1]);
}

#[test]
fn header_dependency_slices_preserve_the_weight_at_the_packed_boundary() {
    let create = |deps| {
        CcHeaderInfo::create(
            crate::CcHeaderInfoInput {
                deps,
                ..Default::default()
            },
            false,
            &[],
        )
        .unwrap()
    };
    let leaf = create(Box::new([]));
    for (direct, packed) in [(255, true), (256, false)] {
        let headers = create(vec![leaf.clone(); direct].into());
        let mut builder = PublishedValueArenaBuilder::new();
        let before = builder.charged_visits();
        for _ in 0..2 {
            builder.index_header_dependencies(&headers).unwrap();
        }
        assert!(
            builder.charged_visits() - before <= 2,
            "the folded dependency count proves there are no child slices to index",
        );
        let proofs = builder.finish_row_backings();
        assert_eq!(proofs.repeated_visits, direct);
        if packed {
            let [(key, bits)] = proofs.backing_words.as_slice() else {
                panic!("expected one weighted dependency word");
            };
            assert_eq!(key.kind, BackingWordKind::HeaderDependencies);
            assert_eq!(key.visits(), direct as u32);
            assert_eq!(bits.count_ones(), 1);
            assert!(proofs.entries.is_empty());
        } else {
            let [row] = proofs.entries.as_slice() else {
                panic!("expected one exact slice proof");
            };
            assert_eq!(row.body.kind, RowBackingKind::HeaderDependencies);
            assert_eq!(row.body.visits, direct as u32);
            assert!(proofs.backing_words.is_empty());
        }
    }
}

fn hidden_files(
    builder: &mut PublishedValueArenaBuilder,
    files: PurePublishedFilesToRun,
) -> PublishedNodeId {
    let values = builder.append_edges(&[]).unwrap();
    row(
        builder,
        PublishedNode::Provider(PublishedProvider {
            identity: crate::ProviderIdentity::builtin("DefaultInfo").into(),
            has_schema: false,
            names: Arc::<[_]>::from([]).into(),
            values,
            files_to_run: Some(files),
        }),
    )
}

#[test]
fn final_row_merge_reuses_only_the_existing_external_index() {
    let certify = |value| {
        PublishedValueArenaBuilder::new()
            .files_to_run_atom(DefaultInfo::from_files(value).unwrap().into_files_to_run())
            .unwrap()
    };
    let first = certify(files());
    let separate = certify(files());
    let body = first.retained_visits() - 2;
    let mut producer = PublishedValueArenaBuilder::new();
    hidden_files(&mut producer, first.clone());
    let prior = finish(producer).unwrap();

    for imported in [false, true] {
        let mut builder = PublishedValueArenaBuilder::new();
        if imported {
            builder.import(prior.clone()).unwrap();
        }
        hidden_files(&mut builder, first.clone());
        hidden_files(&mut builder, first.clone());
        hidden_files(&mut builder, separate.clone());
        let rows = builder.finish_row_backings();
        assert_eq!(rows.entries.len(), 4);
        assert_eq!(file_store_backings(&rows), 2);
        assert_eq!(rows.repeated_visits, body);
        // Only the repetition summary and potentially overlapping lookups
        // need work at seal. Unique local rows stay in their original list.
        let needed = 1 + if imported {
            rows.entries.len() + rows.backing_words.len()
        } else {
            0
        };
        while builder.charged_visits() < NODE_LIMIT - needed {
            builder.charge_visit().unwrap();
        }
        let bytes = builder.charged_bytes();
        let (reuse, paid) = builder.count_local_backing_reuse(&[], &rows, &[]).unwrap();
        assert!(paid.is_empty());
        assert_eq!(builder.charged_visits(), NODE_LIMIT);
        assert_eq!(builder.charged_bytes(), bytes);
        assert_eq!(
            reuse.remove_from(2 * body),
            Some(if imported { 0 } else { body }),
        );
    }
}

#[test]
fn singleton_executable_reuses_the_file_payload_and_keeps_logical_equality() {
    assert!(
        std::mem::size_of::<FilesToRunProvider>()
            <= std::mem::size_of::<AnalysisDepset>() + 2 * std::mem::size_of::<usize>()
    );
    let label = CanonicalLabel::parse("@@//pkg:file").unwrap();
    let visits = super::super::super::native::label_visits(&label) as usize;
    let artifact = AnalysisArtifact::Source(label);
    let compact = FilesToRunProvider::single_executable_without_support(artifact.clone());
    let leaf = compact.files().singleton_value().unwrap();
    assert!(compact.executable_file().unwrap().shares_storage_with(leaf));
    let occurrence = compact.to_occurrence();
    assert!(
        occurrence
            .fields()
            .get("executable")
            .unwrap()
            .shares_storage_with(leaf)
    );

    let mut explicit = compact.clone();
    explicit.set_executable(Some(artifact));
    assert_eq!(compact, explicit);
    assert!(compact.publication_eq_with(
        &explicit,
        &mut crate::analysis_value::PublicationEqState::default()
    ));
    let audit = |value: &FilesToRunProvider| {
        PublishedValueArenaBuilder::new()
            .files_to_run_atom_borrowed(value)
            .unwrap()
            .retained_visits()
    };
    assert_eq!(audit(&explicit), audit(&compact) + 1 + visits);
}

fn install_file_default_view(
    b: &mut PublishedValueArenaBuilder,
    files_to_run: PurePublishedFilesToRun,
) -> PublishedNodeId {
    let atom = b.native_atom(AnalysisValue::none()).unwrap();
    let placeholder = row(b, PublishedNode::Native(atom));
    let values = b.append_edges(&[]).unwrap();
    let file_view = row(
        b,
        PublishedNode::Provider(PublishedProvider {
            identity: crate::ProviderIdentity::builtin("FilesToRunProvider").into(),
            names: Arc::<[_]>::from([]).into(),
            values,
            has_schema: false,
            files_to_run: Some(files_to_run),
        }),
    );
    let values = b
        .append_edges(&[
            PublishedEdge::Local(placeholder),
            PublishedEdge::Local(placeholder),
            PublishedEdge::Local(placeholder),
            PublishedEdge::Local(file_view),
        ])
        .unwrap();
    row(
        b,
        PublishedNode::Provider(PublishedProvider {
            identity: crate::ProviderIdentity::builtin("DefaultInfo").into(),
            names: ["data_runfiles", "default_runfiles", "files", "files_to_run"]
                .map(Into::into)
                .into(),
            values,
            has_schema: false,
            files_to_run: None,
        }),
    )
}

#[test]
fn typed_default_uses_the_view_only_for_the_same_file_nodes() {
    let artifact = AnalysisArtifact::Source(CanonicalLabel::parse("@@//pkg:file").unwrap());
    let default = DefaultInfo::from_file_target(artifact.clone());
    let same_contents = DefaultInfo::from_file_target(artifact);
    assert!(!default.has_details());
    assert!(std::ptr::eq(
        default.files(),
        default.files_to_run().files()
    ));
    assert!(std::ptr::eq(
        default.default_runfiles(),
        default.data_runfiles()
    ));
    assert!(std::ptr::eq(
        default.executable().unwrap(),
        default.files_to_run().executable().unwrap(),
    ));
    let mut b = PublishedValueArenaBuilder::new();
    let files_to_run = b
        .files_to_run_atom_borrowed(default.files_to_run())
        .unwrap();
    let view = install_file_default_view(&mut b, files_to_run);
    let value = ProviderValue::DefaultInfo(default.clone());
    let compact = b.target_provider(&value, view).unwrap();
    let PublishedTargetProvider::FileDefault(descriptor) = compact else {
        panic!("the view has the complete typed file default");
    };
    assert!(matches!(
        b.target_provider(&ProviderValue::DefaultInfo(same_contents), view)
            .unwrap(),
        PublishedTargetProvider::Native { .. }
    ));
    let native = PublishedTargetProvider::Native {
        provider: b.provider_value_atom_borrowed(&value).unwrap(),
        view: PublishedEdge::Local(view),
    };
    let file_label = CanonicalLabel::parse("@@//pkg:file").unwrap();
    let identity = crate::AnalysisTargetIdentity::null(file_label.clone());
    let target = |provider| PublishedNode::ConfiguredTarget {
        identity: identity.clone(),
        providers: Arc::from([provider]),
    };
    let compact = b.file_target(&identity, descriptor).unwrap();
    let compact = row(&mut b, compact);
    let other_identity = crate::AnalysisTargetIdentity::null(
        slug_identity_v2::ApparentLabel::parse("//pkg:file")
            .unwrap()
            .resolve(&slug_identity_v2::RepositoryMapping::new(
                slug_identity_v2::RepositoryMappingId::new("another-mapping").unwrap(),
            )),
    );
    assert_eq!(
        identity.label().to_string(),
        other_identity.label().to_string()
    );
    let other = b.file_target(&other_identity, descriptor).unwrap();
    let other = row(&mut b, other);
    let expanded = row(&mut b, target(native));
    let alias_identity = identity
        .clone()
        .with_repr_kind(
            crate::AnalysisTargetReprKind::Alias,
            &CanonicalLabel::parse("@@//pkg:alias").unwrap(),
        )
        .unwrap();
    let alias_row = b.file_target(&alias_identity, descriptor).unwrap();
    let alias_row = row(&mut b, alias_row);
    let wrap = |identity| {
        crate::AnalysisValue::configured_target(crate::ConfiguredTargetValue::new(
            identity,
            crate::ProviderCollection::new(vec![ProviderValue::DefaultInfo(default.clone())])
                .unwrap(),
        ))
    };
    let direct_value = wrap(identity.clone());
    let alias_value = wrap(alias_identity.clone());
    let tuple_edges = b.append_edges(&[PublishedEdge::Local(compact)]).unwrap();
    let tuple = row(&mut b, PublishedNode::Tuple(tuple_edges));
    let arena = finish(b).unwrap();
    assert_eq!(arena.file_rows(), ArenaFileRows::FileTargets);
    let ProviderValue::DefaultInfo(projected) = descriptor.project(&arena).unwrap() else {
        panic!("expected DefaultInfo");
    };
    assert!(projected.files().shares_node_with(default.files()));
    assert_eq!(projected, default);
    let compact = arena.value(compact).unwrap();
    let expanded = arena.value(expanded).unwrap();
    let other = arena.value(other).unwrap();
    let PublishedNode::FileTarget(compact_row) = compact.node() else {
        panic!("expected inline file default");
    };
    assert!(matches!(
        compact_row.identity(&arena).unwrap(),
        PublishedTargetIdentityRef::SourceFile(actual) if actual == &file_label
    ));
    let PublishedNode::FileTarget(other_row) = other.node() else {
        panic!("expected inline file default");
    };
    assert!(matches!(
        other_row.identity(&arena).unwrap(),
        PublishedTargetIdentityRef::Full(actual) if actual == &other_identity
    ));
    assert!(compact.publication_eq(&expanded));
    assert!(expanded.publication_eq(&compact));
    assert!(!compact.publication_eq(&other));
    let alias_row = arena.value(alias_row).unwrap();
    assert!(!compact.publication_eq(&alias_row));
    let crate::AnalysisValueKind::ConfiguredTarget(alias) = alias_value.kind() else {
        panic!("expected a Target");
    };
    assert!(SourceFileTarget::has_source_file_defaults(alias));
    assert!(SourceFileTarget::from_target(alias).is_none());
    assert_eq!(alias_value, direct_value);
    assert!(
        crate::AnalysisValue::with_original_origin(alias_value.clone(), compact.clone()).is_err()
    );
    assert!(
        crate::AnalysisValue::project_exact_target::<()>(
            compact.clone(),
            Some(identity.clone()),
            |_| unreachable!(),
        )
        .is_ok()
    );
    assert!(
        crate::AnalysisValue::project_exact_target::<()>(
            compact.clone(),
            Some(alias_identity),
            |_| unreachable!(),
        )
        .is_err()
    );

    let source = crate::AnalysisValue::with_original_origin(direct_value, compact.clone()).unwrap();
    let alias = crate::AnalysisValue::with_original_origin(alias_value, alias_row).unwrap();
    let source = crate::AnalysisValue::tuple([source]);
    let alias = crate::AnalysisValue::tuple([alias]);
    let tuple = arena.value(tuple).unwrap();
    assert_eq!(source, alias);
    assert!(crate::AnalysisValue::with_original_origin(source, tuple.clone()).is_ok());
    assert!(crate::AnalysisValue::with_original_origin(alias, tuple).is_err());

    let target = crate::ConfiguredTargetValue::new(
        identity,
        crate::ProviderCollection::new(vec![ProviderValue::DefaultInfo(default)]).unwrap(),
    );
    let borrowed = SourceFileTarget::from_target(&target).unwrap();
    let expected = target.providers().default_info().unwrap();
    let full = PublishedValueArenaBuilder::new()
        .files_to_run_atom_borrowed(expected.files_to_run())
        .unwrap();
    let mut inline = PublishedValueArenaBuilder::new();
    let native = inline.compact_source_file_target(&borrowed, 0).unwrap();
    let PublishedNode::FileTarget(source) = &native else {
        panic!("expected a source target");
    };
    let FileTargetDefault::Source(files) = &source.default else {
        panic!("expected a singleton source store");
    };
    assert_eq!(files.retained_visits() + 1, full.retained_visits());
    assert_eq!(files.ordinary_depth(), full.ordinary_depth());
    let ordinary_store = FileStore::Files(files.value());
    let mut ordinary_word = None;
    ordinary_store
        .visit_backings(ordinary_store.body_visits(), true, |proof| {
            if let FileStoreBackingProof::Word(word) = proof
                && word.0.kind == BackingWordKind::FileStore
            {
                assert!(ordinary_word.replace(word).is_none());
            }
            Ok(())
        })
        .unwrap();
    let ordinal = files.packed_store().expect("audited inline source word");
    assert_eq!(ordinary_word, Some(RowBacking::file_store_word(ordinal, 1)));
    assert!(
        size_of::<PurePublishedSourceFiles>()
            <= size_of::<(crate::AnalysisDepset, NativeCertificate)>()
    );
    let id = row(&mut inline, native);
    let inline = finish(inline).unwrap();
    assert_eq!(inline.local_nodes().len(), 1);
    let native = inline.value(id).unwrap();
    let PublishedNode::FileTarget(source) = native.node() else {
        panic!("expected a source target");
    };
    let ProviderValue::DefaultInfo(projected) = source.project_default(&inline).unwrap() else {
        panic!("expected DefaultInfo");
    };
    assert!(projected.shares_file_view(expected.files_to_run()));
    assert!(native.publication_eq(&compact));
    assert!(expanded.publication_eq(&native));
    assert!(!native.publication_eq(&other));
}

#[test]
fn source_target_requires_a_matching_same_builder_file_store_proof() {
    let label = CanonicalLabel::parse("@@//pkg:file").unwrap();
    let artifact = AnalysisArtifact::Source(label.clone());
    let default = DefaultInfo::from_file_target(artifact.clone());
    let target = |default, label| {
        crate::ConfiguredTargetValue::new(
            crate::AnalysisTargetIdentity::null(label),
            crate::ProviderCollection::new(vec![ProviderValue::DefaultInfo(default)]).unwrap(),
        )
    };
    let original = target(default.clone(), label.clone());
    let separate = target(DefaultInfo::from_file_target(artifact), label.clone());
    let different_label = target(
        default.clone(),
        CanonicalLabel::parse("@@//pkg:other").unwrap(),
    );
    let borrowed = SourceFileTarget::from_target(&original).unwrap();
    let mut builder = PublishedValueArenaBuilder::new();
    let files = builder
        .files_to_run_atom_borrowed(default.files_to_run())
        .unwrap();
    let mut foreign_builder = PublishedValueArenaBuilder::new();
    let foreign_view = install_file_default_view(&mut foreign_builder, files.clone());
    assert!(
        foreign_builder
            .reuse_source_file_target(&borrowed, foreign_view, 0)
            .unwrap()
            .is_none()
    );
    let view = install_file_default_view(&mut builder, files);
    for unmatched in [&separate, &different_label] {
        assert!(
            builder
                .reuse_source_file_target(
                    &SourceFileTarget::from_target(unmatched).unwrap(),
                    view,
                    0
                )
                .unwrap()
                .is_none()
        );
    }
    let mut reference = PublishedValueArenaBuilder::new();
    reference
        .audit_owner_configured_target_at_depth(&original, 0)
        .unwrap();
    let relative_depth = reference.local_shape().depth;
    let before = builder.charged_visits();
    let fast = builder
        .reuse_source_file_target(&borrowed, view, DEPTH_LIMIT - relative_depth)
        .unwrap()
        .unwrap();
    assert_eq!(builder.charged_visits() - before, 2);
    assert_eq!(builder.local_shape().depth, DEPTH_LIMIT);
    let PublishedNode::FileTarget(fast) = fast else {
        panic!("expected a source file target");
    };
    assert!(fast.identity.is_none());
    assert_eq!(
        fast.default_view().unwrap().view(),
        PublishedEdge::Local(view)
    );
    assert!(matches!(
        builder.reuse_source_file_target(&borrowed, view, DEPTH_LIMIT - relative_depth + 1),
        Err(PublishedValueError::Limit("depth"))
    ));
}

#[test]
fn sealed_row_backings_pay_every_reference_and_only_share_exact_stores() {
    let shared = files();
    let distinct = files();
    assert_eq!(shared.to_list(), distinct.to_list());
    assert!(!shared.shares_store_with(&distinct));
    let mut producer = PublishedValueArenaBuilder::new();
    let certify = |b: &mut PublishedValueArenaBuilder, files| {
        b.files_to_run_atom(DefaultInfo::from_files(files).unwrap().into_files_to_run())
            .unwrap()
    };
    let hidden = certify(&mut producer, shared.clone());
    let unrelated = certify(&mut producer, distinct);
    let body = hidden.retained_visits() - 2; // One wrapper and one store reference.
    assert!(body > 1);
    assert_eq!(hidden.retained_visits(), unrelated.retained_visits());
    drop(producer);

    let mut a = PublishedValueArenaBuilder::new();
    hidden_files(&mut a, hidden.clone());
    hidden_files(&mut a, hidden.clone());
    let a = finish(a).unwrap();
    assert_eq!(file_store_backings(&a.0.row_backings), 1);
    assert_eq!(a.0.row_backings.repeated_visits, body);
    assert_eq!(a.shape().visits + body, a.0.local_shape.visits);

    let mut b = PublishedValueArenaBuilder::new();
    let view = hidden_files(&mut b, unrelated);
    let provider = b
        .provider_value_atom(ProviderValue::FilesToRunProvider(
            DefaultInfo::from_files(shared).unwrap().into_files_to_run(),
        ))
        .unwrap();
    row(
        &mut b,
        PublishedNode::ConfiguredTarget {
            identity: crate::AnalysisTargetIdentity::null(
                CanonicalLabel::parse("@@//pkg:target").unwrap(),
            ),
            providers: Arc::from([PublishedTargetProvider::Native {
                provider,
                view: PublishedEdge::Local(view),
            }]),
        },
    );
    let b = finish(b).unwrap();
    assert_eq!(file_store_backings(&b.0.row_backings), 2);
    assert_eq!(b.shape().visits, b.0.local_shape.visits);

    let mut importer = PublishedValueArenaBuilder::new();
    importer.import(a.clone()).unwrap();
    importer.import(b.clone()).unwrap();
    let raw_imports = a.0.local_shape.visits + b.0.local_shape.visits;
    assert_eq!(
        importer.cached_import_visits(),
        Some(raw_imports - 2 * body)
    );
    hidden_files(&mut importer, hidden);
    let complete = finish(importer).unwrap();
    assert_eq!(
        complete.shape().visits,
        raw_imports + complete.0.local_shape.visits - 3 * body
    );
}

#[test]
fn standalone_native_rows_share_closed_store_bodies_with_hidden_providers() {
    let shared = files();
    let mut a = PublishedValueArenaBuilder::new();
    let depset = a
        .native_atom(AnalysisValue::depset(shared.clone()))
        .unwrap();
    let body = shared.file_body_visits() as usize;
    assert!(body > 1);
    row(&mut a, PublishedNode::Native(depset));
    let runfiles = RetainedRunfiles {
        files: shared.clone(),
        ..RetainedRunfiles::empty()
    };
    let runfiles = a
        .native_atom(AnalysisValue::runfiles(runfiles, RunfilesOccurrence::new()))
        .unwrap();
    row(&mut a, PublishedNode::Native(runfiles));
    let a = finish(a).unwrap();
    assert_eq!(a.0.row_backings.repeated_visits, body);
    assert_eq!(a.shape().visits + body, a.0.local_shape.visits);

    let mut b = PublishedValueArenaBuilder::new();
    let distinct = files();
    assert!(!shared.shares_store_with(&distinct));
    assert_eq!(shared.to_list(), distinct.to_list());
    let depset = b.native_atom(AnalysisValue::depset(distinct)).unwrap();
    row(&mut b, PublishedNode::Native(depset));
    let provider = b
        .files_to_run_atom(DefaultInfo::from_files(shared).unwrap().into_files_to_run())
        .unwrap();
    hidden_files(&mut b, provider);
    let b = finish(b).unwrap();
    assert_eq!(b.shape().visits, b.0.local_shape.visits);

    for (first, second) in [(&a, &b), (&b, &a)] {
        let mut importer = PublishedValueArenaBuilder::new();
        importer.import(first.clone()).unwrap();
        importer.import(second.clone()).unwrap();
        assert_eq!(
            importer.cached_import_visits(),
            Some(a.0.local_shape.visits + b.0.local_shape.visits - 2 * body)
        );
    }
}

#[test]
fn derived_artifacts_share_exact_owner_and_output_bodies_independently() {
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_configuration_v2::native::host::HostPathFlavor;
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let configuration = slug_configuration_v2::SlugConfiguration::default_target(&host).unwrap();
    let root = crate::DerivedArtifactRoot::bin(configuration).unwrap();
    let owner = || {
        let platform =
            ApparentLabel::parse("//platform:exec")
                .unwrap()
                .resolve(&RepositoryMapping::new(
                    RepositoryMappingId::new("platform-map").unwrap(),
                ));
        crate::AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//pkg:owner").unwrap(),
            b"cfg".as_slice(),
        )
        .with_toolchain_execution_platform(Arc::new(platform))
    };
    let output =
        || crate::ActionOutput::new(root.clone(), "pkg/result", crate::ActionOutputKind::File);
    let first_owner = owner();
    let first_output = output();
    let separate_owner = owner();
    let separate_output = output();
    assert_eq!(first_owner, separate_owner);
    assert_eq!(first_output, separate_output);
    assert_eq!(
        first_output.cmp(&separate_output),
        std::cmp::Ordering::Equal
    );
    assert_eq!(
        fxhash::hash64(&first_output),
        fxhash::hash64(&separate_output)
    );
    assert!(first_output.backing_ordinal().is_some());
    assert_eq!(
        first_output.backing_ordinal(),
        first_output.clone().backing_ordinal()
    );
    assert_ne!(
        first_output.backing_ordinal(),
        separate_output.backing_ordinal()
    );
    let install = |b: &mut PublishedValueArenaBuilder,
                   owner: &crate::AnalysisConfiguredTargetKey,
                   output: &crate::ActionOutput| {
        let value = AnalysisValue::artifact(AnalysisArtifact::Derived {
            owner: owner.clone(),
            output: output.clone(),
        });
        let before = b.direct_visits();
        let atom = b.native_atom(value).unwrap();
        assert_eq!(b.direct_visits() - before, 5); // Both fixed label shapes are inspected once.
        assert_eq!(atom.retained_visits(), 10); // Wrapper, artifact, seven owner fields, output.
        row(b, PublishedNode::Native(atom));
    };
    let mut a = PublishedValueArenaBuilder::new();
    install(&mut a, &first_owner, &first_output);
    install(&mut a, &first_owner, &separate_output);
    let a = finish(a).unwrap();
    assert_eq!(a.0.row_backings.entries.len(), 2);
    let mut outputs = 0;
    let mut values = 0;
    for (key, bits) in &a.0.row_backings.backing_words {
        match key.kind {
            BackingWordKind::ArtifactOutput => outputs += bits.count_ones(),
            BackingWordKind::DerivedArtifactValue => values += bits.count_ones(),
            _ => panic!("unexpected derived artifact backing"),
        }
    }
    assert_eq!((outputs, values), (2, 2));
    assert_eq!(a.0.row_backings.repeated_visits, 7);
    assert_eq!(a.shape().visits + 7, a.0.local_shape.visits);

    // A configured owner's proof can guard the same label text as an artifact.
    // An independently allocated equal label still has its own text storage.
    let imported_facts = |label| {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.audit_owner_shared_label(label).unwrap();
        let backings = draft.finish_owner_backings().unwrap();
        let mut importer = PublishedValueArenaBuilder::new();
        importer.count_root_owner_backing_reuse(&backings).unwrap();
        importer.import(a.clone()).unwrap();
        importer.cached_import_visits().unwrap()
    };
    assert_eq!(
        imported_facts(separate_owner.label_owner()) - imported_facts(first_owner.label_owner()),
        3
    );

    let imported_with_file_owner = |output| {
        let files = AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(AnalysisArtifact::Derived {
                owner: first_owner.clone(),
                output,
            })],
            Vec::new(),
        )
        .unwrap();
        let mut producer = PublishedValueArenaBuilder::new();
        producer
            .audit_owner_native(&AnalysisValue::depset(files))
            .unwrap();
        let backings = producer.finish_owner_backings().unwrap();
        let mut importer = PublishedValueArenaBuilder::new();
        importer.count_root_owner_backing_reuse(&backings).unwrap();
        importer.import(a.clone()).unwrap();
        importer.cached_import_visits().unwrap()
    };
    assert_eq!(
        imported_with_file_owner(output()) - imported_with_file_owner(first_output.clone()),
        1,
    );

    // A File store can own the exact same native value as a direct
    // File row. Keep two independent stores and the same labels and output.
    let file = || {
        AnalysisValue::artifact(AnalysisArtifact::Derived {
            owner: first_owner.clone(),
            output: first_output.clone(),
        })
    };
    let [shared, separate] = [file(), file()];
    assert_eq!(shared, separate);
    assert_ne!(
        shared.derived_artifact_ordinal(),
        separate.derived_artifact_ordinal()
    );
    let publish = |value| {
        let mut draft = PublishedValueArenaBuilder::new();
        let atom = draft.native_atom(value).unwrap();
        row(&mut draft, PublishedNode::Native(atom));
        finish(draft).unwrap()
    };
    let visible = publish(shared.clone());
    let extra = AnalysisValue::artifact(AnalysisArtifact::Derived {
        owner: first_owner.clone(),
        output: crate::ActionOutput::new(root.clone(), "pkg/extra", crate::ActionOutputKind::File),
    });
    for extra in [None, Some(extra)] {
        let leaf_count = 1 + usize::from(extra.is_some());
        let files = |value| {
            let leaves = std::iter::once(value)
                .chain(extra.iter().cloned())
                .collect();
            AnalysisDepset::new(DepsetOrder::Default, leaves, vec![]).unwrap()
        };
        let [exact, distinct] = [files(shared.clone()), files(separate.clone())];
        assert_eq!(exact.local_leaves().len(), leaf_count);
        let [exact_arena, distinct_arena] =
            [&exact, &distinct].map(|files| publish(AnalysisValue::depset(files.clone())));
        assert_eq!(
            exact_arena.0.local_shape.visits,
            distinct_arena.0.local_shape.visits
        );
        assert_eq!(exact_arena.shape().edges, distinct_arena.shape().edges);
        if leaf_count > 1 {
            let mut limited = PublishedValueArenaBuilder::new();
            limited.visits = NODE_LIMIT - leaf_count;
            assert!(limited.index_file_store(FileStore::Files(&exact)).is_err());
            assert!(limited.local_row_backings.proofs.backing_words.is_empty());
        }

        for store_first in [false, true] {
            let across_arenas = |store: &PublishedValueArena| {
                let mut importer = PublishedValueArenaBuilder::new();
                let order = if store_first {
                    [store, &visible]
                } else {
                    [&visible, store]
                };
                for arena in order {
                    importer.import(arena.clone()).unwrap();
                }
                (
                    importer.complete_shape().unwrap().edges,
                    importer.cached_import_visits().unwrap(),
                )
            };
            let (exact_edges, exact_facts) = across_arenas(&exact_arena);
            let (distinct_edges, distinct_facts) = across_arenas(&distinct_arena);
            assert_eq!(exact_edges, distinct_edges);
            assert_eq!(distinct_facts - exact_facts, 2);

            let across_owner = |files: &AnalysisDepset| {
                let mut owner = PublishedValueArenaBuilder::new();
                owner
                    .audit_owner_native(&AnalysisValue::depset(files.clone()))
                    .unwrap();
                let raw = owner.intrinsic_shape();
                let backings = owner.finish_owner_backings().unwrap();
                let mut importer = PublishedValueArenaBuilder::new();
                if store_first {
                    importer.count_root_owner_backing_reuse(&backings).unwrap();
                }
                importer.import(visible.clone()).unwrap();
                if !store_first {
                    importer.count_root_owner_backing_reuse(&backings).unwrap();
                }
                let owner_facts = importer
                    .retained_backings
                    .imported
                    .remove_root_owner_visits(raw.visits)
                    .unwrap();
                (
                    raw.visits,
                    raw.edges,
                    importer.cached_import_visits().unwrap() + owner_facts,
                )
            };
            let (exact_raw, exact_edges, exact_facts) = across_owner(&exact);
            let (distinct_raw, distinct_edges, distinct_facts) = across_owner(&distinct);
            assert_eq!(exact_raw, distinct_raw);
            assert_eq!(exact_edges, distinct_edges);
            assert_eq!(distinct_facts - exact_facts, 2);
        }
    }

    let mut b = PublishedValueArenaBuilder::new();
    install(&mut b, &separate_owner, &first_output);
    let b = finish(b).unwrap();
    assert_eq!(b.shape().visits, b.0.local_shape.visits);
    for (first, second) in [(&a, &b), (&b, &a)] {
        let mut importer = PublishedValueArenaBuilder::new();
        importer.import(first.clone()).unwrap();
        importer.import(second.clone()).unwrap();
        let raw = a.0.local_shape.visits + b.0.local_shape.visits;
        assert_eq!(importer.cached_import_visits(), Some(raw - 8));
        install(&mut importer, &first_owner, &first_output);
        let combined = finish(importer).unwrap();
        assert_eq!(combined.shape().nodes, 4);
        assert_eq!(
            combined.shape().visits,
            raw + combined.0.local_shape.visits - 16
        );
    }
}

#[test]
fn packed_source_artifacts_share_only_exact_allocations() {
    let ordinals = crate::SourceArtifactOrdinals::default();
    let other_scope = crate::SourceArtifactOrdinals::default();
    let shared = CanonicalLabel::parse("@@//pkg:file").unwrap();
    let external = CanonicalLabel::parse("@@dep+//:file").unwrap();
    let run = |pack: bool| {
        let make = |label: &CanonicalLabel| {
            AnalysisValue::native_source_artifact(label.clone(), pack.then_some(&ordinals))
        };
        let first = make(&shared);
        let separate = make(&CanonicalLabel::parse("@@//pkg:file").unwrap());
        let other =
            AnalysisValue::native_source_artifact(shared.clone(), pack.then_some(&other_scope));
        let external = make(&external);
        assert_eq!(first, separate);
        assert_eq!(first, other);
        assert!(!first.shares_storage_with(&separate));
        let publish = |files: &[AnalysisValue]| {
            let depset =
                AnalysisDepset::new(DepsetOrder::Default, files.to_vec(), Vec::new()).unwrap();
            let mut builder = PublishedValueArenaBuilder::new();
            let atom = builder.depset_atom_borrowed(&depset).unwrap();
            row(&mut builder, PublishedNode::Native(atom));
            finish(builder).unwrap()
        };
        let arena = publish(&[first.clone()]);
        if pack {
            assert_eq!(
                arena
                    .0
                    .row_backings
                    .backing_words
                    .iter()
                    .filter(|(key, _)| key.kind == BackingWordKind::SourceArtifact)
                    .count(),
                1
            );
            assert!(
                !arena
                    .0
                    .row_backings
                    .entries
                    .iter()
                    .any(|row| row.body.kind == RowBackingKind::SourceArtifact)
            );
        }
        // The native File-store owner and arena both guard this exact leaf.
        // Independent Files pay separate body facts. The reused package still shares its text.
        let owner = |file: AnalysisValue| {
            let mut draft = PublishedValueArenaBuilder::new();
            let files = AnalysisDepset::new(DepsetOrder::Default, vec![file], Vec::new()).unwrap();
            draft
                .audit_owner_native(&AnalysisValue::depset(files))
                .unwrap();
            draft.finish_owner_backings().unwrap()
        };
        let import = |file| {
            let mut importer = PublishedValueArenaBuilder::new();
            importer
                .count_root_owner_backing_reuse(&owner(file))
                .unwrap();
            importer.import(arena.clone()).unwrap();
            importer.cached_import_visits().unwrap()
        };
        let exact = import(first.clone());
        let distinct = import(separate);
        assert_eq!(distinct - 1, import(other));
        assert_eq!(distinct - exact, source_artifact_visits(&shared) as usize);

        // Two weights in the same ordinal block preserve their own facts.
        let mut draft = PublishedValueArenaBuilder::new();
        let mut publish_sources = |files: &[AnalysisValue]| {
            let mut sources = PublishedValueArenaBuilder::new();
            for file in files {
                let id = sources.reserve().unwrap();
                sources.set_source_artifact(id, file).unwrap();
                sources
                    .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
                    .unwrap();
            }
            draft.import(finish(sources).unwrap()).unwrap();
        };
        publish_sources(&[first.clone(), external.clone()]);
        publish_sources(&[first, external]);
        (exact, distinct, draft.cached_import_visits().unwrap())
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn source_artifacts_share_the_complete_backing_across_seals_and_imports() {
    let label = CanonicalLabel::parse("@@//pkg:source").unwrap();
    let retained = AnalysisValue::artifact(AnalysisArtifact::Source(label));
    let separate = AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//pkg:source").unwrap(),
    ));
    assert_eq!(retained, separate);
    let install = |builder: &mut PublishedValueArenaBuilder, value: &AnalysisValue| {
        let atom = builder.native_atom_borrowed(value).unwrap();
        assert_eq!(atom.retained_visits(), 5);
        row(builder, PublishedNode::Native(atom));
    };
    let seal = |values: &[&AnalysisValue], tracked| {
        let mut builder = PublishedValueArenaBuilder::new();
        if tracked {
            builder.track_retention_regions().unwrap();
        }
        for value in values {
            install(&mut builder, value);
        }
        assert_eq!(builder.local_row_backings.index.is_empty(), tracked);
        finish(builder).unwrap()
    };
    let first = seal(&[&retained, &retained], false);
    let second = seal(&[&retained, &separate], true);
    let deferred = seal(&[&retained, &retained], true);
    assert_eq!(deferred.shape().visits, first.shape().visits);
    assert_eq!(deferred.0.local_shape.visits, first.0.local_shape.visits);
    assert_eq!(first.shape().visits + 5, first.0.local_shape.visits);
    assert_eq!(second.shape().visits, second.0.local_shape.visits);
    for (a, b) in [(&first, &second), (&second, &first)] {
        let mut importer = PublishedValueArenaBuilder::new();
        importer.import(a.clone()).unwrap();
        importer.import(b.clone()).unwrap();
        let raw = a.0.local_shape.visits + b.0.local_shape.visits;
        assert_eq!(importer.cached_import_visits(), Some(raw - 10));
        install(&mut importer, &retained);
        let combined = finish(importer).unwrap();
        assert_eq!(combined.shape().nodes, 5);
        assert_eq!(
            combined.shape().visits,
            raw + combined.0.local_shape.visits - 15
        );
    }
}

#[test]
fn native_labels_share_exact_text_backings_with_source_artifacts() {
    use slug_identity_v2::SourceTargetNames;

    for (spelling, scoped, expected_reuse) in [
        ("@@dep+//pkg:file", false, 2),
        ("@@dep+//pkg:file", true, 3),
        ("@@//:file", false, 0),
    ] {
        let make_label = || {
            let label = CanonicalLabel::parse(spelling).unwrap();
            if scoped {
                let names = SourceTargetNames::new(1, 1024);
                label.with_target(
                    names
                        .share_in_package(label.target(), label.package())
                        .unwrap(),
                )
            } else {
                label
            }
        };
        let label = make_label();
        let file = AnalysisValue::artifact(AnalysisArtifact::Source(label.clone()));
        let mut source = PublishedValueArenaBuilder::new();
        let file_id = source.reserve().unwrap();
        source.set_source_artifact(file_id, &file).unwrap();
        let zero = PublishedRootSlot::new(0).unwrap();
        source.set_original_slot(file_id, zero).unwrap();
        let source = finish(source).unwrap();
        assert_eq!(source.original_slot(file_id), Some(zero));

        let seal_label = |canonical| {
            let mut builder = PublishedValueArenaBuilder::new();
            let atom = builder
                .native_atom(AnalysisValue::label(canonical))
                .unwrap();
            assert_eq!(
                atom.retained_visits(),
                source_artifact_visits(&label) as usize - 1
            );
            let id = row(&mut builder, PublishedNode::Native(atom));
            finish(builder).unwrap().value(id).unwrap()
        };
        let shared = seal_label(label.clone());
        let fresh = seal_label(make_label());
        assert!(shared.publication_eq(&fresh));
        assert_eq!(shared.original_slot(), Some(zero));
        assert_eq!(fresh.original_slot(), Some(zero));
        assert_eq!(
            shared.arena().0.local_shape.visits,
            fresh.arena().0.local_shape.visits
        );
        let raw = source.0.local_shape.visits + shared.arena().0.local_shape.visits;
        let admit = |value: &PublishedValueRef, reversed| {
            let mut importer = PublishedValueArenaBuilder::new();
            let mut pair = [&source, value.arena()];
            if reversed {
                pair.swap(0, 1);
            }
            for arena in pair {
                importer.import(arena.clone()).unwrap();
            }
            let facts = importer.cached_import_visits().unwrap();
            (facts, finish(importer).unwrap().shape().edges)
        };
        for reversed in [false, true] {
            let (fresh_facts, edges) = admit(&fresh, reversed);
            assert_eq!(fresh_facts, raw);
            assert_eq!(admit(&shared, reversed), (raw - expected_reuse, edges));
        }
    }
}

#[test]
fn indexed_source_artifacts_reuse_only_exact_backings_and_keep_row_identity() {
    let make = || {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse("@@//pkg:source").unwrap(),
        ))
    };
    let shared = make();
    let separate = make();
    let mut builder = PublishedValueArenaBuilder::new();
    let install = |builder: &mut PublishedValueArenaBuilder, value: &AnalysisValue| {
        let id = builder.reserve().unwrap();
        builder.set_source_artifact(id, value).unwrap();
        builder
            .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
        id
    };
    let first = install(&mut builder, &shared);
    let repeated = install(&mut builder, &shared);
    let distinct = install(&mut builder, &separate);
    let source = finish(builder).unwrap();
    let PublishedNode::SourceArtifact(backing) = source.node(repeated).unwrap() else {
        panic!("source artifact index");
    };
    assert!(matches!(backing.0, SourceArtifactStorage::Local(id) if id == first));
    let mut visited = Vec::new();
    source
        .value(repeated)
        .unwrap()
        .visit_storage_edges(|edge| {
            visited.push(edge);
            Ok(())
        })
        .unwrap();
    assert_eq!(visited, [PublishedEdge::Local(first)]);
    for (id, original) in [(first, &shared), (distinct, &separate)] {
        assert!(matches!(source.node(id).unwrap(),
            PublishedNode::SourceArtifact(PublishedSourceArtifact(SourceArtifactStorage::Anchor { value, .. }))
                if value.shares_storage_with(original)));
    }
    assert!(
        source
            .source_artifact(backing)
            .unwrap()
            .shares_storage_with(&shared)
    );
    assert!(
        !source
            .value(first)
            .unwrap()
            .same_original(&source.value(repeated).unwrap())
    );
    assert!(
        source
            .value(first)
            .unwrap()
            .publication_eq(&source.value(repeated).unwrap())
    );
    let mut legacy = PublishedValueArenaBuilder::new();
    let atom = legacy.native_atom_borrowed(&shared).unwrap();
    let old = row(&mut legacy, PublishedNode::Native(atom));
    let legacy = finish(legacy).unwrap();
    assert!(
        legacy
            .value(old)
            .unwrap()
            .publication_eq(&source.value(first).unwrap())
    );
    assert!(
        source
            .value(first)
            .unwrap()
            .publication_eq(&legacy.value(old).unwrap())
    );
    let mut foreign = PublishedValueArenaBuilder::new();
    let id = foreign.reserve().unwrap();
    assert!(
        foreign
            .set_node(id, PublishedNode::SourceArtifact(backing.clone()))
            .is_err()
    );
}

#[test]
fn packed_source_aliases_preserve_logical_roots_and_storage_dependencies() {
    let label = CanonicalLabel::parse("@@//pkg:source").unwrap();
    let sources = [
        AnalysisValue::artifact(AnalysisArtifact::Source(label.clone())),
        AnalysisValue::artifact(AnalysisArtifact::Source(label)),
    ];
    let count = 109;
    let build = |pack: bool| {
        let mut builder = PublishedValueArenaBuilder::new();
        for index in 0..count {
            let id = builder.reserve().unwrap();
            builder
                .set_source_artifact(id, &sources[index % 2])
                .unwrap();
            builder
                .set_original_slot(id, PublishedRootSlot::new(index).unwrap())
                .unwrap();
        }
        if !pack {
            builder.row_counts = Default::default();
        }
        finish(builder).unwrap()
    };
    let packed = build(true);
    let dense = build(false);
    assert!(matches!(packed.0.rows, ArenaRows::Packed(_)));
    assert_eq!(packed.shape().nodes, count);
    assert_eq!(packed.shape().edges, dense.shape().edges);
    assert_eq!(dense.shape().visits - packed.shape().visits, 107 - (1 + 2));
    assert!(packed.shape().bytes < dense.shape().bytes);
    for (id, row) in packed.local_nodes() {
        let PublishedNode::SourceArtifact(artifact) = row else {
            panic!("expected source artifact");
        };
        let anchor = id.index() % 2;
        assert!(
            packed
                .source_artifact(artifact)
                .unwrap()
                .shares_storage_with(&sources[anchor])
        );
        assert_eq!(packed.original_slot(id).unwrap().index(), id.index());
        let reference = packed.value(id).unwrap();
        let mut targets = Vec::new();
        reference
            .visit_storage_edges(|edge| {
                targets.push(edge);
                Ok(())
            })
            .unwrap();
        if id.index() < 2 {
            assert!(targets.is_empty());
        } else {
            let anchor = PublishedNodeId::new(anchor).unwrap();
            assert!(std::ptr::eq(row, packed.node(anchor).unwrap()));
            assert_eq!(targets, [PublishedEdge::Local(anchor)]);
            assert!(!reference.same_original(&packed.value(anchor).unwrap()));
        }
        assert!(reference.publication_eq(&dense.value(id).unwrap()));
    }
    let shared = packed.node(PublishedNodeId(100)).unwrap();
    assert!(std::ptr::eq(
        shared,
        packed.node(PublishedNodeId(102)).unwrap()
    ));
    let mut foreign = PublishedValueArenaBuilder::new();
    let slot = foreign.reserve().unwrap();
    assert!(foreign.set_node(slot, shared.clone()).is_err());
    let groups: &[&[PublishedNodeId]] = &[&[PublishedNodeId(100)], &[PublishedNodeId(107)]];
    let masks =
        |arena: &PublishedValueArena| arena.0.retention_masks(groups, |_, _| Ok(())).unwrap();
    assert_eq!(masks(&packed), masks(&dense));
}

#[test]
fn distinct_source_anchors_with_one_alias_each_share_descriptors() {
    let values = (0..80)
        .map(|index| {
            AnalysisValue::artifact(AnalysisArtifact::Source(
                CanonicalLabel::parse(&format!("@@//pkg:file{index}")).unwrap(),
            ))
        })
        .collect::<Vec<_>>();
    let build = |pack: bool| {
        let mut draft = PublishedValueArenaBuilder::new();
        for value in &values {
            for _ in 0..2 {
                let id = draft.reserve().unwrap();
                draft.set_source_artifact(id, value).unwrap();
                draft
                    .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
                    .unwrap();
            }
        }
        if !pack {
            draft.row_counts = Default::default();
        }
        finish(draft).unwrap()
    };
    let packed = build(true);
    let dense = build(false);
    assert!(matches!(packed.0.rows, ArenaRows::Packed(_)));
    assert_eq!(packed.shape().nodes, dense.shape().nodes);
    assert_eq!(packed.shape().edges, dense.shape().edges);
    assert_eq!(packed.0.row_backings.len(), values.len() * 2);
    assert_eq!(dense.shape().visits - packed.shape().visits, 76);
    assert!(packed.shape().bytes < dense.shape().bytes);
    for index in 0..values.len() {
        let anchor = PublishedNodeId::new(index * 2).unwrap();
        let alias = PublishedNodeId::new(index * 2 + 1).unwrap();
        let value = packed.value(alias).unwrap();
        assert!(std::ptr::eq(value.node(), packed.node(anchor).unwrap()));
        assert!(value.publication_eq(&dense.value(alias).unwrap()));
        assert!(!value.same_original(&packed.value(anchor).unwrap()));
    }
}

#[test]
fn packed_empty_containers_preserve_kinds_roots_and_source_aliases() {
    let source = AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//pkg:source").unwrap(),
    ));
    let build = |pack: bool| {
        let mut draft = PublishedValueArenaBuilder::new();
        let anchor = draft.reserve().unwrap();
        draft.set_source_artifact(anchor, &source).unwrap();
        draft
            .set_original_slot(anchor, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let nonempty = draft.append_edges(&[PublishedEdge::Local(anchor)]).unwrap();
        row(&mut draft, PublishedNode::List(nonempty));
        let empty = draft.append_edges(&[]).unwrap();
        assert_ne!(empty.start, 0);
        for _ in 0..32 {
            row(&mut draft, PublishedNode::List(empty));
            row(&mut draft, PublishedNode::Tuple(empty));
            row(&mut draft, PublishedNode::Set(empty));
            row(&mut draft, PublishedNode::Dictionary(empty));
            let alias = draft.reserve().unwrap();
            draft.set_source_artifact(alias, &source).unwrap();
            draft
                .set_original_slot(alias, PublishedRootSlot::new(alias.index()).unwrap())
                .unwrap();
        }
        if !pack {
            draft.row_counts = Default::default();
        }
        finish(draft).unwrap()
    };

    let packed = build(true);
    let dense = build(false);
    assert!(matches!(packed.0.rows, ArenaRows::Packed(_)));
    assert_eq!(packed.shape().nodes, dense.shape().nodes);
    assert_eq!(packed.shape().edges, dense.shape().edges);
    // 160 elided descriptors, one header and eight lane words.
    assert_eq!(dense.shape().visits - packed.shape().visits, 160 - (1 + 8));
    assert!(packed.shape().bytes < dense.shape().bytes);
    for (id, _) in packed.local_nodes() {
        let value = packed.value(id).unwrap();
        let original = dense.value(id).unwrap();
        assert!(value.publication_eq(&original));
        assert_eq!(value.original_slot(), original.original_slot());
        let dependencies = |value: &PublishedValueRef| {
            let mut edges = Vec::new();
            value
                .visit_storage_edges(|edge| {
                    edges.push(edge);
                    Ok(())
                })
                .unwrap();
            edges
        };
        assert_eq!(dependencies(&value), dependencies(&original));
    }
    let first_list = packed.value(PublishedNodeId(2)).unwrap();
    let second_list = packed.value(PublishedNodeId(7)).unwrap();
    assert!(std::ptr::eq(first_list.node(), second_list.node()));
    assert!(!first_list.same_original(&second_list));
    assert_ne!(first_list.original_slot(), second_list.original_slot());
}

#[test]
fn packed_closed_scalars_keep_their_original_slots_and_values() {
    let build = |pack: bool| {
        let mut draft = PublishedValueArenaBuilder::new();
        for index in 0..64 {
            let scalar = match index % 3 {
                0 => draft.none_leaf(),
                1 => draft.boolean_leaf(false),
                _ => draft.boolean_leaf(true),
            }
            .unwrap();
            row(&mut draft, scalar);
        }
        if !pack {
            draft.row_counts = Default::default();
        }
        finish(draft).unwrap()
    };
    let packed = build(true);
    let dense = build(false);
    assert!(matches!(packed.0.rows, ArenaRows::Packed(_)));
    assert_eq!(packed.shape().nodes, dense.shape().nodes);
    // Three static tags require two bits per code. The dense span needs
    // two code words and a header.
    assert_eq!(dense.shape().visits - packed.shape().visits, 64 - 3);
    assert!(packed.shape().bytes < dense.shape().bytes);
    for (id, _) in packed.local_nodes() {
        let value = packed.value(id).unwrap();
        let original = dense.value(id).unwrap();
        assert!(value.publication_eq(&original));
        assert_eq!(value.original_slot(), original.original_slot());
    }
}

#[test]
fn packed_uniform_empty_lists_retain_only_the_layout_header() {
    let build = |pack: bool| {
        let mut draft = PublishedValueArenaBuilder::new();
        let empty = draft.append_edges(&[]).unwrap();
        for _ in 0..64 {
            row(&mut draft, PublishedNode::List(empty));
        }
        if !pack {
            draft.row_counts = Default::default();
        }
        finish(draft).unwrap()
    };
    let packed = build(true);
    let dense = build(false);
    assert!(matches!(packed.0.rows, ArenaRows::Packed(_)));
    assert_eq!(dense.shape().visits - packed.shape().visits, 64 - 1);
    assert!(packed.shape().bytes < dense.shape().bytes);
    assert!(packed.local_nodes().all(|(id, _)| {
        packed
            .value(id)
            .unwrap()
            .publication_eq(&dense.value(id).unwrap())
    }));
}

#[test]
fn singleton_file_stores_share_artifact_backing_without_sharing_store_facts() {
    use crate::AnalysisDepsetGraphInput;
    use crate::AnalysisDepsetGraphNode;
    use crate::AnalysisDepsetGraphRow;
    use crate::AnalysisDepsetOccurrence;

    let label = CanonicalLabel::parse("@@//pkg:tool").unwrap();
    let source_visits = source_artifact_visits(&label) as usize;
    let files =
        FilesToRunProvider::single_executable_without_support(AnalysisArtifact::Source(label));
    let file = files.executable_file().unwrap();
    let distinct_file = AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//pkg:tool").unwrap(),
    ));

    let mut a = PublishedValueArenaBuilder::new();
    let hidden = a.files_to_run_atom_borrowed(&files).unwrap();
    let body = files.files().file_body_visits() as usize;
    assert!(body > source_visits);
    hidden_files(&mut a, hidden.clone());
    hidden_files(&mut a, hidden);
    let visible = a.native_atom_borrowed(file).unwrap();
    row(&mut a, PublishedNode::Native(visible));
    let a = finish(a).unwrap();
    assert_eq!(
        a.shape().visits + body + source_visits,
        a.0.local_shape.visits
    );

    let mut b = PublishedValueArenaBuilder::new();
    let graph_row = |depth, successors| {
        AnalysisDepsetGraphNode::new(
            AnalysisDepsetOccurrence::new(),
            DepsetOrder::Default,
            depth,
            AnalysisDepsetGraphRow::Successors(successors),
        )
    };
    let roots = AnalysisDepset::from_local_graph(vec![
        graph_row(1, vec![AnalysisDepsetGraphInput::Direct(file.clone())]),
        graph_row(0, vec![]),
    ])
    .unwrap();
    assert!(roots[0].shares_store_with(&roots[1]));
    assert!(roots[1].is_empty());
    for root in &roots {
        let store = b.depset_atom_borrowed(root).unwrap();
        row(&mut b, PublishedNode::Native(store));
    }
    let graph_body = roots[0].file_body_visits() as usize;
    let visible = b.native_atom_borrowed(&distinct_file).unwrap();
    row(&mut b, PublishedNode::Native(visible));
    let b = finish(b).unwrap();
    assert_eq!(b.shape().visits + graph_body, b.0.local_shape.visits);

    for (first, second) in [(&a, &b), (&b, &a)] {
        let mut importer = PublishedValueArenaBuilder::new();
        importer.import(first.clone()).unwrap();
        importer.import(second.clone()).unwrap();
        let raw = a.0.local_shape.visits + b.0.local_shape.visits;
        assert_eq!(
            importer.cached_import_visits(),
            Some(raw - body - graph_body - 2 * source_visits)
        );
    }
}
