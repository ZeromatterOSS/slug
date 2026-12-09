use super::*;

#[test]
fn configured_target_row_counts_match_raw_native_and_occurrence_facts() {
    let mut draft = PublishedValueArenaBuilder::new();
    let view = PublishedEdge::Local(cell(&mut draft));
    let target = draft.reserve().unwrap();
    let label = slug_identity_v2::CanonicalLabel::parse("@@//pkg:target").unwrap();
    let provider = draft
        .provider_value_atom(crate::ProviderValue::DefaultInfo(
            crate::DefaultInfo::from_file_target(crate::AnalysisArtifact::Source(label.clone())),
        ))
        .unwrap();
    draft
        .set_node(
            target,
            PublishedNode::ConfiguredTarget {
                identity: crate::AnalysisTargetIdentity::null(label),
                providers: Arc::from([
                    PublishedTargetProvider::Native { provider, view },
                    PublishedTargetProvider::Occurrence(view),
                ]),
            },
        )
        .unwrap();
    let full = raw(&draft).unwrap();
    let (checked, _) = draft.certify_local((0, 0), &mut 0).unwrap();
    assert!(checked.native > 0);
    assert_eq!(full.total, checked.total);
    assert_eq!(full.native, checked.native);
}

#[test]
fn relocated_names_preserve_sharing_without_a_second_textual_intern() {
    let names: Arc<[compact_str::CompactString]> = (0..400)
        .map(|index| format!("field{index}").into())
        .collect::<Vec<_>>()
        .into();
    let install = |draft: &mut PublishedValueArenaBuilder, names: Arc<_>| {
        let node = draft.reserve().unwrap();
        draft
            .set_node(
                node,
                PublishedNode::ProviderConstructor(PublishedProviderConstructor {
                    id: crate::ProviderId::new("//pkg:defs.bzl", "Info").unwrap(),
                    schema: PublishedProviderSchema::List(names),
                    init: None,
                }),
            )
            .unwrap();
        draft
            .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
            .unwrap();
        node
    };
    let mut dense = PublishedValueArenaBuilder::new();
    install(&mut dense, names.clone());
    install(&mut dense, names.clone());
    let dense = dense
        .seal(Arc::new(Originals {
            roots: 2,
            imports: Vec::new(),
        }))
        .unwrap();
    let mut draft = PublishedValueArenaBuilder::new();
    let first = install(&mut draft, names.clone());
    let second = install(&mut draft, Arc::from(names.as_ref()));
    let independent = install(&mut draft, names.clone());
    for _ in draft.charged_visits()..NODE_LIMIT - 320 {
        draft.charge_visit().unwrap();
    }
    let emitted = draft
        .emit_regions_for_originals(3, &[&[first, second], &[independent]])
        .unwrap();
    let slots: Box<[_]> = emitted
        .layout()
        .regions()
        .map(|(_, count)| RegionRootSlots {
            slots: (0..count)
                .map(|index| {
                    (
                        PublishedNodeId::new(index).unwrap(),
                        PublishedRootSlot::new(index).unwrap(),
                    )
                })
                .collect(),
            root_count: count,
            retained_root_records: count,
        })
        .collect();
    let counts: Vec<_> = slots.iter().map(|region| region.root_count).collect();
    let bound = emitted
        .bind(slots, |region, imports| {
            Ok(Arc::new(Originals {
                roots: counts[region],
                imports: imports.to_vec(),
            }))
        })
        .unwrap();
    let first = bound.value(first).unwrap();
    let independent = bound.value(independent).unwrap();
    assert_eq!(first.arena().shape().visits, dense.shape().visits);
    assert_ne!(first.arena().identity(), independent.arena().identity());
    for root in [first, bound.value(second).unwrap(), independent] {
        let PublishedNode::ProviderConstructor(PublishedProviderConstructor {
            schema: PublishedProviderSchema::List(stored),
            ..
        }) = root.node()
        else {
            panic!("expected provider names");
        };
        assert!(Arc::ptr_eq(stored, &names));
    }
}

#[test]
fn a_relocated_source_anchor_keeps_its_label_storage_and_edges() {
    let publish = |target: &str, regional| {
        let mut draft = PublishedValueArenaBuilder::new();
        let node = draft.reserve().unwrap();
        let label = slug_identity_v2::CanonicalLabel::parse(&format!("@@//pkg:{target}")).unwrap();
        let file = AnalysisValue::artifact(crate::AnalysisArtifact::Source(label));
        let slot = PublishedRootSlot::new(0).unwrap();
        draft.set_source_artifact(node, &file).unwrap();
        draft.set_original_slot(node, slot).unwrap();
        if regional {
            let emitted = draft.emit_regions_for_originals(1, &[&[node]]).unwrap();
            let slots = Box::new([RegionRootSlots {
                slots: vec![(node, slot)],
                root_count: 1,
                retained_root_records: 1,
            }]);
            emitted
                .bind(slots, |_, imports| {
                    Ok(Arc::new(Originals {
                        roots: 1,
                        imports: imports.to_vec(),
                    }))
                })
                .unwrap()
                .value(node)
                .unwrap()
                .arena()
                .shape()
        } else {
            let originals = binding(&draft, 1);
            draft.seal(originals).unwrap().shape()
        }
    };
    let longer = "x".repeat(96);
    let dense = publish(&longer, false);
    let regional = publish(&longer, true);
    assert_eq!(regional.edges, dense.edges);
    assert_eq!(regional.visits, dense.visits);
    let target_bytes = |name: &str| {
        slug_identity_v2::TargetName::parse(name)
            .unwrap()
            .retained_capacity_bytes()
    };
    let delta = target_bytes(&longer) - target_bytes("x");
    assert_eq!(dense.bytes - publish("x", false).bytes, delta);
    assert_eq!(regional.bytes - publish("x", true).bytes, delta);
}

#[test]
fn a_tracked_function_admits_its_owner_when_the_destination_is_sealed() {
    let owner = crate::published_value::tests::counted_owner();
    let shape = |regional| {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.track_retention_regions().unwrap();
        draft.audit_function_row_owner_at_depth(&owner, 0).unwrap();
        let id = draft.reserve().unwrap();
        let range = draft.append_edges(&[]).unwrap();
        draft
            .set_node(
                id,
                PublishedNode::Function(PublishedFunction {
                    symbol: PublishedFunctionSymbol::new(
                        owner.clone(),
                        FunctionSymbolName::Exported("f".into()),
                    ),
                    code: PublishedCode {
                        source: retained_facts::tests::source(0),
                        name: "f".into(),
                        definition: crate::CallableDefinitionSpan { start: 0, end: 1 },
                        dependencies: range,
                        globals: Arc::from([]),
                    },
                    parameters: Arc::from([]),
                    return_annotation: None,
                    capture_names: Arc::from([]),
                    captures: range,
                }),
            )
            .unwrap();
        draft
            .set_original_slot(id, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        assert!(draft.owners().is_empty());
        let root = if regional {
            let emitted = draft.emit_regions_for_originals(1, &[&[id]]).unwrap();
            let slots = Box::new([RegionRootSlots {
                slots: vec![(id, PublishedRootSlot::new(0).unwrap())],
                root_count: 1,
                retained_root_records: 1,
            }]);
            emitted
                .bind(slots, |_, imports| {
                    Ok(Arc::new(Originals {
                        roots: 1,
                        imports: imports.to_vec(),
                    }))
                })
                .unwrap()
                .value(id)
                .unwrap()
        } else {
            draft
                .seal(Arc::new(Originals {
                    roots: 1,
                    imports: Vec::new(),
                }))
                .unwrap()
                .value(id)
                .unwrap()
        };
        let [actual] = root.arena().owners() else {
            panic!("expected the function owner");
        };
        assert_eq!(actual.storage_identity(), owner.storage_identity());
        root.arena().shape()
    };
    assert_eq!(shape(true).visits, shape(false).visits);
    let mut draft = PublishedValueArenaBuilder::new();
    draft.track_retention_regions().unwrap();
    assert!(
        draft
            .audit_function_row_owner_at_depth(&owner, DEPTH_LIMIT)
            .unwrap_err()
            .is_limit()
    );
}

#[test]
fn relocated_sources_keep_full_facts_without_replaying_the_source_body() {
    use retained_facts::tests::code;
    use retained_facts::tests::source;

    let source = source(2048);
    let mut original = PublishedValueArenaBuilder::new();
    code(&mut original, source.clone());
    let prior = seal(original);
    assert!(source.fact_count() > 1024);
    for imported in [false, true] {
        let mut draft = PublishedValueArenaBuilder::new();
        if imported {
            draft.import(prior.clone()).unwrap();
        }
        let left = code(&mut draft, source.clone());
        let right = code(&mut draft, source.clone());
        for _ in draft.charged_visits()..NODE_LIMIT - 1024 {
            draft.charge_visit().unwrap();
        }
        let emitted = draft
            .emit_regions_for_originals(0, &[&[left], &[right]])
            .unwrap();
        let slots = emitted
            .layout()
            .regions()
            .map(|_| RegionRootSlots {
                slots: Vec::new(),
                root_count: 0,
                retained_root_records: 0,
            })
            .collect();
        let bound = emitted
            .bind(slots, |_, imports| {
                Ok(Arc::new(Originals {
                    roots: 0,
                    imports: imports.to_vec(),
                }))
            })
            .unwrap();
        for root in [left, right] {
            let root = bound.value(root).unwrap();
            assert!(root.arena().sources()[0].shares_storage_with(&source));
            assert!(root.arena().imports().is_empty());
            assert_eq!(root.arena().shape().visits, prior.shape().visits);
        }
    }
}

#[test]
fn a_sibling_row_index_preserves_local_and_imported_overlap_credits() {
    let value = AnalysisValue::artifact(crate::AnalysisArtifact::Source(
        slug_identity_v2::CanonicalLabel::parse("@@//pkg:file").unwrap(),
    ));
    let install = |draft: &mut PublishedValueArenaBuilder, slot| {
        let row = draft.reserve().unwrap();
        let atom = draft.native_atom_borrowed(&value).unwrap();
        draft.set_node(row, PublishedNode::Native(atom)).unwrap();
        draft
            .set_original_slot(row, PublishedRootSlot::new(slot).unwrap())
            .unwrap();
    };
    let mut sibling = PublishedValueArenaBuilder::new();
    sibling.keep_region_row_backing_index = true;
    install(&mut sibling, 0);
    install(&mut sibling, 1);
    let sibling = sibling.prepare_for_originals(2, 2).unwrap();
    let lookup = sibling.region_row_backing_index.clone().unwrap();
    let sibling = sibling
        .bind(Arc::new(Originals {
            roots: 2,
            imports: Vec::new(),
        }))
        .unwrap();
    let build = |borrow_index: bool| {
        let mut draft = PublishedValueArenaBuilder::new();
        if borrow_index {
            draft.offer_imported_row_index(&sibling, &lookup);
        }
        draft.import(sibling.clone()).unwrap();
        let imported = draft.cached_import_visits();
        let import_work = draft.charged_visits();
        install(&mut draft, 0);
        let originals = binding(&draft, 1);
        (draft.seal(originals).unwrap(), imported, import_work)
    };
    let (regular, regular_imported, regular_work) = build(false);
    let (regional, regional_imported, regional_work) = build(true);
    assert_eq!(regional_imported, regular_imported);
    assert_eq!(regional.shape().visits, regular.shape().visits);
    // The imported proof saves the package text and File backing encounters.
    assert_eq!(regular_work - regional_work, 2);
}

#[test]
fn a_bound_region_releases_unrelated_siblings_and_unused_prior_arenas() {
    let prior = seal(builder(0));
    let weak_prior = Arc::downgrade(&prior.0);
    let mut draft = PublishedValueArenaBuilder::new();
    draft.track_retention_regions().unwrap();
    draft.import(prior).unwrap();
    let shared = cell(&mut draft);
    let mut root = |slot| {
        let row = draft.reserve().unwrap();
        let range = draft
            .compact_edges(&[PublishedEdge::Local(shared)])
            .unwrap();
        draft.set_node(row, PublishedNode::List(range)).unwrap();
        draft
            .set_original_slot(row, PublishedRootSlot::new(slot).unwrap())
            .unwrap();
        row
    };
    let left = root(0);
    let right = root(1);
    let emitted = draft
        .emit_regions_for_originals(2, &[&[left], &[right]])
        .unwrap();
    let slots = emitted
        .layout()
        .regions()
        .map(|(mask, _)| {
            let root_count = usize::from(mask != 3);
            RegionRootSlots {
                slots: if root_count == 0 {
                    Vec::new()
                } else {
                    vec![(PublishedNodeId(0), PublishedRootSlot(0))]
                },
                root_count,
                retained_root_records: root_count,
            }
        })
        .collect::<Box<[_]>>();
    let counts: Vec<_> = slots.iter().map(|slot| slot.root_count).collect();
    let bound = emitted
        .bind(slots, |index, imports| {
            Ok(Arc::new(Originals {
                roots: counts[index],
                imports: imports.to_vec(),
            }))
        })
        .unwrap();
    let keep = bound.value(left).unwrap();
    let weak_sibling = Arc::downgrade(&bound.value(right).unwrap().arena().0);
    let weak_shared = Arc::downgrade(&bound.value(shared).unwrap().arena().0);
    assert_eq!(keep.arena().shape().nodes, 2);
    assert_eq!(keep.arena().imports().len(), 1);
    assert!(weak_prior.upgrade().is_none());
    drop(bound);
    assert!(weak_sibling.upgrade().is_none());
    assert!(weak_shared.upgrade().is_some());
    drop(keep);
    assert!(weak_shared.upgrade().is_none());
}

#[test]
fn an_explicit_owner_survives_function_row_preflight() {
    let mut draft = PublishedValueArenaBuilder::new();
    let row_owner = crate::published_value::tests::counted_owner();
    let declared = crate::published_value::tests::counted_owner();
    draft
        .audit_function_row_owner_at_depth(&row_owner, 0)
        .unwrap();
    draft
        .audit_function_row_owner_at_depth(&declared, 0)
        .unwrap();
    draft.audit_owner_shape(&declared).unwrap();
    let root = cell(&mut draft);
    let emitted = draft.emit_regions_for_originals(0, &[&[root]]).unwrap();
    let slots = vec![RegionRootSlots {
        slots: Vec::new(),
        root_count: 0,
        retained_root_records: 0,
    }]
    .into_boxed_slice();
    let bound = emitted
        .bind(slots, |_, imports| {
            Ok(Arc::new(Originals {
                roots: 0,
                imports: imports.to_vec(),
            }))
        })
        .unwrap();
    let root = bound.value(root).unwrap();
    let [actual] = root.arena().owners() else {
        panic!("expected the explicit owner");
    };
    assert_eq!(actual.storage_identity(), declared.storage_identity());
}

#[test]
fn a_regional_file_target_uses_its_forward_view_and_shared_files() {
    let label = slug_identity_v2::CanonicalLabel::parse("@@//pkg:file").unwrap();
    let default =
        crate::DefaultInfo::from_file_target(crate::AnalysisArtifact::Source(label.clone()));
    let mut draft = PublishedValueArenaBuilder::new();
    let target = draft.reserve().unwrap();
    let view = draft.reserve().unwrap();
    let files = draft.reserve().unwrap();
    let placeholder = cell(&mut draft);
    let files_to_run = draft
        .files_to_run_atom_borrowed(default.files_to_run())
        .unwrap();
    let values = draft.compact_edges(&[]).unwrap();
    draft
        .set_node(
            files,
            PublishedNode::Provider(PublishedProvider {
                identity: crate::ProviderIdentity::builtin("FilesToRunProvider").into(),
                names: Arc::<[_]>::from([]).into(),
                values,
                has_schema: false,
                files_to_run: Some(files_to_run),
            }),
        )
        .unwrap();
    let values = draft
        .compact_edges(&[placeholder, placeholder, placeholder, files].map(PublishedEdge::Local))
        .unwrap();
    draft
        .set_node(
            view,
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
        .unwrap();
    let target_row = draft
        .file_target(
            &crate::AnalysisTargetIdentity::null(label.clone()),
            PublishedFileDefault(view),
        )
        .unwrap();
    draft.set_node(target, target_row).unwrap();
    let list = draft.reserve().unwrap();
    let values = draft
        .compact_edges(&[PublishedEdge::Local(target)])
        .unwrap();
    draft.set_node(list, PublishedNode::List(values)).unwrap();
    let full = raw(&draft).unwrap();
    let (checked, _) = draft.certify_local((0, 0), &mut 0).unwrap();
    assert_eq!(full.total, checked.total);
    assert_eq!(full.native, checked.native);
    let originals = [target, view, files, list];
    for (slot, node) in originals.into_iter().enumerate() {
        draft
            .set_original_slot(node, PublishedRootSlot::new(slot).unwrap())
            .unwrap();
    }

    let emitted = draft
        .emit_regions_for_originals(originals.len(), &[&[list], &[files]])
        .unwrap();
    let mut slots = emitted
        .layout()
        .regions()
        .map(|_| RegionRootSlots {
            slots: Vec::new(),
            root_count: 0,
            retained_root_records: 0,
        })
        .collect::<Box<[_]>>();
    for node in originals {
        let (group, local) = emitted.layout().location(node).unwrap();
        let region = &mut slots[group];
        let slot = PublishedRootSlot::new(region.root_count).unwrap();
        region.slots.push((local, slot));
        region.root_count += 1;
        region.retained_root_records += 1;
    }
    let counts: Vec<_> = slots.iter().map(|slot| slot.root_count).collect();
    let bound = emitted
        .bind(slots, |group, imports| {
            Ok(Arc::new(Originals {
                roots: counts[group],
                imports: imports.to_vec(),
            }))
        })
        .unwrap();
    let list = bound.value(list).unwrap();
    let target = bound.value(target).unwrap();
    assert_eq!(
        list.arena().imports()[0].identity(),
        target.arena().identity()
    );
    let files = bound.value(files).unwrap();
    assert_eq!(
        target.arena().imports()[0].identity(),
        files.arena().identity()
    );
    let PublishedNode::FileTarget(row) = target.node() else {
        panic!("expected file target");
    };
    assert!(matches!(
        row.identity(target.arena()).unwrap(),
        PublishedTargetIdentityRef::SourceFile(actual) if actual == &label
    ));
    let crate::ProviderValue::DefaultInfo(projected) = row.project_default(target.arena()).unwrap()
    else {
        panic!("expected DefaultInfo");
    };
    assert_eq!(projected, default);
    assert!(projected.files().shares_node_with(default.files()));
}

#[test]
fn retention_masks_keep_cycles_and_local_backings_with_every_consumer() {
    let mut draft = PublishedValueArenaBuilder::new();
    draft.track_retention_regions().unwrap();
    cell(&mut draft); // Orphan outside every retained group.
    draft.set_retention_group(Some(0)).unwrap();
    let first = draft.reserve().unwrap();
    let second = draft.reserve().unwrap();
    for (row, child) in [(first, second), (second, first)] {
        draft
            .set_node(
                row,
                PublishedNode::Cell {
                    contents: Some(PublishedEdge::Local(child)),
                },
            )
            .unwrap();
    }

    let shared = AnalysisValue::artifact(crate::AnalysisArtifact::Source(
        slug_identity_v2::CanonicalLabel::parse("@@//pkg:file").unwrap(),
    ));
    let file = |draft: &mut PublishedValueArenaBuilder| {
        let id = draft.reserve().unwrap();
        draft.set_source_artifact(id, &shared).unwrap();
        draft
            .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
        id
    };
    let anchor = file(&mut draft);
    let list = |draft: &mut PublishedValueArenaBuilder, contents: [PublishedNodeId; 2]| {
        let id = draft.reserve().unwrap();
        let edges = draft
            .compact_edges(&contents.map(PublishedEdge::Local))
            .unwrap();
        draft.set_node(id, PublishedNode::List(edges)).unwrap();
        draft
            .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
        id
    };
    let left = list(&mut draft, [first, anchor]);
    draft.set_retention_group(Some(1)).unwrap();
    draft.begin_record(1).unwrap().retain(second).unwrap();
    let visits = draft.charged_visits();
    let record = draft.begin_record(0).unwrap();
    let record::PublishedSourceRecord::Alias(repeated) = record
        .source_artifact(&shared, 0, |_, _, _| Ok(None), std::convert::identity)
        .unwrap()
    else {
        panic!("expected a distinct original sharing the source anchor");
    };
    assert_eq!(draft.charged_visits() - visits, 1);
    draft
        .set_original_slot(repeated, PublishedRootSlot::new(repeated.index()).unwrap())
        .unwrap();
    let bridge = list(&mut draft, [second, second]);
    let delayed = list(&mut draft, [bridge, bridge]);
    let right = list(&mut draft, [delayed, repeated]);
    draft.set_retention_group(None).unwrap();
    let roots: &[&[_]] = &[&[left], &[right]];
    let (prepared, combined, report) = draft
        .prepare_for_originals_with_regions(9, 9, roots, |_, _| Ok(()))
        .unwrap();

    let mut work = 0;
    let mut bytes = 0;
    let plan = prepared
        .retention_regions(roots, |visits, storage| {
            work += visits;
            bytes += storage;
            Ok(())
        })
        .unwrap();
    let regions = plan.regions().collect::<Vec<_>>();
    assert_eq!(combined, plan);
    assert_eq!(regions, &[(0, 1), (3, 4), (1, 1), (2, 3)]);
    assert_eq!(
        (
            report.references,
            report.sibling_imports,
            report.prior_imports
        ),
        (11, 2, 0)
    );
    let buffers = prepared.storage.rows.region_buffers().unwrap();
    assert!(
        buffers
            .iter()
            .map(|rows| rows.len())
            .eq(regions.iter().map(|(_, n)| *n))
    );
    for (id, row) in prepared.storage.rows.iter().enumerate() {
        let (region, ordinal) = plan.location(PublishedNodeId::new(id).unwrap()).unwrap();
        assert!(std::ptr::eq(row, &buffers[region][ordinal.index()]));
    }
    for (ordinal, node) in [first, second, anchor, repeated].into_iter().enumerate() {
        assert_eq!(
            plan.location(node),
            Some((1, PublishedNodeId::new(ordinal).unwrap()))
        );
    }
    assert_eq!(
        plan.location(repeated),
        Some((1, PublishedNodeId::new(3).unwrap()))
    );
    assert_eq!(
        plan.location(left),
        Some((2, PublishedNodeId::new(0).unwrap()))
    );
    assert!(bytes >= 9 * std::mem::size_of::<u64>());

    let mut work_left = work - 1;
    assert!(matches!(
        prepared.retention_regions(roots, |visits, _| {
            work_left = work_left
                .checked_sub(visits)
                .ok_or(PublishedValueError::Limit("retention test budget"))?;
            Ok(())
        }),
        Err(PublishedValueError::Limit("retention test budget"))
    ));
}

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
    let make = |inline: bool, repeated: bool| {
        let mut b = PublishedValueArenaBuilder::new();
        let first = PublishedEdge::Local(cell(&mut b));
        let second = PublishedEdge::Local(cell(&mut b));
        let edges = if repeated {
            vec![first; 33]
        } else {
            vec![first, second, first, second]
        };
        let range = if inline {
            b.compact_edges(&edges).unwrap()
        } else {
            b.append_edges(&edges).unwrap()
        };
        let rows = [0, 1].map(|slot| {
            let row = b.reserve().unwrap();
            b.set_node(row, PublishedNode::List(range)).unwrap();
            b.set_original_slot(row, PublishedRootSlot::new(slot).unwrap())
                .unwrap();
            row
        });
        let logical_edges = rows.len() * edges.len();
        assert_eq!(b.local_shape().edges, logical_edges + b.edges.len());
        let original = binding(&b, rows.len());
        let arena = b.seal(original).unwrap();
        assert!(arena.edges(range).unwrap().iter().eq(edges));
        assert_eq!(arena.0.local_shape.edges, logical_edges);
        (arena, rows[0])
    };
    for (repeated, count) in [(false, 4), (true, 33)] {
        let (inline, first) = make(true, repeated);
        let (stored, second) = make(false, repeated);
        assert!(
            inline
                .value(first)
                .unwrap()
                .publication_eq(&stored.value(second).unwrap())
        );
        assert!(matches!(&inline.0.edges, ArenaEdges::Stored(edges) if edges.is_empty()));
        assert_eq!(inline.shape().edges, 2 * count);
        assert_eq!(stored.shape().edges, 2 * count);
        assert_eq!(stored.shape().visits - inline.shape().visits, count);
    }

    let mut b = builder(0);
    let local = PublishedEdge::Local(PublishedNodeId::new(0).unwrap());
    let high = PublishedEdge::Local(PublishedNodeId::new(1 << 15).unwrap());
    assert!(PublishedEdgeRange::pack_local(&[high]).is_none());
    let mut edges = [local; PublishedEdgeRange::INLINE_MAX + 1];
    edges[2] = PublishedEdge::Local(cell(&mut b));
    let wide = b.compact_edges(&edges).unwrap();
    assert_eq!(wide.inline_len(), 0);
    assert_eq!(b.edges.len(), PublishedEdgeRange::INLINE_MAX + 1);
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
    assert_eq!((words.len(), words.words.len()), (10, 2));
    assert_eq!(packed.shape().edges, 7);
    assert_eq!(stored.shape().edges, 7);
    assert_eq!(stored.shape().visits - packed.shape().visits, 8);
    assert_eq!(
        stored.shape().bytes - packed.shape().bytes,
        10 * size_of::<PublishedEdge>() - 2 * size_of::<u64>() - 2 * size_of::<usize>()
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
fn mixed_ranges_preserve_order_and_import_domains() {
    let left = seal(builder(0));
    let right = seal(builder(0));
    let build = |len: usize, pack: bool| {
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
        let edges = &[local, left, right, local, right, left, local, right, left][..len];
        let range = if pack {
            b.compact_edges(edges)
        } else {
            b.append_edges(edges)
        }
        .unwrap();
        let root = b.reserve().unwrap();
        b.set_node(root, PublishedNode::List(range)).unwrap();
        b.set_original_slot(root, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let originals = binding(&b, 1);
        let arena = b.seal(originals).unwrap();
        let view = arena.edges(range).unwrap();
        assert!(view.iter().eq(edges.iter().copied()));
        assert!(view.iter().rev().eq(edges.iter().rev().copied()));
        assert_eq!(view.get(edges.len()), None);
        let mut visited = Vec::new();
        arena
            .value(root)
            .unwrap()
            .visit_storage_edges(|edge| {
                visited.push(edge);
                Ok(())
            })
            .unwrap();
        assert_eq!(visited, edges);
        (arena, root)
    };

    let (inline, inline_root) = build(6, true);
    let (stored, stored_root) = build(6, false);
    assert!(matches!(&inline.0.edges, ArenaEdges::Stored(edges) if edges.len() == 1));
    assert_eq!(stored.shape().visits - inline.shape().visits, 6);
    assert_eq!(stored.shape().edges, inline.shape().edges);
    assert!(
        inline
            .value(inline_root)
            .unwrap()
            .publication_eq(&stored.value(stored_root).unwrap())
    );

    let (packed, packed_root) = build(9, true);
    let (stored, stored_root) = build(9, false);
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
    assert_eq!((words.len(), words.words.len()), (10, 1));
    assert_eq!(packed.shape().edges, stored.shape().edges);
    assert_eq!(stored.shape().visits - packed.shape().visits, 9);
    assert_eq!(
        stored.shape().bytes - packed.shape().bytes,
        10 * size_of::<PublishedEdge>() - size_of::<u64>() - 2 * size_of::<usize>()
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
