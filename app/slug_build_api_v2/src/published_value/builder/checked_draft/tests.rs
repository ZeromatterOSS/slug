use super::*;

#[derive(Debug)]
struct Originals {
    roots: usize,
    imports: Vec<PublishedValueArena>,
}
impl PublishedOriginalBinding for Originals {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn root_count(&self) -> usize {
        self.roots
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &self.imports
    }
}
fn binding(b: &PublishedValueArenaBuilder, roots: usize) -> Arc<Originals> {
    Arc::new(Originals {
        roots,
        imports: b.imports().to_vec(),
    })
}
fn cell(b: &mut PublishedValueArenaBuilder) -> PublishedNodeId {
    let id = b.reserve().unwrap();
    b.set_node(id, PublishedNode::Cell { contents: None })
        .unwrap();
    id
}
fn builder(count: usize) -> PublishedValueArenaBuilder {
    let mut b = PublishedValueArenaBuilder::new();
    let id = cell(&mut b);
    b.append_edges(&vec![PublishedEdge::Local(id); count])
        .unwrap();
    b
}
fn seal(b: PublishedValueArenaBuilder) -> PublishedValueArena {
    let originals = binding(&b, 0);
    b.seal(originals).unwrap()
}
fn raw(
    b: &PublishedValueArenaBuilder,
) -> Result<retained_facts::LocalRetainedFacts, PublishedValueError> {
    retained_facts::local_visits(
        &b.rows,
        &b.edges,
        &b.slots,
        &b.imports,
        b.owner_roots.len(),
        0,
        &mut 0,
        &mut 0,
        &mut 0,
        &mut false,
    )
    .map(|(facts, _)| facts)
}

#[test]
fn real_unused_backing_crosses_raw_work_limit_and_seals_with_every_fact() {
    let b = builder(NODE_LIMIT);
    assert_eq!(
        b.charged_visits(),
        1,
        "one real reserved Cell, no work padding"
    );
    assert_eq!(b.rows.len(), 1);
    assert_eq!(b.edges.len(), NODE_LIMIT);
    assert!(matches!(
        raw(&b),
        Err(PublishedValueError::Limit("retained certificate work"))
    ));
    let arena = seal(b);
    assert_eq!(
        arena.shape().visits,
        NODE_LIMIT + 2,
        "row + all backing + one absent-mapping descriptor"
    );
    assert_eq!(arena.0.local_shape.visits, NODE_LIMIT + 2);
    assert_eq!(arena.shape().nodes, 1);
    assert_eq!(arena.shape().edges, 0);
    assert_eq!(arena.shape().depth, 0);
    assert!(arena.shape().bytes < 64 * 1024 * 1024);
    let ArenaEdges::Stored(edges) = &arena.0.edges else {
        panic!("explicit appended backing");
    };
    assert_eq!(edges.len(), NODE_LIMIT);
    assert!(
        edges
            .iter()
            .all(|e| *e == PublishedEdge::Local(PublishedNodeId::new(0).unwrap()))
    );
    assert!(
        arena
            .original_slot(PublishedNodeId::new(0).unwrap())
            .is_none()
    );
    assert!(arena.imports().is_empty() && arena.owners().is_empty() && arena.sources().is_empty());
    assert_eq!(arena.originals().root_count(), 0);
}

#[test]
fn small_raw_full_counts_and_semantic_equality_survive_checked_seal() {
    for count in [0, 1, 17] {
        let b = builder(count);
        let full = raw(&b).unwrap();
        assert_eq!((full.total, full.source, full.native), (2 + count, 0, 0));
        let left = seal(b);
        let right = seal(builder(count));
        assert_eq!(left.shape().visits, full.total);
        assert_ne!(
            left.identity(),
            right.identity(),
            "foreign actual arenas remain distinct"
        );
        let id = PublishedNodeId::new(0).unwrap();
        assert!(
            left.value(id)
                .unwrap()
                .publication_eq(&right.value(id).unwrap())
        );
    }
    let mut b = builder(3);
    let id = b.reserve().unwrap();
    b.set_node(
        id,
        PublishedNode::Cell {
            contents: Some(PublishedEdge::Local(PublishedNodeId::new(0).unwrap())),
        },
    )
    .unwrap();
    let full = raw(&b).unwrap();
    assert_eq!(
        full.total, 8,
        "two rows, three stored edges, one inline, two slots"
    );
    let arena = seal(b);
    assert_eq!(arena.shape().visits, 7);
    assert!(
        !arena
            .value(PublishedNodeId::new(0).unwrap())
            .unwrap()
            .publication_eq(&arena.value(id).unwrap())
    );
}

#[test]
fn checked_packed_depset_and_inline_variable_facts_use_constant_seal_work() {
    let mut measured_work = None;
    for count in [0, 1, 3, 4, 1024] {
        let mut builder = PublishedValueArenaBuilder::new();
        let leaf = cell(&mut builder);
        let edge = PublishedEdge::Local(leaf);
        let prior_edges = builder.local_shape().edges;
        let depset = builder.reserve().unwrap();
        builder
            .set_depset(
                depset,
                crate::DepsetOrder::Default,
                AnalysisValueType::Function,
                1,
                crate::AnalysisDepsetOccurrence::new(),
                &vec![PublishedDepsetInput::direct(edge); count],
            )
            .unwrap();
        assert!(builder.depset_inputs.is_empty());
        assert_eq!(builder.local_shape().edges - prior_edges, count);
        builder
            .set_original_slot(depset, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let variables = PublishedNode::CcVariables(PublishedCcVariables {
            occurrence: crate::cc_variables::CcVariablesOccurrence::new(),
            kind: crate::cc_variables::CcVariablesKind::Map,
            parent: None,
            locals: (0..count).map(|i| (i.to_string().into(), edge)).collect(),
            seed: Arc::from([]),
        });
        let id = builder.reserve().unwrap();
        builder.set_node(id, variables).unwrap();
        builder
            .set_original_slot(id, PublishedRootSlot::new(1).unwrap())
            .unwrap();
        let originals = binding(&builder, 2);
        let (raw, _) = retained_facts::raw_local_visits(
            retained_facts::Draft {
                rows: &builder.rows,
                edges: EdgeView::Stored(&builder.edges),
                depset_inputs: &builder.depset_inputs,
                imports: &builder.imports,
            },
            &builder.slots,
            0,
            originals.root_count(),
            &mut 0,
            &mut 0,
            &mut 0,
            &mut false,
        )
        .unwrap();
        let mut work = 0;
        let (checked, _) = builder
            .certify_local(
                (originals.root_count(), originals.retained_root_records()),
                &mut work,
            )
            .unwrap();
        assert_eq!(checked.total, 8 + 2 * count);
        assert_eq!(checked.total, raw.total);
        assert_eq!((checked.source, checked.native), (raw.source, raw.native));
        assert_eq!(work, *measured_work.get_or_insert(work));
        builder.seal(originals).unwrap();
    }
}

#[test]
fn fixed_view_reads_are_prepaid_and_actual_type_storage_is_bounded() {
    use std::mem::size_of;
    assert_eq!(size_of::<CheckedDraft<'_>>(), 7 * size_of::<usize>());
    let expected = 32 * size_of::<usize>();
    let (mut work, mut bytes, mut scratch, mut failed) = (0, 0, 0, false);
    retained_facts::prepare_checked_draft(
        &mut work,
        NODE_LIMIT,
        &mut bytes,
        &mut scratch,
        &mut failed,
    )
    .unwrap();
    assert_eq!(
        (work, bytes, scratch, failed),
        (10, expected, expected, false)
    );
    for (remaining, ok) in [(10, true), (9, false)] {
        let (mut work, mut bytes, mut scratch, mut failed) = (NODE_LIMIT - remaining, 0, 0, false);
        let result = retained_facts::prepare_checked_draft(
            &mut work,
            NODE_LIMIT,
            &mut bytes,
            &mut scratch,
            &mut failed,
        );
        assert_eq!(result.is_ok(), ok);
        assert_eq!(work, NODE_LIMIT);
        assert_eq!(failed, !ok);
        assert_eq!(
            (bytes, scratch),
            if ok { (expected, expected) } else { (0, 0) }
        );
    }
}

#[path = "validation.rs"]
mod validation;

#[path = "slot_count.rs"]
mod slot_count;
