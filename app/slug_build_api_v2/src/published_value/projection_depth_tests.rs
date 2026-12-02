use super::*;

fn validate(
    rows: &[Option<PublishedNode>],
    edges: &[PublishedEdge],
    depset_inputs: &[u64],
    imports: &[PublishedValueArena],
) -> Result<(usize, usize), PublishedValueError> {
    let layout = draft_layout(rows, edges, depset_inputs)?;
    let mut incoming = vec![0; rows.len()];
    let adjacency = adjacency(layout, rows, edges, depset_inputs, imports, &mut incoming)?;
    validate_ordered(rows, &adjacency, imports, incoming, |_, _| Ok(()))
}

fn local(index: usize) -> PublishedEdge {
    PublishedEdge::Local(PublishedNodeId::new(index).unwrap())
}

#[test]
fn packed_depset_inputs_keep_the_full_edge_id_domains() {
    assert_eq!(std::mem::size_of::<PublishedDepsetInput>(), 8);
    for index in [0, NODE_LIMIT - 1] {
        let node = PublishedNodeId::new(index).unwrap();
        for edge in [
            PublishedEdge::Local(node),
            PublishedEdge::Imported {
                arena: PublishedImportId::new(index).unwrap(),
                node,
            },
        ] {
            let direct = PublishedDepsetInput::direct(edge);
            let transitive = PublishedDepsetInput::transitive(edge);
            assert_eq!(direct.edge(), edge);
            assert_eq!(transitive.edge(), edge);
            assert!(!direct.is_transitive());
            assert!(transitive.is_transitive());
        }
    }
}
fn empty() -> PublishedNode {
    PublishedNode::Struct {
        names: Arc::from([]),
        values: PublishedEdgeRange { start: 0, len: 0 },
    }
}
fn depset(inputs: &mut Vec<u64>, depth: usize, input: PublishedDepsetInput) -> PublishedNode {
    let start = inputs.len() as u32;
    inputs.push(input.stored_word());
    PublishedNode::Depset(PublishedDepset {
        order: crate::DepsetOrder::Default,
        element_type: AnalysisValueType::Struct,
        depth,
        occurrence: crate::AnalysisDepsetOccurrence::new(),
        successors: PublishedDepsetRange::stored(start, 1),
    })
}
fn list(rows: &mut Vec<Option<PublishedNode>>, edges: &mut Vec<PublishedEdge>, child: usize) {
    let start = edges.len() as u32;
    edges.push(local(child));
    rows.push(Some(PublishedNode::List(PublishedEdgeRange {
        start,
        len: 1,
    })));
}
fn chain(depth: usize) -> (Vec<Option<PublishedNode>>, Vec<u64>) {
    // Root-first numbering forces the full typed chain onto the explicit
    // traversal stack; completed bottom-up memo entries cannot mask recursion.
    let mut rows = Vec::new();
    let mut inputs = Vec::new();
    for index in 0..depth {
        rows.push(Some(depset(
            &mut inputs,
            depth - index,
            if index + 1 == depth {
                PublishedDepsetInput::direct(local(depth))
            } else {
                PublishedDepsetInput::transitive(local(index + 1))
            },
        )));
    }
    rows.push(Some(empty()));
    (rows, inputs)
}

#[test]
fn typed_transitive_depth_is_iterative_and_keeps_ordinary_payload_height() {
    let (mut rows, inputs) = chain(crate::depset::MAX_DEPTH);
    let mut edges = Vec::new();
    assert_eq!(validate(&rows, &edges, &inputs, &[]).unwrap(), (1, 1));
    // A completed zero-weight suffix must still compose with every enclosing
    // ordinary container, even when numbered before those containers.
    let mut child = 0;
    for _ in 0..DEPTH_LIMIT - 1 {
        list(&mut rows, &mut edges, child);
        child = rows.len() - 1;
    }
    assert_eq!(
        validate(&rows, &edges, &inputs, &[]).unwrap(),
        (DEPTH_LIMIT, DEPTH_LIMIT)
    );
    let child = rows.len() - 1;
    list(&mut rows, &mut edges, child);
    assert_eq!(
        validate(&rows, &edges, &inputs, &[]),
        Err(PublishedValueError::Limit("projection depth"))
    );
}

#[test]
fn typed_zero_weight_edges_validate_class_and_detect_active_cycles() {
    let mut inputs = Vec::new();
    let cyclic = vec![
        Some(depset(
            &mut inputs,
            1,
            PublishedDepsetInput::transitive(local(1)),
        )),
        Some(depset(
            &mut inputs,
            1,
            PublishedDepsetInput::transitive(local(0)),
        )),
    ];
    assert_eq!(
        validate(&cyclic, &[], &inputs, &[]),
        Err(PublishedValueError::Unsupported("cyclic native projection"))
    );
    let wrong_class = vec![
        Some(empty()),
        Some(depset(
            &mut inputs,
            1,
            PublishedDepsetInput::transitive(local(0)),
        )),
    ];
    assert_eq!(
        validate(&wrong_class, &[], &inputs, &[]),
        Err(PublishedValueError::Invalid("transitive depset"))
    );
    let too_deep = vec![
        Some(empty()),
        Some(depset(
            &mut inputs,
            crate::depset::MAX_DEPTH + 1,
            PublishedDepsetInput::direct(local(0)),
        )),
    ];
    assert_eq!(
        validate(&too_deep, &[], &inputs, &[]),
        Err(PublishedValueError::Limit("depset depth"))
    );
}

#[derive(Debug)]
struct Originals(usize);
impl PublishedOriginalBinding for Originals {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn root_count(&self) -> usize {
        self.0
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &[]
    }
}
fn imported_chain(depth: usize) -> (PublishedValueArena, PublishedNodeId) {
    let mut b = PublishedValueArenaBuilder::new();
    let mut prior = b.reserve().unwrap();
    b.set_node(prior, empty()).unwrap();
    b.set_original_slot(prior, PublishedRootSlot::new(prior.index()).unwrap())
        .unwrap();
    for _ in 0..depth {
        let next = b.reserve().unwrap();
        let range = b.append_edges(&[PublishedEdge::Local(prior)]).unwrap();
        b.set_node(next, PublishedNode::List(range)).unwrap();
        b.set_original_slot(next, PublishedRootSlot::new(next.index()).unwrap())
            .unwrap();
        prior = next;
    }
    (b.seal(Arc::new(Originals(depth + 1))).unwrap(), prior)
}

#[test]
fn weighted_complete_height_preserves_imported_closure_and_scratch_overflow() {
    for (depth, expected) in [
        (7, Ok((1, 8))),
        (
            DEPTH_LIMIT,
            Err(PublishedValueError::Limit("projection depth")),
        ),
    ] {
        let (prior, top) = imported_chain(depth);
        let imported = PublishedEdge::Imported {
            arena: PublishedImportId::new(0).unwrap(),
            node: top,
        };
        let rows = [Some(PublishedNode::List(PublishedEdgeRange {
            start: 0,
            len: 1,
        }))];
        assert_eq!(validate(&rows, &[imported], &[], &[prior]), expected);
    }
    assert!(scratch_bytes(usize::MAX, 0).is_none());
    assert!(scratch_bytes(0, usize::MAX).is_none());
    let rows = 3501usize;
    let refs = 3500usize;
    assert_eq!(
        scratch_bytes(rows, refs).unwrap(),
        refs * std::mem::size_of::<PublishedDepsetInput>()
            + (rows + 1) * std::mem::size_of::<u32>()
            + rows
                * (std::mem::size_of::<u32>()
                    + std::mem::size_of::<u16>()
                    + std::mem::size_of::<PublishedNodeId>())
            + 5 * std::mem::size_of::<Vec<u32>>()
    );
}

#[test]
fn expanded_adjacency_forecast_counts_shared_range_references_before_growth() {
    let range = PublishedEdgeRange { start: 0, len: 1 };
    let rows = [
        Some(empty()),
        Some(PublishedNode::List(range)),
        Some(PublishedNode::List(range)),
    ];
    let layout = draft_layout(&rows, &[local(0)], &[]).unwrap();
    let bytes = layout.scratch_bytes().unwrap();
    assert_eq!(bytes, scratch_bytes(3, 2).unwrap());
    assert!(bytes > scratch_bytes(3, 1).unwrap());
    assert!(matches!(
        draft_layout(&[None], &[], &[]),
        Err(PublishedValueError::Invalid("incomplete row"))
    ));
}

#[test]
fn compact_adjacency_refuses_growth_beyond_the_counted_layout() {
    let range = PublishedEdgeRange { start: 0, len: 1 };
    let rows = [
        Some(empty()),
        Some(PublishedNode::List(range)),
        Some(PublishedNode::List(range)),
    ];
    let edges = [local(0)];
    let layout = ProjectionLayout {
        rows: rows.len(),
        references: 1,
    };
    assert!(matches!(
        adjacency(layout, &rows, &edges, &[], &[], &mut [0; 3]),
        Err(PublishedValueError::Invalid("projection reference count"))
    ));
}
