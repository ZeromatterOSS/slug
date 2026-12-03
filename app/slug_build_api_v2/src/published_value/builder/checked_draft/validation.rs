use super::*;

#[test]
fn prepared_storage_checks_the_frozen_root_layout_and_ordered_imports() {
    let left = seal(builder(0));
    let right = seal(builder(0));
    let prepare = || {
        let mut draft = builder(0);
        draft.import(left.clone()).unwrap();
        draft.import(right.clone()).unwrap();
        draft.prepare_for_originals(1, 1).unwrap()
    };

    let draft = prepare();
    let imports = draft.imported_arenas();
    let arena = draft
        .bind(Arc::new(Originals {
            roots: 1,
            imports: imports.to_vec(),
        }))
        .unwrap();
    assert!(Arc::ptr_eq(&arena.0.imports, &imports));
    for (roots, imports) in [
        (0, vec![left.clone(), right.clone()]),
        (1, vec![right.clone(), left.clone()]),
    ] {
        assert!(matches!(
            prepare().bind(Arc::new(Originals { roots, imports })),
            Err(PublishedValueError::Invalid("original imports"))
        ));
    }
}

#[test]
fn compact_local_ranges_preserve_aliases_and_all_logical_edges() {
    let make = |inline: bool| {
        let mut b = PublishedValueArenaBuilder::new();
        let first = PublishedEdge::Local(cell(&mut b));
        let second = PublishedEdge::Local(cell(&mut b));
        let edges = [first, second, first, second];
        let range = if inline {
            b.compact_edges(&edges).unwrap()
        } else {
            b.append_edges(&edges).unwrap()
        };
        let row = b.reserve().unwrap();
        b.set_node(row, PublishedNode::List(range)).unwrap();
        b.set_original_slot(row, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let original = binding(&b, 1);
        let arena = b.seal(original).unwrap();
        assert!(arena.edges(range).unwrap().iter().eq(edges));
        (arena, row)
    };
    let (inline, first) = make(true);
    let (stored, second) = make(false);
    assert!(
        inline
            .value(first)
            .unwrap()
            .publication_eq(&stored.value(second).unwrap())
    );
    assert!(matches!(&inline.0.edges, ArenaEdges::Stored(edges) if edges.is_empty()));
    assert_eq!(inline.shape().edges, 4);
    assert_eq!(stored.shape().edges - inline.shape().edges, 4);
    assert_eq!(stored.shape().visits - inline.shape().visits, 4);

    let mut b = builder(0);
    let local = PublishedEdge::Local(PublishedNodeId::new(0).unwrap());
    let high = PublishedEdge::Local(PublishedNodeId::new(1 << 15).unwrap());
    assert!(PublishedEdgeRange::pack_local(&[high]).is_none());
    let wide = b.compact_edges(&[local; 5]).unwrap();
    assert_eq!(wide.inline_len(), 0);
    assert_eq!(b.edges.len(), 5);
}

#[test]
fn packed_backing_preserves_ranges_across_word_boundaries() {
    let build = |pack: bool| {
        let mut b = PublishedValueArenaBuilder::new();
        let first = PublishedEdge::Local(cell(&mut b));
        while b.rows.len() < 128 {
            cell(&mut b);
        }
        let second = PublishedEdge::Local(cell(&mut b));
        b.append_edges(&[second; 3]).unwrap();
        let edges = [first, second, first, first, second, second, first];
        let range = if pack {
            b.compact_edges(&edges)
        } else {
            b.append_edges(&edges)
        }
        .unwrap();
        let root = b.reserve().unwrap();
        b.set_node(root, PublishedNode::List(range)).unwrap();
        b.set_original_slot(root, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let origins = binding(&b, 1);
        let arena = b.seal(origins).unwrap();
        let view = arena.edges(range).unwrap();
        assert!(view.iter().eq(edges));
        assert!(view.iter().rev().eq(edges.into_iter().rev()));
        assert_eq!(view.get(edges.len()), None);
        (arena, root, range)
    };
    let (packed, packed_root, packed_range) = build(true);
    let (stored, stored_root, stored_range) = build(false);
    let ArenaEdges::Packed(words) = &packed.0.edges else {
        panic!("packed backing");
    };
    assert_eq!((words.len, words.words.len()), (10, 2));
    assert_eq!(packed.shape().edges, stored.shape().edges);
    assert_eq!(stored.shape().visits - packed.shape().visits, 8);
    assert_eq!(
        stored.shape().bytes - packed.shape().bytes,
        10 * std::mem::size_of::<PublishedEdge>() - 2 * std::mem::size_of::<u64>()
    );
    assert_eq!(
        packed.edges(packed_range).unwrap(),
        stored.edges(stored_range).unwrap()
    );
    assert!(
        packed
            .value(packed_root)
            .unwrap()
            .publication_eq(&stored.value(stored_root).unwrap())
    );
}

#[test]
fn packed_mixed_backing_preserves_order_and_import_domains() {
    let left = seal(builder(0));
    let right = seal(builder(0));
    let build = |pack: bool| {
        let mut b = PublishedValueArenaBuilder::new();
        let local = PublishedEdge::Local(cell(&mut b));
        let left = PublishedEdge::Imported {
            arena: b.import(left.clone()).unwrap(),
            node: PublishedNodeId::new(0).unwrap(),
        };
        let right = PublishedEdge::Imported {
            arena: b.import(right.clone()).unwrap(),
            node: PublishedNodeId::new(0).unwrap(),
        };
        b.append_edges(&[right]).unwrap();
        let edges = [local, left, right, local, right, left];
        let range = if pack {
            b.compact_edges(&edges)
        } else {
            b.append_edges(&edges)
        }
        .unwrap();
        let root = b.reserve().unwrap();
        b.set_node(root, PublishedNode::List(range)).unwrap();
        b.set_original_slot(root, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let originals = binding(&b, 1);
        let arena = b.seal(originals).unwrap();
        let view = arena.edges(range).unwrap();
        assert!(view.iter().eq(edges));
        assert!(view.iter().rev().eq(edges.into_iter().rev()));
        assert_eq!(view.get(edges.len()), None);
        (arena, root)
    };

    let (packed, packed_root) = build(true);
    let (stored, stored_root) = build(false);
    let ArenaEdges::Packed(words) = &packed.0.edges else {
        panic!("packed backing");
    };
    assert!(matches!(
        words.layout,
        crate::published_value::edge_backing::EdgeWordLayout::Interleaved {
            node_bits: 1,
            import_bits: 2,
        }
    ));
    assert_eq!((words.len, words.words.len()), (7, 1));
    assert_eq!(packed.shape().edges, stored.shape().edges);
    assert_eq!(stored.shape().visits - packed.shape().visits, 6);
    assert_eq!(
        stored.shape().bytes - packed.shape().bytes,
        7 * std::mem::size_of::<PublishedEdge>() - std::mem::size_of::<u64>()
    );
    assert!(
        packed
            .value(packed_root)
            .unwrap()
            .publication_eq(&stored.value(stored_root).unwrap())
    );
}

#[test]
fn invalid_unused_edges_never_commit_and_growth_preserves_original_domains() {
    let mut b = builder(1);
    let before = (b.edges.clone(), b.charged_bytes(), b.charged_visits());
    let valid = PublishedEdge::Local(PublishedNodeId::new(0).unwrap());
    let invalid = PublishedEdge::Local(PublishedNodeId::new(1).unwrap());
    assert!(matches!(
        b.append_edges(&[valid, invalid]),
        Err(PublishedValueError::Invalid("local edge"))
    ));
    assert_eq!(
        (b.edges.clone(), b.charged_bytes(), b.charged_visits()),
        before
    );
    assert!(!b.failed_budget, "unchanged invalid-append contract");
    assert!(
        b.append_edges(&[PublishedEdge::Imported {
            arena: PublishedImportId::new(0).unwrap(),
            node: PublishedNodeId::new(0).unwrap()
        }])
        .is_err()
    );
    assert_eq!(b.edges, before.0);
    let prior = seal(builder(0));
    let foreign = seal(builder(0));
    let weak = Arc::downgrade(&prior.0);
    let import = b.import(prior.clone()).unwrap();
    let count = b.edges.len();
    assert!(
        b.append_edges(&[PublishedEdge::Imported {
            arena: import,
            node: PublishedNodeId::new(1).unwrap()
        }])
        .is_err()
    );
    assert_eq!(b.edges.len(), count);
    let imported = PublishedEdge::Imported {
        arena: import,
        node: PublishedNodeId::new(0).unwrap(),
    };
    b.append_edges(&[imported]).unwrap();
    let another = b.import(foreign.clone()).unwrap();
    assert_ne!(another, import);
    cell(&mut b);
    b.append_edges(&[valid]).unwrap();
    let arena = seal(b);
    let ArenaEdges::Stored(edges) = &arena.0.edges else {
        panic!("mixed backing");
    };
    assert_eq!(edges.as_ref(), &[valid, imported, valid]);
    assert!(Arc::ptr_eq(&arena.imports()[import.index()].0, &prior.0));
    drop((prior, foreign));
    assert!(weak.upgrade().is_some());
    drop(arena);
    assert!(weak.upgrade().is_none());
}

#[test]
fn incomplete_rows_late_slots_and_projection_cycles_still_refuse_and_release() {
    let prior = seal(builder(0));
    let weak = Arc::downgrade(&prior.0);
    let mut b = builder(0);
    b.import(prior.clone()).unwrap();
    let unfinished = b.reserve().unwrap();
    b.append_edges(&[PublishedEdge::Local(unfinished)]).unwrap();
    let originals = binding(&b, 0);
    let binding_weak = Arc::downgrade(&originals);
    drop(prior);
    assert!(matches!(
        b.seal(originals),
        Err(PublishedValueError::Invalid("incomplete row"))
    ));
    assert!(weak.upgrade().is_none() && binding_weak.upgrade().is_none());

    let mut b = builder(0);
    b.set_original_slot(
        PublishedNodeId::new(0).unwrap(),
        PublishedRootSlot::new(0).unwrap(),
    )
    .unwrap();
    let originals = binding(&b, 0);
    assert!(matches!(
        b.seal(originals),
        Err(PublishedValueError::Invalid("original slot"))
    ));

    let mut b = PublishedValueArenaBuilder::new();
    let a = b.reserve().unwrap();
    let z = b.reserve().unwrap();
    let ar = b.append_edges(&[PublishedEdge::Local(z)]).unwrap();
    let zr = b.append_edges(&[PublishedEdge::Local(a)]).unwrap();
    b.set_node(a, PublishedNode::List(ar)).unwrap();
    b.set_node(z, PublishedNode::List(zr)).unwrap();
    b.set_original_slot(a, PublishedRootSlot::new(0).unwrap())
        .unwrap();
    b.set_original_slot(z, PublishedRootSlot::new(1).unwrap())
        .unwrap();
    let originals = binding(&b, 2);
    assert!(matches!(
        b.seal(originals),
        Err(PublishedValueError::Unsupported("cyclic native projection"))
    ));
}
