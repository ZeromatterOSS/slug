//! Sealed facts and producer work have independent caps; complete closures keep both.
use std::any::Any;
use std::sync::Arc;

use super::*;
use crate::AnalysisValue;

#[derive(Debug)]
struct Originals {
    roots: Box<[AnalysisValue]>,
    imports: Vec<PublishedValueArena>,
}
impl PublishedOriginalBinding for Originals {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn root_count(&self) -> usize {
        self.roots.len()
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &self.imports
    }
}
fn originals(b: &mut PublishedValueArenaBuilder, count: usize) -> Arc<Originals> {
    assert!(count <= NODE_LIMIT);
    // Forecast the owned binding, Arc counters, Vec/Box transfer peak and import guards
    // before allocating either array. All entries are real retained original values.
    b.charge_bytes(
        std::mem::size_of::<Originals>()
            + 2 * std::mem::size_of::<usize>()
            + 2 * count * std::mem::size_of::<AnalysisValue>()
            + 2 * b.imports.len() * std::mem::size_of::<PublishedValueArena>(),
    )
    .unwrap();
    Arc::new(Originals {
        roots: vec![AnalysisValue::none(); count].into_boxed_slice(),
        imports: b.imports.clone(),
    })
}
pub(in crate::published_value::builder) fn leaf(facts: usize) -> PublishedValueArena {
    assert!((4..=NODE_LIMIT + 3).contains(&facts));
    let mut b = PublishedValueArenaBuilder::new();
    let id = b.reserve().unwrap();
    let atom = b.native_atom(AnalysisValue::none()).unwrap();
    b.set_node(id, PublishedNode::Native(atom)).unwrap();
    // The smallest fixture uses an implicit slot and two original roots.
    // Larger fixtures keep their original root count by storing a slot span.
    let count = facts - 3;
    b.set_original_slot(id, PublishedRootSlot::new(usize::from(count > 1)).unwrap())
        .unwrap();
    let originals = originals(&mut b, count.max(2));
    let arena = b.seal(originals).unwrap();
    assert_eq!(arena.0.local_shape.visits, facts);
    assert_eq!(arena.shape().visits, facts);
    arena
}

/// Fill an aggregate with independent genuine leaves, including any stored
/// references the enclosing certificate will retain for each leaf.
pub(in crate::published_value::builder) fn fact_leaves(
    facts: usize,
    references_per_leaf: usize,
) -> impl ExactSizeIterator<Item = PublishedValueArena> {
    let count = facts.div_ceil(NODE_LIMIT + references_per_leaf);
    let local = facts - count * references_per_leaf;
    (0..count).map(move |index| leaf(local / count + usize::from(index < local % count)))
}

pub(in crate::published_value::builder) fn arena_with_facts(facts: usize) -> PublishedValueArena {
    let mut builder = PublishedValueArenaBuilder::new();
    for leaf in fact_leaves(facts, 1) {
        builder.import(leaf).unwrap();
    }
    let arena = finish(builder).unwrap();
    assert_eq!(arena.shape().visits, facts);
    arena
}

pub(in crate::published_value::builder) fn finish(
    mut b: PublishedValueArenaBuilder,
) -> Result<PublishedValueArena, PublishedValueError> {
    let roots = b.rows.len();
    let originals = originals(&mut b, roots);
    b.seal(originals)
}

#[test]
fn exact_literal_pages_share_backing_without_sharing_rows_or_slots() {
    let scope = Arc::new(PackedEdgeStorage::default());
    let literals = [
        "literal",
        "second",
        "literal",
        "a literal longer than 24 bytes",
    ];
    let make =
        |scope: Arc<PackedEdgeStorage>, reverse: bool, prior: Option<&PublishedValueArena>| {
            let mut builder = PublishedValueArenaBuilder::new();
            builder.use_packed_edge_storage(Some(scope));
            if let Some(prior) = prior {
                builder.import(prior.clone()).unwrap();
            }
            for index in 0..132 {
                let offset = if reverse { 131 - index } else { index };
                let row = builder.reserve().unwrap();
                let text = builder
                    .string_leaf(literals[offset % literals.len()])
                    .unwrap();
                builder.set_node(row, text).unwrap();
                builder
                    .set_original_slot(row, PublishedRootSlot::new(index).unwrap())
                    .unwrap();
            }
            finish(builder).unwrap()
        };
    let first = make(scope.clone(), false, None);
    let second = make(scope.clone(), true, None);
    let independent = make(Arc::new(PackedEdgeStorage::default()), true, None);
    let mut full = PackedEdgeStorage::default();
    full.literals = shared_slices::SharedSlices::new(0);
    let dense = make(Arc::new(full), true, None);
    assert!(matches!(dense.0.rows, ArenaRows::Dense(_)));
    let pages = |arena: &PublishedValueArena| match &arena.0.rows {
        ArenaRows::Packed(rows) => rows
            .literals
            .iter()
            .map(|page| page.backing())
            .collect::<Vec<_>>(),
        _ => panic!("expected packed literal pages"),
    };
    let bodies = pages(&first);
    assert!(!bodies.is_empty());
    assert_eq!(bodies, pages(&second));
    assert_ne!(bodies, pages(&independent));
    let descriptors = bodies.iter().map(|body| body.1).sum::<usize>();
    let nested = make(scope, true, Some(&first));
    assert_eq!(nested.shape().nodes, 264);
    assert_eq!(nested.0.local_resident_nodes as usize, descriptors);
    assert_eq!(nested.0.resident_nodes as usize, descriptors);
    for index in 0..132 {
        let id = PublishedNodeId::new(index).unwrap();
        for arena in [&second, &dense] {
            let PublishedNode::Leaf(leaf) = arena.node(id).unwrap() else {
                panic!("expected a string leaf");
            };
            assert_eq!(
                leaf.literal().unwrap(),
                literals[(131 - index) % literals.len()]
            );
            assert_eq!(arena.original_slot(id), PublishedRootSlot::new(index).ok());
        }
    }
    let union = |other: &PublishedValueArena| {
        let mut builder = PublishedValueArenaBuilder::new();
        builder.import(first.clone()).unwrap();
        builder.import(other.clone()).unwrap();
        (
            builder.cached_import_visits().unwrap(),
            builder.import_bytes,
            builder.imported_resident_nodes,
        )
    };
    let separate = union(&independent);
    assert_eq!(
        union(&second),
        (
            separate.0 - descriptors,
            separate.1 - bodies.iter().map(|body| body.2).sum::<usize>(),
            separate.2 - descriptors,
        )
    );

    let wide_nodes = NODE_LIMIT;
    let mut wide = PublishedValueArenaBuilder::new();
    wide.charge_storage(crate::DepsetStorageCharge {
        nodes: wide_nodes,
        ..Default::default()
    })
    .unwrap();
    let wide = finish(wide).unwrap();
    assert_eq!(wide.0.local_resident_nodes as usize, wide_nodes);

    let with_room = |room| {
        let mut builder = PublishedValueArenaBuilder::new();
        builder
            .charge_storage(crate::DepsetStorageCharge {
                nodes: NODE_LIMIT - descriptors - room,
                ..Default::default()
            })
            .unwrap();
        builder.import(first.clone()).unwrap();
        builder.import(wide.clone()).unwrap();
        builder
    };
    let mut admitted = with_room(0);
    admitted.import(second).unwrap();
    let admitted = finish(admitted).unwrap();
    assert_eq!(admitted.shape().nodes, 2 * NODE_LIMIT - descriptors + 264);
    assert_eq!(admitted.0.resident_nodes as usize, 2 * NODE_LIMIT);

    let requested = independent.0.local_resident_nodes as usize;
    assert_eq!(requested, descriptors);
    let mut distinct = with_room(requested - 1);
    let id = distinct.import(independent.clone()).unwrap();
    assert!(distinct.matches_import(id, &independent));
    let distinct = finish(distinct).unwrap();
    assert_eq!(distinct.0.resident_nodes as usize, 2 * NODE_LIMIT + 1);
}

#[test]
fn resident_import_certificate_checks_representation_without_touching_prior_bodies() {
    let prior = leaf(4);
    let donor = leaf(4);
    let at_limit = || {
        let mut b = PublishedValueArenaBuilder::new();
        let prior_id = b.import(prior.clone()).unwrap();
        // Exercise the counter width without allocating billions of descriptors.
        b.imported_resident_nodes = MAX_CERTIFIED_RESIDENT_NODES - 1;
        b.imported_nodes = b.imported_resident_nodes;
        let donor_id = b.import(donor.clone()).unwrap();
        assert_eq!(b.imported_resident_nodes, MAX_CERTIFIED_RESIDENT_NODES);
        assert_eq!(b.import(donor.clone()).unwrap(), donor_id);
        (b, prior_id, donor_id)
    };

    let (exact, _, _) = at_limit();
    let exact = finish(exact).unwrap();
    assert_eq!(exact.0.resident_nodes, u32::MAX);

    let (mut rejected, prior_id, donor_id) = at_limit();
    let before = (
        rejected.import_bytes,
        rejected.import_visits,
        rejected.imported_edges,
    );
    let incoming = leaf(4);
    let weak = Arc::downgrade(&incoming.0);
    let PublishedValueError::StorageNodeBudget(refusal) = rejected.import(incoming).unwrap_err()
    else {
        panic!("expected resident certificate representation refusal");
    };
    assert_eq!(
        refusal.context,
        PublicationStorageNodeContext::ImportBody {
            depth: 0,
            logical_nodes: 1,
            certified_resident_nodes: 1,
            reused_descriptors: 0,
        }
    );
    assert_eq!((refusal.local_rows, refusal.owner_nodes), (0, 0));
    assert_eq!(refusal.imported_logical_nodes, MAX_CERTIFIED_RESIDENT_NODES);
    assert_eq!(
        refusal.imported_resident_nodes,
        MAX_CERTIFIED_RESIDENT_NODES
    );
    assert_eq!(refusal.requested_nodes, 1);
    assert_eq!(
        refusal.checked_joint_total,
        MAX_CERTIFIED_RESIDENT_NODES.checked_add(1)
    );
    assert_eq!(refusal.limit_nodes, MAX_CERTIFIED_RESIDENT_NODES);
    assert_eq!(rejected.imports.len(), 2);
    assert!(rejected.matches_import(prior_id, &prior));
    assert!(rejected.matches_import(donor_id, &donor));
    assert_eq!(rejected.imported_nodes, MAX_CERTIFIED_RESIDENT_NODES);
    assert_eq!(
        rejected.imported_resident_nodes,
        MAX_CERTIFIED_RESIDENT_NODES
    );
    assert_eq!(
        (
            rejected.import_bytes,
            rejected.import_visits,
            rejected.imported_edges
        ),
        before
    );
    assert!(rejected.charge_visit().is_err());
    drop(rejected);
    assert!(weak.upgrade().is_none());
}

#[test]
fn local_raw_storage_keeps_its_resident_node_limit() {
    let at_limit = || {
        let mut builder = PublishedValueArenaBuilder::new();
        builder
            .charge_storage(crate::DepsetStorageCharge {
                nodes: NODE_LIMIT,
                ..Default::default()
            })
            .unwrap();
        builder
    };
    let exact = finish(at_limit()).unwrap();
    assert_eq!(exact.0.local_resident_nodes as usize, NODE_LIMIT);
    assert_eq!(exact.0.resident_nodes as usize, NODE_LIMIT);

    let mut rejected = at_limit();
    let error = rejected
        .charge_storage(crate::DepsetStorageCharge {
            nodes: 1,
            ..Default::default()
        })
        .unwrap_err();
    let PublishedValueError::StorageNodeBudget(refusal) = error else {
        panic!("expected local resident node refusal");
    };
    assert_eq!(refusal.context, PublicationStorageNodeContext::Storage);
    assert_eq!(refusal.owner_nodes, NODE_LIMIT);
    assert_eq!(refusal.requested_nodes, 1);
    assert_eq!(refusal.checked_joint_total, Some(NODE_LIMIT + 1));
    assert_eq!(refusal.limit_nodes, NODE_LIMIT);
    assert!(rejected.charge_visit().is_err());
}

#[test]
fn exact_container_pages_share_descriptors_and_resolve_arena_local_coordinates() {
    let scope = Arc::new(PackedEdgeStorage::default());
    let make = |value| {
        let mut builder = PublishedValueArenaBuilder::new();
        builder.use_packed_edge_storage(Some(scope.clone()));
        let child = builder.reserve().unwrap();
        let leaf = builder.boolean_leaf(value).unwrap();
        builder.set_node(child, leaf).unwrap();
        builder
            .set_original_slot(child, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let edges = builder
            .compact_edges(&[PublishedEdge::Local(child)])
            .unwrap();
        for index in 1..65 {
            let node = builder.reserve().unwrap();
            builder.set_node(node, PublishedNode::List(edges)).unwrap();
            builder
                .set_original_slot(node, PublishedRootSlot::new(index).unwrap())
                .unwrap();
        }
        finish(builder).unwrap()
    };
    let a = make(true);
    let b = make(false);
    let root = PublishedNodeId::new(64).unwrap();
    let a = a.value(root).unwrap();
    let b = b.value(root).unwrap();
    assert!(std::ptr::eq(a.node(), b.node()));
    assert!(!a.same_original(&b));
    assert!(!a.publication_eq(&b));
    assert_eq!(a.original_slot(), PublishedRootSlot::new(64).ok());
    assert_eq!(b.original_slot(), PublishedRootSlot::new(64).ok());
}

#[test]
fn derived_file_pages_share_exact_bodies_and_keep_arena_slots() {
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_configuration_v2::native::host::HostPathFlavor;

    use crate::ActionOutput;
    use crate::ActionOutputKind;
    use crate::AnalysisArtifact;
    use crate::AnalysisConfiguredTargetKey;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let config = slug_configuration_v2::SlugConfiguration::default_target(&host).unwrap();
    let root = crate::DerivedArtifactRoot::bin(config.clone()).unwrap();
    let owner = AnalysisConfiguredTargetKey::new(
        slug_identity_v2::CanonicalLabel::parse("@@//pkg:owner").unwrap(),
        config.shared_canonical_bytes(),
    );
    let outputs = (0..64)
        .map(|index| {
            ActionOutput::new(
                root.clone(),
                format!("pkg/{index}.o"),
                ActionOutputKind::File,
            )
        })
        .collect::<Vec<_>>();
    let selected = outputs
        .windows(2)
        .find(|pair| {
            pair[0].backing_ordinal().unwrap().get() / 32
                == pair[1].backing_ordinal().unwrap().get() / 32
        })
        .unwrap();
    let values = || {
        [&selected[0], &selected[1]].map(|output| {
            AnalysisValue::artifact(AnalysisArtifact::Derived {
                owner: owner.clone(),
                output: output.clone(),
            })
        })
    };
    let shared = values();
    let distinct = values();
    let scope = Arc::new(PackedEdgeStorage::default());
    let make = |files: &[AnalysisValue], reverse: bool, scope: Arc<PackedEdgeStorage>| {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.use_packed_edge_storage(Some(scope));
        let atoms = files
            .iter()
            .map(|file| draft.native_atom_borrowed(file).unwrap())
            .collect::<Vec<_>>();
        for index in 0..64 {
            let row = draft.reserve().unwrap();
            draft
                .set_node(
                    row,
                    PublishedNode::Native(
                        atoms[(index + usize::from(reverse)) % atoms.len()].clone(),
                    ),
                )
                .unwrap();
            draft
                .set_original_slot(row, PublishedRootSlot::new(index).unwrap())
                .unwrap();
        }
        finish(draft).unwrap()
    };
    let singleton = make(&shared[..1], false, scope.clone());
    let same_singleton = make(&shared[..1], true, scope.clone());
    let fresh_singleton = make(&distinct[..1], false, scope.clone());
    let mut full = PackedEdgeStorage::default();
    full.literals = shared_slices::SharedSlices::new(0);
    let dense_singleton = make(&shared[..1], false, Arc::new(full));
    assert_eq!(singleton.0.local_resident_nodes, 1);
    assert_eq!(dense_singleton.0.local_resident_nodes, 64);
    let descriptor = singleton.node(PublishedNodeId::new(0).unwrap()).unwrap();
    for (id, row) in singleton.local_nodes() {
        assert!(std::ptr::eq(row, descriptor));
        assert!(std::ptr::eq(row, same_singleton.node(id).unwrap()));
        assert!(!std::ptr::eq(row, fresh_singleton.node(id).unwrap()));
        assert_eq!(
            singleton.original_slot(id),
            PublishedRootSlot::new(id.index()).ok()
        );
        assert_eq!(
            singleton.original_slot(id),
            dense_singleton.original_slot(id)
        );
    }
    for (other, expected) in [(&same_singleton, 1), (&fresh_singleton, 2)] {
        for arenas in [[&singleton, other], [other, &singleton]] {
            let mut draft = PublishedValueArenaBuilder::new();
            for arena in arenas {
                draft.import(arena.clone()).unwrap();
            }
            assert_eq!(draft.imported_resident_nodes, expected);
        }
    }
    let first = make(&shared, false, scope.clone());
    let second = make(&shared, true, scope.clone());
    let partial = [shared[0].clone(), distinct[1].clone()];
    let partial_page = make(&partial, true, scope.clone());
    let equal = make(&distinct, true, scope);
    let separate_page = make(&shared, true, Arc::new(PackedEdgeStorage::default()));
    let row = PublishedNodeId::new(1).unwrap();
    let moved = PublishedNodeId::new(0).unwrap();
    assert!(std::ptr::eq(
        first.node(row).unwrap(),
        second.node(moved).unwrap()
    ));
    assert!(!std::ptr::eq(
        first.node(row).unwrap(),
        equal.node(moved).unwrap()
    ));
    assert!(!std::ptr::eq(
        first.node(moved).unwrap(),
        partial_page.node(row).unwrap()
    ));
    assert_ne!(first.original_slot(row), second.original_slot(moved));
    assert_eq!(first.0.local_resident_nodes, 2);
    for reverse in [false, true] {
        let import = |other: &PublishedValueArena| {
            let mut draft = PublishedValueArenaBuilder::new();
            let imports = if reverse {
                [other, &first]
            } else {
                [&first, other]
            };
            for arena in imports {
                draft.import(arena.clone()).unwrap();
            }
            (
                draft.imported_resident_nodes,
                draft.cached_import_visits().unwrap(),
            )
        };
        let (resident, facts) = import(&equal);
        assert_eq!(import(&partial_page), (resident, facts - 2));
        assert_eq!(import(&separate_page), (resident, facts - 4));
        assert_eq!(import(&second), (resident - 2, facts - 6));

        let filler = RETAINED_CLOSURE_FACT_LIMIT - facts + 2;
        let leaves = fact_leaves(filler, 0).collect::<Vec<_>>();
        let bound = |other: &PublishedValueArena| {
            let mut draft = PublishedValueArenaBuilder::new();
            for arena in &leaves {
                draft.import(arena.clone()).unwrap();
            }
            let imports = if reverse {
                [other, &first]
            } else {
                [&first, other]
            };
            draft.import(imports[0].clone()).unwrap();
            draft.import(imports[1].clone())?;
            Ok::<_, PublishedValueError>(draft.cached_import_visits())
        };
        assert_eq!(
            bound(&partial_page).unwrap(),
            Some(RETAINED_CLOSURE_FACT_LIMIT)
        );
        assert!(matches!(
            bound(&equal),
            Err(PublishedValueError::ImportRetainedVisitBudget(report))
                if report.checked_total_facts == Some(RETAINED_CLOSURE_FACT_LIMIT + 2)
        ));
    }
}

#[test]
fn packed_edge_storage_shares_the_allocation_and_keeps_import_coordinates() {
    let storage = Arc::new(PackedEdgeStorage::default());
    let first_leaf = leaf(4);
    let second_leaf = leaf(5);
    let make = |leaf: &PublishedValueArena, storage| {
        let mut builder = PublishedValueArenaBuilder::new();
        builder.pack_edge_backing = true;
        builder.use_packed_edge_storage(storage);
        let import = builder.import(leaf.clone()).unwrap();
        let edge = PublishedEdge::Imported {
            arena: import,
            node: PublishedNodeId::new(0).unwrap(),
        };
        let edges = builder.append_edges(&[edge; 120]).unwrap();
        let root = builder.reserve().unwrap();
        builder.set_node(root, PublishedNode::List(edges)).unwrap();
        builder
            .set_original_slot(root, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        finish(builder).unwrap()
    };
    let first = make(&first_leaf, Some(storage.clone()));
    let second = make(&second_leaf, Some(storage));
    let independent = make(&second_leaf, Some(Arc::new(PackedEdgeStorage::default())));
    let ArenaEdges::Packed(first_edges) = &first.0.edges else {
        panic!("expected packed edges");
    };
    let ArenaEdges::Packed(second_edges) = &second.0.edges else {
        panic!("expected packed edges");
    };
    assert_eq!(first_edges.shared_backing(), second_edges.shared_backing());
    assert!(first_edges.shared_backing().is_some());
    let (_, words, bytes) = first_edges.shared_backing().unwrap();
    let union = |a: &PublishedValueArena, b: &PublishedValueArena| {
        let mut builder = PublishedValueArenaBuilder::new();
        builder.import(a.clone()).unwrap();
        builder.import(b.clone()).unwrap();
        (
            builder.cached_import_visits().unwrap(),
            builder.import_bytes,
        )
    };
    let distinct = union(&first, &independent);
    assert_eq!(
        union(&first, &second),
        (distinct.0 - words, distinct.1 - bytes)
    );
    let projection_debit = |other: &PublishedValueArena| {
        let mut storage = PublishedProjectionStorage::default();
        let first_bytes = storage.admit(&first, BYTE_LIMIT).unwrap();
        storage.admit(other, BYTE_LIMIT - first_bytes).unwrap()
    };
    assert_eq!(
        projection_debit(&second) + bytes,
        projection_debit(&independent)
    );

    let capture = || {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.track_retention_regions().unwrap();
        let first_import = draft.import(first.clone()).unwrap();
        (draft, first_import)
    };
    let capture_debit = |other: &PublishedValueArena| {
        let (mut draft, _) = capture();
        let before = (draft.charged_bytes(), draft.deferred_import_prepaid_bytes());
        draft.import(other.clone()).unwrap();
        (
            draft.charged_bytes() - before.0,
            draft.deferred_import_prepaid_bytes() - before.1,
        )
    };
    let (exact, exact_prepaid) = capture_debit(&second);
    let (separate, separate_prepaid) = capture_debit(&independent);
    assert_eq!(
        (exact + bytes, exact_prepaid + bytes),
        (separate, separate_prepaid)
    );
    for (donor, headroom, accepts) in [
        (&second, exact, true),
        (&second, exact - 1, false),
        (&independent, exact, false),
        (&independent, separate, true),
    ] {
        let (mut draft, first_import) = capture();
        draft
            .charge_bytes(BYTE_LIMIT - draft.charged_bytes() - headroom)
            .unwrap();
        assert_eq!(draft.import(donor.clone()).is_ok(), accepts);
        assert!(draft.matches_import(first_import, &first));
        assert_eq!(draft.imports().len(), 1 + usize::from(accepts));
        if accepts {
            assert_eq!(draft.charged_bytes(), BYTE_LIMIT);
        } else {
            assert!(draft.charge_bytes(0).is_err());
        }
    }

    let bind = |other: &PublishedValueArena| {
        let (mut draft, first_import) = capture();
        let second_import = draft.import(other.clone()).unwrap();
        let roots = [first_import, second_import].map(|arena| {
            let edge = PublishedEdge::Imported {
                arena,
                node: PublishedNodeId::new(0).unwrap(),
            };
            let range = draft.append_edges(&[edge]).unwrap();
            let root = draft.reserve().unwrap();
            draft.set_node(root, PublishedNode::List(range)).unwrap();
            draft
                .set_original_slot(root, PublishedRootSlot::new(root.index()).unwrap())
                .unwrap();
            root
        });
        let groups = roots.each_ref().map(std::slice::from_ref);
        let emitted = draft.emit_regions_for_originals(2, &groups).unwrap();
        let slots = emitted
            .layout()
            .regions()
            .map(|(_, count)| {
                assert_eq!(count, 1);
                RegionRootSlots {
                    slots: vec![(
                        PublishedNodeId::new(0).unwrap(),
                        PublishedRootSlot::new(0).unwrap(),
                    )],
                    root_count: 1,
                    retained_root_records: 1,
                }
            })
            .collect();
        let bound = emitted
            .bind(slots, |_, imports| {
                Ok(Arc::new(Originals {
                    roots: Box::new([AnalysisValue::none()]),
                    imports: imports.to_vec(),
                }))
            })
            .unwrap();
        let follow_list = |value: PublishedValueRef| {
            let PublishedNode::List(range) = value.node() else {
                panic!("expected list root")
            };
            let first = value.arena().edges(*range).unwrap().get(0).unwrap();
            value.arena().resolve(first).unwrap()
        };
        let check = |index, donor: &PublishedValueArena, leaf: &PublishedValueArena| {
            let root = bound.value(roots[index]).unwrap();
            let imported = follow_list(root.clone());
            assert_eq!(imported.arena().identity(), donor.identity());
            assert_eq!(follow_list(imported).arena().identity(), leaf.identity());
            let shape = root.arena().shape();
            (
                shape.nodes,
                shape.edges,
                shape.bytes,
                shape.visits,
                shape.depth,
            )
        };
        [check(0, &first, &first_leaf), check(1, other, &second_leaf)]
    };
    assert_eq!(bind(&second), bind(&independent));

    drop(first);
    let PublishedNode::List(range) = second.node(PublishedNodeId::new(0).unwrap()).unwrap() else {
        panic!("expected list root");
    };
    for edge in second.edges(*range).unwrap().iter() {
        assert_eq!(
            second.resolve(edge).unwrap().arena().identity(),
            second_leaf.identity()
        );
    }
}

#[test]
fn packed_edge_pages_share_exact_words_and_preserve_coordinates() {
    let storage = Arc::new(PackedEdgeStorage::default());
    let make = |changed: bool, storage: Arc<PackedEdgeStorage>| {
        let mut builder = PublishedValueArenaBuilder::new();
        builder.use_packed_edge_storage(Some(storage));
        builder.pack_edge_backing = true;
        for index in 0..47 {
            let id = builder.reserve().unwrap();
            let row = builder.none_leaf().unwrap();
            builder.set_node(id, row).unwrap();
            builder
                .set_original_slot(id, PublishedRootSlot::new(index).unwrap())
                .unwrap();
        }
        let expected: Vec<_> = (0..1024)
            .map(|index| {
                let node = if changed && index == 607 {
                    41
                } else {
                    (index * 31) % 47
                };
                PublishedEdge::Local(PublishedNodeId::new(node).unwrap())
            })
            .collect();
        let range = builder.append_edges(&expected).unwrap();
        let root = builder.reserve().unwrap();
        builder.set_node(root, PublishedNode::List(range)).unwrap();
        builder
            .set_original_slot(root, PublishedRootSlot::new(47).unwrap())
            .unwrap();
        let arena = finish(builder).unwrap();
        assert!(arena.edges(range).unwrap().iter().eq(expected));
        arena
    };
    let first = make(false, storage.clone());
    let second = make(true, storage.clone());
    let repeat = make(true, storage);
    let pages = |arena: &PublishedValueArena| {
        let ArenaEdges::Packed(edges) = &arena.0.edges else {
            panic!("expected packed edges")
        };
        edges.pages().unwrap().clone()
    };
    let left = pages(&first);
    let right = pages(&second);
    assert!(!Arc::ptr_eq(&left, &right));
    assert!(Arc::ptr_eq(&right, &pages(&repeat)));
    let left_pages: fxhash::FxHashSet<_> = left[0].page_backings().map(|(key, _, _)| key).collect();
    let shared: Vec<_> = right[0]
        .page_backings()
        .filter(|(key, _, _)| left_pages.contains(key))
        .collect();
    assert!(!shared.is_empty());
    let mut consumer = PublishedValueArenaBuilder::new();
    consumer.import(first.clone()).unwrap();
    consumer.import(second.clone()).unwrap();
    assert_eq!(
        consumer.cached_import_visits(),
        Some(
            first.0.local_shape.visits + second.0.local_shape.visits
                - shared.iter().map(|page| page.1).sum::<usize>()
        )
    );
    assert_eq!(
        consumer.import_bytes,
        first.0.local_shape.bytes + second.0.local_shape.bytes
            - shared.iter().map(|page| page.2).sum::<usize>()
    );
    let facts = consumer.cached_import_visits().unwrap();
    let bytes = consumer.import_bytes;
    let work = consumer.charged_visits();
    consumer.import(repeat.clone()).unwrap();
    assert_eq!(
        consumer.cached_import_visits(),
        Some(facts + repeat.0.local_shape.visits - right[0].records())
    );
    assert_eq!(
        consumer.import_bytes,
        bytes + repeat.0.local_shape.bytes - right[0].bytes()
    );
    assert_eq!(consumer.charged_visits() - work, 3);
}

fn branch(prior: &PublishedValueArena) -> PublishedValueArena {
    let mut b = PublishedValueArenaBuilder::new();
    let imported = b.import(prior.clone()).unwrap();
    let edges = b
        .append_edges(&[PublishedEdge::Imported {
            arena: imported,
            node: PublishedNodeId::new(0).unwrap(),
        }])
        .unwrap();
    let id = b.reserve().unwrap();
    b.set_node(id, PublishedNode::Tuple(edges)).unwrap();
    b.set_original_slot(id, PublishedRootSlot::new(0).unwrap())
        .unwrap();
    // This binding really owns the original tuple, not an invented root count.
    let mut originals = originals(&mut b, 1);
    Arc::get_mut(&mut originals).unwrap().roots[0] =
        AnalysisValue::tuple(vec![AnalysisValue::none()]);
    b.seal(originals).unwrap()
}
fn pad(b: &mut PublishedValueArenaBuilder, remaining: usize) {
    while b.charged_visits() < NODE_LIMIT - remaining {
        b.charge_visit().unwrap();
    }
}

#[test]
fn sealed_diamond_admits_each_body_once_and_preserves_aliases_and_lifetime() {
    let prior = leaf(1027);
    let weak = Arc::downgrade(&prior.0);
    let a = branch(&prior);
    let b = branch(&prior);
    assert!(
        a.value(PublishedNodeId::new(0).unwrap())
            .unwrap()
            .publication_eq(&b.value(PublishedNodeId::new(0).unwrap()).unwrap())
    );
    let expected = prior.0.local_shape.visits + a.0.local_shape.visits + b.0.local_shape.visits;
    let mut builder = PublishedValueArenaBuilder::new();
    let a_id = builder.import(a.clone()).unwrap();
    let b_id = builder.import(b.clone()).unwrap();
    assert_ne!(a_id, b_id);
    assert_eq!(builder.import(a.clone()).unwrap(), a_id);
    assert_eq!(builder.import_visits, expected);
    assert_eq!(builder.closure_seen.len(), 3);
    assert!(
        builder.charged_visits() < 16,
        "only actual DAG/registration work"
    );
    let arena = finish(builder).unwrap();
    assert_eq!(
        arena.shape().visits,
        expected + 2,
        "two stored import references"
    );
    assert!(Arc::ptr_eq(
        &arena.imports()[0].imports()[0].0,
        &arena.imports()[1].imports()[0].0
    ));
    drop((prior, a, b));
    assert!(weak.upgrade().is_some());
    drop(arena);
    assert!(weak.upgrade().is_none());
}

#[test]
fn sealed_import_work_and_fact_limits_are_independent_and_body_failure_commits_no_facts() {
    let prior = leaf(1027);
    for remaining in [2, 1] {
        let mut b = PublishedValueArenaBuilder::new();
        pad(&mut b, remaining);
        let result = b.import(prior.clone());
        assert_eq!(result.is_ok(), remaining == 2);
        assert_eq!(b.charged_visits(), NODE_LIMIT);
        assert_eq!(
            b.import_visits, 1027,
            "body success precedes registration failure"
        );
        if remaining == 1 {
            assert!(b.imports.is_empty());
            assert!(b.charge_visit().is_err());
        }
    }
    for extra in [0, 1] {
        let other = leaf(NODE_LIMIT + extra);
        let mut b = PublishedValueArenaBuilder::new();
        let prior_facts = RETAINED_CLOSURE_FACT_LIMIT - NODE_LIMIT;
        for leaf in fact_leaves(prior_facts, 0) {
            b.import(leaf).unwrap();
        }
        let before_imports = b.imports.len();
        let before_bytes = b.charged_bytes();
        let before_active = b.arena_active.len();
        let result = b.import(other);
        assert_eq!(result.is_ok(), extra == 0);
        if extra == 0 {
            assert_eq!(b.import_visits, RETAINED_CLOSURE_FACT_LIMIT);
        } else {
            let Err(PublishedValueError::ImportRetainedVisitBudget(report)) = result else {
                panic!("expected import visit refusal");
            };
            assert_eq!(
                *report,
                PublicationImportVisitRefusal {
                    prior_raw_imports: prior_facts,
                    incoming_local_facts: NODE_LIMIT + 1,
                    adjusted_imports: Some(RETAINED_CLOSURE_FACT_LIMIT + 1),
                    raw_owner_facts: 0,
                    adjusted_owners: Some(0),
                    certified_shared_facts: 0,
                    checked_total_facts: Some(RETAINED_CLOSURE_FACT_LIMIT + 1),
                    limit_facts: RETAINED_CLOSURE_FACT_LIMIT,
                    regional_phase: None,
                    regional_census: None,
                }
            );
            assert_eq!(b.import_visits, prior_facts);
            assert_eq!(
                b.charged_bytes(),
                before_bytes,
                "I refusal precedes body/key growth"
            );
            assert_eq!(b.arena_active.len(), before_active);
            assert_eq!(b.imports.len(), before_imports);
            assert!(b.charge_bytes(0).is_err());
        }
    }
    let mut b = PublishedValueArenaBuilder::new();
    // The temporary active-key forecast fits, but the immutable body does not.
    let key_bytes = 3 * std::mem::size_of::<PublishedArenaIdentity>();
    b.charge_bytes(BYTE_LIMIT - key_bytes).unwrap();
    assert!(b.import(prior).is_err());
    assert_eq!(b.import_visits, 0);
    assert!(b.imports.is_empty());
    assert!(b.closure_seen.is_empty());
    assert!(b.charge_bytes(0).is_err());
}

#[derive(Debug, allocative::Allocative)]
struct Leaf;
impl ImmutablePublicationInput for Leaf {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn retained_shape(&self) -> PublicationShape {
        PublicationShape {
            nodes: 0,
            edges: 0,
            bytes: 2 * std::mem::size_of::<usize>(),
            visits: 1,
            depth: 0,
        }
    }
}
#[derive(Debug, allocative::Allocative)]
struct Part {
    id: u8,
    imports: Vec<PublishedValueArena>,
    shared: Vec<SharedPublicationInput>,
}
impl StructuralFunctionOwnerPart for Part {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn eq_part(&self, other: &dyn StructuralFunctionOwnerPart) -> bool {
        // These fixture input sets are closed by id; no two equal ids have differing inputs.
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|p| p.id == self.id)
    }
    fn hash_part(&self, h: &mut dyn std::hash::Hasher) {
        h.write_u8(self.id);
    }
    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.imports.capacity() * std::mem::size_of::<PublishedValueArena>()
            + self.shared.capacity() * std::mem::size_of::<SharedPublicationInput>()
    }
    fn retained_shape(&self) -> PublicationShape {
        PublicationShape {
            nodes: 0,
            edges: self.imports.len() + self.shared.len(),
            bytes: self.retained_bytes(),
            visits: 1,
            depth: 0,
        }
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &self.imports
    }
    fn shared_inputs(&self) -> &[SharedPublicationInput] {
        &self.shared
    }
}
fn part(
    id: u8,
    imports: Vec<PublishedValueArena>,
    shared: Vec<SharedPublicationInput>,
) -> Arc<Part> {
    Arc::new(Part {
        id,
        imports,
        shared,
    })
}

#[test]
fn seal_caps_full_import_owner_shared_and_local_facts_independently_of_work() {
    for extra in [0, 1] {
        let prior = arena_with_facts(RETAINED_CLOSURE_FACT_LIMIT - 8 + extra);
        let owner = FunctionEvaluationOwner::new(
            FunctionOwnerDomain::ConfiguredRule,
            part(1, vec![], vec![]),
            part(2, vec![], vec![SharedPublicationInput::new(Arc::new(Leaf))]),
        )
        .unwrap();
        let mut b = PublishedValueArenaBuilder::new();
        b.import(prior).unwrap();
        b.audit_owner_shape(&owner).unwrap();
        assert_eq!(b.owner_payload.visits, 2);
        assert_eq!(b.shared_payload.visits, 1);
        let id = b.reserve().unwrap();
        let atom = b.native_atom(AnalysisValue::none()).unwrap();
        b.set_node(id, PublishedNode::Native(atom)).unwrap();
        b.set_original_slot(id, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        assert!(b.charged_visits() < 32);
        let result = finish(b);
        if extra == 0 {
            assert_eq!(result.unwrap().shape().visits, RETAINED_CLOSURE_FACT_LIMIT);
        } else {
            assert!(matches!(
                result,
                Err(PublishedValueError::RetainedFactBudget(ref report))
                    if report.checked_total_facts() == Some(RETAINED_CLOSURE_FACT_LIMIT + 1)
                        && report.limit_facts() == RETAINED_CLOSURE_FACT_LIMIT
            ));
        }
    }
}

#[test]
fn owner_constructor_checks_complete_work_plus_import_facts_before_retaining_parts() {
    for extra in [0, 1] {
        let prior = arena_with_facts(RETAINED_CLOSURE_FACT_LIMIT - 3 + extra);
        // Pay two intrinsic visits, one encounter per arena, and completion.
        let constructor_work = 2 + 1 + prior.imports().len() + 22;
        let prior_weak = Arc::downgrade(&prior.0);
        let a = part(3, vec![], vec![]);
        let b = part(4, vec![prior], vec![]);
        let before = (Arc::strong_count(&a), Arc::strong_count(&b));
        let parts_weak = (Arc::downgrade(&a), Arc::downgrade(&b));
        let result =
            FunctionEvaluationOwner::new(FunctionOwnerDomain::ConfiguredRule, a.clone(), b.clone());
        if extra == 0 {
            assert_eq!(
                result.as_ref().unwrap().retained_shape().visits,
                RETAINED_CLOSURE_FACT_LIMIT
            );
            assert_eq!(Arc::strong_count(&a), before.0 + 1);
        } else {
            let Err(PublishedValueError::OwnerRetainedVisitBudget(report)) = result else {
                panic!("expected final owner refusal, got {result:?}");
            };
            assert_eq!(
                (
                    report.domain(),
                    report.stable_key_visits(),
                    report.input_validity_visits(),
                    report.intrinsic_visits(),
                    report.legacy_local_visits(),
                    report.owner_visits(),
                    report.imported_visits(),
                    report.shared_visits(),
                    report.certified_shared_visits(),
                    report.producer_work(),
                    report.complete_visits(),
                    report.limit_visits()
                ),
                (
                    FunctionOwnerDomain::ConfiguredRule,
                    1,
                    1,
                    2,
                    constructor_work,
                    0,
                    RETAINED_CLOSURE_FACT_LIMIT - 3 + 1,
                    0,
                    0,
                    Some(constructor_work),
                    RETAINED_CLOSURE_FACT_LIMIT + 1,
                    RETAINED_CLOSURE_FACT_LIMIT
                )
            );
            assert_eq!(report.declaration_reference_visits(), 1);
            assert_eq!((Arc::strong_count(&a), Arc::strong_count(&b)), before);
            drop((a, b));
            let cloned = report.clone();
            assert_eq!(report, cloned);
            assert!(parts_weak.0.upgrade().is_none() && parts_weak.1.upgrade().is_none());
            assert!(
                prior_weak.upgrade().is_none(),
                "numeric report retains no imported arena"
            );
        }
    }
}

#[path = "sealed_import_tests/retained_limit_tests.rs"]
mod retained_limit_tests;
