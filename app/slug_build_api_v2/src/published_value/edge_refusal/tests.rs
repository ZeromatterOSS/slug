use super::super::import_accounting::tests::finish;
use super::*;

fn refusal(error: PublishedValueError) -> Box<PublicationEdgeRefusal> {
    assert!(error.is_limit());
    let PublishedValueError::EdgeBudget(refusal) = error else {
        panic!("edge refusal");
    };
    refusal
}

// Real two-row descriptors and corresponding native originals, reused by both
// the mixed ledger boundary and genuine nested-import body discriminator.
fn tuple_builder(stored: bool) -> PublishedValueArenaBuilder {
    let mut b = PublishedValueArenaBuilder::new();
    let leaf = b.reserve().unwrap();
    let atom = b.native_atom(AnalysisValue::none()).unwrap();
    b.set_node(leaf, PublishedNode::Native(atom)).unwrap();
    b.set_original_slot(leaf, PublishedRootSlot::new(0).unwrap())
        .unwrap();
    let edges = [PublishedEdge::Local(leaf)];
    let range = if stored {
        b.append_edges(&edges)
    } else {
        b.compact_edges(&edges)
    }
    .unwrap();
    let tuple = b.reserve().unwrap();
    b.set_node(tuple, PublishedNode::Tuple(range)).unwrap();
    b.set_original_slot(tuple, PublishedRootSlot::new(1).unwrap())
        .unwrap();
    b
}
#[derive(Debug)]
struct Originals([AnalysisValue; 2]);
impl PublishedOriginalBinding for Originals {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn root_count(&self) -> usize {
        self.0.len()
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &[]
    }
}
fn prior(stored: bool) -> PublishedValueArena {
    let mut b = tuple_builder(stored);
    assert_eq!(b.local_shape().edges, 1 + usize::from(stored));
    b.charge_bytes(
        std::mem::size_of::<Originals>()
            + 2 * std::mem::size_of::<usize>()
            + 4 * std::mem::size_of::<AnalysisValue>(),
    )
    .unwrap();
    b.seal(Arc::new(Originals([
        AnalysisValue::none(),
        AnalysisValue::tuple(vec![AnalysisValue::none()]),
    ])))
    .unwrap()
}

fn wide_prior(uses: usize) -> PublishedValueArena {
    const WIDTH: usize = 1024;
    let mut b = PublishedValueArenaBuilder::new();
    let leaf = b.reserve().unwrap();
    let atom = b.native_atom(AnalysisValue::none()).unwrap();
    b.set_node(leaf, PublishedNode::Native(atom)).unwrap();
    b.set_original_slot(leaf, PublishedRootSlot::new(0).unwrap())
        .unwrap();
    let range = b
        .append_edges(&[PublishedEdge::Local(leaf); WIDTH])
        .unwrap();
    for _ in 0..uses / WIDTH {
        let row = b.reserve().unwrap();
        b.set_node(row, PublishedNode::Tuple(range)).unwrap();
        b.set_original_slot(row, PublishedRootSlot::new(row.index()).unwrap())
            .unwrap();
    }
    let arena = finish(b).unwrap();
    assert_eq!(arena.0.local_shape.edges, uses);
    arena
}

fn wide_priors() -> [PublishedValueArena; 2] {
    // Each donor retains its own checked backing within the local limit.
    let uses = (RETAINED_CLOSURE_EDGE_LIMIT - EDGE_LIMIT) / 2;
    [wide_prior(uses), wide_prior(uses)]
}

#[test]
fn sealed_edge_membership_governs_import_boundary_for_both_backings() {
    let wide = wide_priors();
    let wide_uses = RETAINED_CLOSURE_EDGE_LIMIT - EDGE_LIMIT;
    for stored in [false, true] {
        let arena = prior(stored);
        assert_eq!(arena.0.local_shape.edges, 1);
        assert_eq!(arena.shape().edges, 1);

        let at_limit = || {
            let mut b = PublishedValueArenaBuilder::new();
            for donor in &wide {
                b.import(donor.clone()).unwrap();
            }
            // The member and stored declaration each count once.
            b.charge_owner_edges(EDGE_LIMIT - b.owner_edges - 2)
                .unwrap();
            let id = b.import(arena.clone()).unwrap();
            (b, id)
        };
        let (mut exact, id) = at_limit();
        assert_eq!(exact.imported_edges, wide_uses + 1);
        assert_eq!(exact.local_shape().edges, EDGE_LIMIT - 1);
        let visits = exact.charged_visits();
        exact.audit_arena_closure(&arena, 0).unwrap();
        assert_eq!(exact.import(arena.clone()).unwrap(), id);
        assert_eq!(exact.imports().len(), wide.len() + 1);
        assert!(exact.charged_visits() > visits);
        assert_eq!(
            finish(exact).unwrap().shape().edges,
            RETAINED_CLOSURE_EDGE_LIMIT
        );

        let (mut over, id) = at_limit();
        let refusal = refusal(over.import(prior(stored)).unwrap_err());
        assert_eq!(refusal.context(), PublicationEdgeContext::ImportBody);
        assert_eq!(refusal.requested_edges(), 1);
        assert_eq!(refusal.limit_edges(), EDGE_LIMIT);
        assert_eq!(refusal.joint_limit_edges(), RETAINED_CLOSURE_EDGE_LIMIT);
        assert_eq!(refusal.checked_owner_total(), Some(EDGE_LIMIT - 1));
        assert_eq!(refusal.checked_local_total(), Some(EDGE_LIMIT - 1));
        assert_eq!(
            refusal.checked_joint_before(),
            Some(RETAINED_CLOSURE_EDGE_LIMIT)
        );
        assert_eq!(
            refusal.checked_joint_total(),
            Some(RETAINED_CLOSURE_EDGE_LIMIT + 1)
        );
        assert_eq!(over.imported_edges, wide_uses + 1);
        assert_eq!(over.imports().len(), wide.len() + 1);
        assert!(over.matches_import(id, &arena));
        assert!(over.charge_visit().is_err());
    }
}

#[test]
fn sealed_import_diamond_counts_each_declaration_and_the_shared_body_once() {
    let branch = |leaf: PublishedValueArena| {
        let mut b = PublishedValueArenaBuilder::new();
        b.import(leaf).unwrap();
        let arena = finish(b).unwrap();
        assert_eq!(arena.0.local_shape.edges, 1);
        assert_eq!(arena.shape().edges, 2);
        arena
    };
    let leaf = prior(true);
    let left = branch(leaf.clone());
    let right = branch(leaf);
    let join = |right| {
        let mut b = PublishedValueArenaBuilder::new();
        b.import(left.clone()).unwrap();
        b.import(right).unwrap();
        finish(b).unwrap()
    };
    let shared = join(right);
    let distinct = join(branch(prior(true)));
    assert_eq!(shared.0.local_shape.edges, 2);
    assert_eq!(distinct.0.local_shape.edges, 2);
    assert_eq!(shared.shape().edges, 5);
    assert_eq!(distinct.shape().edges, 6);
}

#[test]
fn exact_mixed_edge_boundary_keeps_all_components_and_prior_poison() {
    let mut b = tuple_builder(true);
    b.import(prior(true)).unwrap();
    let (direct, inline, imported) = (b.edges.len(), b.inline_edges, b.imported_edges);
    assert_eq!((direct, inline, imported), (1, 1, 1));
    let left = EDGE_LIMIT - inline - b.owner_edges - direct.max(imported);
    b.charge_owner_edges(left).unwrap();
    b.charge_owner_edges(0).unwrap();
    let before = b.owner_edges;
    let error = b.charge_owner_edge().unwrap_err();
    let s = refusal(error.clone());
    assert_eq!(s.context(), PublicationEdgeContext::Local);
    assert_eq!(
        (s.used_owner_edges(), s.requested_edges(), s.limit_edges()),
        (before, 1, EDGE_LIMIT)
    );
    assert_eq!(
        (s.direct_edges(), s.inline_edges(), s.imported_edges()),
        (direct, inline, imported)
    );
    assert_eq!(s.checked_owner_total(), Some(before + 1));
    assert_eq!(s.checked_local_before(), Some(EDGE_LIMIT));
    assert_eq!(s.checked_local_total(), Some(EDGE_LIMIT + 1));
    assert_eq!(s.checked_joint_before(), Some(EDGE_LIMIT));
    assert_eq!(s.checked_joint_total(), Some(EDGE_LIMIT + 1));
    assert_eq!((s.owner_body_edges(), s.shared_body_edges()), (0, 0));
    assert!(!s.prior_poisoned());
    assert_eq!(b.owner_edges, before);
    let poisoned = refusal(b.charge_owner_edges(0).unwrap_err());
    assert!(poisoned.prior_poisoned());
    assert_eq!(poisoned.checked_local_total(), Some(EDGE_LIMIT));
    assert_eq!(poisoned.checked_joint_total(), Some(EDGE_LIMIT));
    assert_eq!(b.owner_edges, before);
    assert!(b.reserve().is_err());
    assert_eq!(error, error.clone());
}

#[test]
fn stored_row_membership_fits_the_joint_limit_without_recounting_backing() {
    let mut b = tuple_builder(true);
    for donor in wide_priors() {
        b.import(donor).unwrap();
    }
    b.import(prior(true)).unwrap();
    b.import(prior(true)).unwrap();
    let PublishedNode::Tuple(range) = b.node(PublishedNodeId::new(1).unwrap()).unwrap() else {
        panic!("expected stored tuple");
    };
    let range = *range;
    let target = b.reserve().unwrap();
    let padding =
        RETAINED_CLOSURE_EDGE_LIMIT - b.inline_edges - b.owner_edges - b.imported_edges - 1;
    b.charge_owner_edges(padding).unwrap();
    b.set_node(target, PublishedNode::Tuple(range)).unwrap();
    let local = b.edges.len() + b.inline_edges + b.owner_edges;
    let joint = b.inline_edges + b.owner_edges + b.imported_edges;
    assert_eq!(local, EDGE_LIMIT - 1);
    assert_eq!(joint, RETAINED_CLOSURE_EDGE_LIMIT);
    assert_eq!(joint + b.edges.len(), RETAINED_CLOSURE_EDGE_LIMIT + 1);

    let next = b.reserve().unwrap();
    let s = refusal(b.set_node(next, PublishedNode::Tuple(range)).unwrap_err());
    assert_eq!(s.context(), PublicationEdgeContext::RowReferences);
    assert_eq!(s.requested_edges(), 1);
    assert_eq!(s.checked_local_before(), Some(EDGE_LIMIT - 1));
    assert_eq!(s.checked_local_total(), Some(EDGE_LIMIT));
    assert_eq!(s.checked_joint_before(), Some(RETAINED_CLOSURE_EDGE_LIMIT));
    assert_eq!(
        s.checked_joint_total(),
        Some(RETAINED_CLOSURE_EDGE_LIMIT + 1)
    );
    assert!(b.node(next).is_err());
    assert_eq!(b.inline_edges, 2);
    assert!(b.charge_visit().is_err());
}

#[test]
fn direct_backing_refusal_leaves_the_logical_edge_total_unchanged() {
    let mut b = tuple_builder(true);
    b.charge_owner_edges(EDGE_LIMIT - 2).unwrap();
    let leaf = PublishedEdge::Local(PublishedNodeId::new(0).unwrap());
    let s = refusal(b.append_edges(&[leaf]).unwrap_err());
    assert_eq!(s.context(), PublicationEdgeContext::DirectBacking);
    assert_eq!(s.requested_edges(), 1);
    assert_eq!(s.checked_local_before(), Some(EDGE_LIMIT));
    assert_eq!(s.checked_local_total(), Some(EDGE_LIMIT + 1));
    assert_eq!(s.checked_joint_before(), Some(EDGE_LIMIT - 1));
    assert_eq!(s.checked_joint_total(), Some(EDGE_LIMIT - 1));
    assert_eq!(b.edges, [leaf]);
    assert!(b.charge_visit().is_err());
}

#[test]
fn scalar_overflow_is_distinct_from_threshold_and_stays_poisoned() {
    let mut b = PublishedValueArenaBuilder::new();
    b.owner_edges = usize::MAX; // Explicit test-only impossible-size scalar state.
    let s = refusal(b.charge_owner_edge().unwrap_err());
    assert_eq!(s.checked_owner_total(), None);
    assert_eq!(s.checked_local_before(), Some(usize::MAX));
    assert_eq!(s.checked_local_total(), None);
    assert_eq!(s.checked_joint_before(), Some(usize::MAX));
    assert_eq!(s.checked_joint_total(), None);
    assert!(!s.prior_poisoned());
    assert_eq!(b.owner_edges, usize::MAX);
    assert!(refusal(b.charge_owner_edges(0).unwrap_err()).prior_poisoned());
    let mut b = PublishedValueArenaBuilder::new();
    b.owner_edges = 1;
    b.inline_edges = usize::MAX;
    let s = refusal(b.charge_owner_edges(0).unwrap_err());
    assert_eq!(s.checked_owner_total(), Some(1));
    assert_eq!(s.checked_local_before(), None);
    assert_eq!(s.checked_local_total(), None);
    assert_eq!(s.checked_joint_before(), None);
    assert_eq!(s.checked_joint_total(), None);
    assert!(!s.prior_poisoned());
    assert_eq!((b.owner_edges, b.inline_edges), (1, usize::MAX));
    assert!(b.charge_visit().is_err());

    let mut backing = tuple_builder(true);
    backing.owner_edges = usize::MAX - 1;
    let s = refusal(backing.charge_owner_edges(0).unwrap_err());
    assert_eq!(s.checked_local_before(), None);
    assert_eq!(s.checked_local_total(), None);
    assert_eq!(s.checked_joint_before(), Some(usize::MAX));
    assert_eq!(s.checked_joint_total(), Some(usize::MAX));
}

#[derive(Debug, Allocative)]
struct Part {
    id: u8,
    members: [u8; 2],
    imports: Vec<PublishedValueArena>,
    inputs: Vec<SharedPublicationInput>,
}
impl StructuralFunctionOwnerPart for Part {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn eq_part(&self, other: &dyn StructuralFunctionOwnerPart) -> bool {
        // This finite fixture closes each id over one immutable input set.
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|o| o.id == self.id)
    }
    fn hash_part(&self, h: &mut dyn std::hash::Hasher) {
        h.write_u8(self.id);
    }
    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.imports.capacity() * std::mem::size_of::<PublishedValueArena>()
            + self.inputs.capacity() * std::mem::size_of::<SharedPublicationInput>()
    }
    fn retained_shape(&self) -> PublicationShape {
        PublicationShape {
            edges: self.members.len() + self.imports.len() + self.inputs.len(),
            bytes: self.retained_bytes(),
            visits: 1 + self.members.len() + self.imports.len() + self.inputs.len(),
            ..PublicationShape::default()
        }
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &self.imports
    }
    fn shared_inputs(&self) -> &[SharedPublicationInput] {
        &self.inputs
    }
}
fn owner(
    id: u8,
    imports: Vec<PublishedValueArena>,
    inputs: Vec<SharedPublicationInput>,
) -> FunctionEvaluationOwner {
    let part = Arc::new(Part {
        id,
        members: [1, 2],
        imports,
        inputs,
    });
    FunctionEvaluationOwner::new(FunctionOwnerDomain::BzlLoad, part.clone(), part).unwrap()
}
#[derive(Debug, Allocative)]
struct Fact([u8; 3]);
impl ImmutablePublicationInput for Fact {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn retained_shape(&self) -> PublicationShape {
        PublicationShape {
            edges: self.0.len(),
            bytes: std::mem::size_of::<Self>(),
            visits: 1,
            ..PublicationShape::default()
        }
    }
}

#[test]
fn actual_owner_import_and_nested_shared_bodies_keep_first_context_and_guards() {
    let o = owner(0, vec![], vec![]);
    let body = o.intrinsic_shape().edges;
    let mut b = PublishedValueArenaBuilder::new();
    b.charge_owner_edges(EDGE_LIMIT - body).unwrap();
    let bytes = b.bytes;
    let s = refusal(b.audit_owner_shape(&o).unwrap_err());
    assert_eq!(s.context(), PublicationEdgeContext::OwnerBody);
    assert_eq!(s.requested_edges(), body);
    assert_eq!(s.checked_joint_total(), Some(EDGE_LIMIT + 1));
    assert_eq!(s.owner_body_edges(), 0);
    assert!(b.bytes > bytes); // Earlier successful byte/active charges stay paid.
    assert_eq!(b.owner_payload.edges, 0);
    assert!(b.owner_seen.is_empty() && b.owner_roots.is_empty());

    let fact = Arc::new(Fact([1, 2, 3]));
    let weak = Arc::downgrade(&fact);
    let o = owner(1, vec![], vec![SharedPublicationInput::new(fact.clone())]);
    let body = o.intrinsic_shape().edges;
    let mut b = PublishedValueArenaBuilder::new();
    b.charge_owner_edges(EDGE_LIMIT - 1 - body - 1 - 2).unwrap();
    let strong = Arc::strong_count(&fact);
    let s = refusal(b.audit_owner_shape(&o).unwrap_err());
    assert_eq!(s.context(), PublicationEdgeContext::SharedBody);
    assert_eq!(s.requested_edges(), 3);
    assert_eq!(s.checked_joint_total(), Some(EDGE_LIMIT + 1));
    assert_eq!((s.owner_body_edges(), s.shared_body_edges()), (body + 1, 0));
    assert_eq!(b.owner_payload.edges, body + 1);
    assert!(b.shared_seen.is_empty() && b.owner_seen.is_empty() && b.owner_roots.is_empty());
    assert_eq!(Arc::strong_count(&fact), strong);
    drop((o, fact, b));
    assert!(weak.upgrade().is_none());

    let arena = prior(true);
    let weak = Arc::downgrade(&arena.0);
    let o = owner(2, vec![arena.clone()], vec![]);
    let body = o.intrinsic_shape().edges;
    let imported = arena.0.local_shape.edges;
    let mut b = PublishedValueArenaBuilder::new();
    let wide = wide_priors();
    let wide_ids = wide
        .each_ref()
        .map(|donor| b.import(donor.clone()).unwrap());
    let prior_import_visits = b.import_visits;
    b.charge_owner_edges(EDGE_LIMIT - b.owner_edges - 1 - body - 1)
        .unwrap();
    let s = refusal(b.audit_owner_shape(&o).unwrap_err());
    assert_eq!(s.context(), PublicationEdgeContext::ImportBody);
    assert_eq!(s.requested_edges(), imported);
    assert_eq!(s.checked_local_total(), Some(EDGE_LIMIT));
    assert_eq!(
        s.checked_joint_total(),
        Some(RETAINED_CLOSURE_EDGE_LIMIT + 1)
    );
    assert_eq!((s.owner_body_edges(), s.shared_body_edges()), (body + 1, 0));
    assert_eq!(s.imported_edges(), RETAINED_CLOSURE_EDGE_LIMIT - EDGE_LIMIT);
    assert_eq!(b.import_visits, prior_import_visits);
    assert_eq!(b.imports().len(), wide.len());
    for (id, donor) in wide_ids.into_iter().zip(&wide) {
        assert!(b.matches_import(id, donor));
    }
    assert_eq!(b.closure_seen.len(), wide.len());
    assert!(b.owner_seen.is_empty() && b.owner_roots.is_empty());
    assert!(b.charge_visit().is_err());
    drop((o, arena));
    assert!(weak.upgrade().is_some()); // Existing active import guard stays paid.
    drop(b);
    assert!(weak.upgrade().is_none());
}

#[test]
fn decoration_classification_display_and_current_enum_layout_stay_bounded() {
    #[allow(dead_code)]
    enum Legacy {
        Limit(&'static str),
        Invalid(&'static str),
        Unsupported(&'static str),
    }
    assert_eq!(
        std::mem::size_of::<PublishedValueError>(),
        std::mem::size_of::<Legacy>()
    );
    let mut b = PublishedValueArenaBuilder::new();
    let error = b.charge_owner_edges(EDGE_LIMIT + 1).unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("published value: edges admission refused:")
    );
    assert!(error.to_string().len() < 1024);
    let error = error
        .with_edge_context(PublicationEdgeContext::ImportBody)
        .with_edge_context(PublicationEdgeContext::OwnerBody)
        .with_byte_context(PublicationByteContext::SharedBody);
    assert_eq!(refusal(error).context(), PublicationEdgeContext::ImportBody);
    for error in [
        PublishedValueError::Limit("owner edges"),
        PublishedValueError::Invalid("row"),
        PublishedValueError::Unsupported("kind"),
    ] {
        assert_eq!(
            error
                .clone()
                .with_edge_context(PublicationEdgeContext::OwnerBody),
            error
        );
        assert_eq!(error.to_string(), format!("published value: {error:?}"));
    }
    let mut b = PublishedValueArenaBuilder::new();
    let byte = b.charge_bytes(BYTE_LIMIT + 1).unwrap_err();
    assert!(byte.is_limit());
    assert_eq!(
        byte.clone()
            .with_edge_context(PublicationEdgeContext::SharedBody),
        byte
    );
    assert!(PublishedValueError::Limit("other").is_limit());
    assert!(!PublishedValueError::Invalid("row").is_limit());
    assert!(!PublishedValueError::Unsupported("kind").is_limit());
}
