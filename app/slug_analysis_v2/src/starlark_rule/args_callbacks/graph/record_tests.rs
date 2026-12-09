//! Actual VM encounters compose one optional row without changing graph facts.
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::published_value::*;
use slug_loading_v2::provider::StarlarkDepsetSuccessorGen::Direct;
use slug_loading_v2::provider::StarlarkDepsetSuccessorGen::Transitive;
use slug_loading_v2::provider::alloc_starlark_depset_parts;
use starlark::environment::GlobalsBuilder;
use starlark::eval::Evaluator;
use starlark::syntax::AstModule;
use starlark::syntax::Dialect;
use starlark::values::FrozenHeap;
use starlark::values::FrozenValue;
use starlark::values::ValueLike;
use starlark::values::structs::AllocStruct;

use super::*;

#[derive(Debug)]
struct Originals(usize);
impl PublishedOriginalBinding for Originals {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn root_count(&self) -> usize {
        self.0
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &[]
    }
}

#[test]
fn source_records_share_native_backings_and_keep_distinct_originals() {
    let module = Module::new();
    let artifact = AnalysisArtifact::Source(
        slug_identity_v2::CanonicalLabel::parse("@@//pkg:file.rs").unwrap(),
    );
    let source = AnalysisValue::artifact(artifact.clone());
    let alloc = |source: &AnalysisValue| {
        module
            .heap()
            .alloc_simple(AnalysisArtifactValue::from_analysis_value(source).unwrap())
    };
    let first = alloc(&source);
    let alias = alloc(&source);
    let other_alias = alloc(&source);
    let distinct = alloc(&AnalysisValue::artifact(artifact));
    let mut b = PublicationBuilder::new(&module);
    let mut lowerer = AnalysisValueLowerer::default();

    let anchor = b.add_value(first, &mut lowerer).unwrap();
    let before = b.graph.charged_visits();
    assert_eq!(b.add_value(first, &mut lowerer).unwrap(), anchor);
    assert_eq!(b.graph.charged_visits() - before, 1);
    let alias_row = b.add_value(alias, &mut lowerer).unwrap();
    let before = b.graph.charged_visits();
    assert_eq!(b.add_value(alias, &mut lowerer).unwrap(), alias_row);
    assert_eq!(b.graph.charged_visits() - before, 1);
    let other_row = b.add_value(other_alias, &mut lowerer).unwrap();
    let before = b.graph.charged_visits();
    assert_eq!(b.add_value(alias, &mut lowerer).unwrap(), alias_row);
    assert_eq!(b.graph.charged_visits() - before, 2);
    let before = b.graph.charged_visits();
    assert_eq!(b.add_value(alias, &mut lowerer).unwrap(), alias_row);
    assert_eq!(b.graph.charged_visits() - before, 1);
    let distinct_row = b.add_value(distinct, &mut lowerer).unwrap();
    assert_eq!(b.values.len(), 2);
    assert_ne!(anchor, alias_row);
    assert_ne!(anchor, distinct_row);

    let (graph, roots) = b.finish();
    assert!(roots[0].ptr_eq(first));
    assert!(roots[1].ptr_eq(alias));
    assert!(roots[2].ptr_eq(other_alias));
    assert!(roots[3].ptr_eq(distinct));
    let arena = graph.seal(Arc::new(Originals(roots.len()))).unwrap();
    let backing = |id| {
        let PublishedNode::SourceArtifact(source) = arena.node(id).unwrap() else {
            panic!("expected source File row");
        };
        arena.source_artifact(source).unwrap()
    };
    assert!(std::ptr::eq(backing(anchor), backing(alias_row)));
    assert!(std::ptr::eq(backing(anchor), backing(other_row)));
    assert!(!std::ptr::eq(backing(anchor), backing(distinct_row)));
}

#[test]
fn typed_file_record_uses_native_work_and_keeps_exact_originals() {
    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::ActionOutputKind;
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    use slug_identity_v2::CanonicalLabel;

    use crate::analysis_value::published::original_roots::OriginalReplay;

    let module = Module::new();
    let root = crate::analysis_value::test_artifact_root();
    let owner = AnalysisConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//pkg:owner").unwrap(),
        root.configuration().shared_canonical_bytes(),
    );
    let native = AnalysisValue::artifact(AnalysisArtifact::Derived {
        owner,
        output: ActionOutput::new(root, "pkg/value.rlib", ActionOutputKind::File),
    });
    let alloc = || {
        module
            .frozen_heap()
            .alloc(AnalysisArtifactValue::from_analysis_value(&native).unwrap())
    };
    let [first, alias] = [alloc(), alloc()];
    let occurrences = [first.occurrence_key(), alias.occurrence_key()];
    assert_ne!(occurrences[0], occurrences[1]);
    let mut lowerer = AnalysisValueLowerer::default();
    let mut exact = PublicationBuilder::new(&module);
    exact.remaining = 0;
    exact
        .value(first.to_value(), &mut lowerer, DEPTH_LIMIT - 1)
        .unwrap();
    assert_eq!(exact.remaining, 0);
    let mut over_depth = PublicationBuilder::new(&module);
    assert!(
        over_depth
            .value(first.to_value(), &mut lowerer, DEPTH_LIMIT)
            .unwrap_err()
            .contains("depth")
    );
    drop(exact);
    drop(over_depth);

    let mut publisher = super::super::Publisher::new(&module);
    publisher.graph.remaining = 0;
    let [first_id, repeated, alias_id] = [first, first, alias].map(|value| {
        let id = publisher.capture(value.to_value(), &mut lowerer).unwrap();
        assert_eq!(publisher.graph.remaining, 0);
        id
    });
    assert_eq!(first_id, repeated);
    assert_ne!(first_id, alias_id);
    let draft = publisher.seal(&mut lowerer).unwrap();
    drop(lowerer);
    let module = module.freeze().unwrap();
    let frozen =
        super::super::FrozenPublisher::from_draft(draft, module.owned_extra_value().unwrap())
            .unwrap();
    let rows = [first_id, alias_id].map(|id| frozen.published(id).unwrap());
    drop(frozen);
    drop(module);
    let mut replay = OriginalReplay::default();
    for (slot, (row, expected)) in rows.into_iter().zip(occurrences).enumerate() {
        assert!(matches!(row.node(), PublishedNode::Native(_)));
        assert_eq!(row.original_slot().unwrap().index(), slot);
        let original = replay.owned_root(&row, |_, _| Ok(())).unwrap();
        assert_eq!(
            original.value().unpack_frozen().unwrap().occurrence_key(),
            expected
        );
    }
}

#[test]
fn depset_record_composes_transitive_diamond_without_replaying_edges() {
    let heap = FrozenHeap::new();
    let depset = |depth, successors| {
        alloc_starlark_depset_parts(
            &heap,
            DepsetOrder::Preorder,
            Some("string".into()),
            AnalysisDepsetOccurrence::new(),
            None,
            depth,
            successors,
        )
    };
    let shared = depset(1, vec![Direct(heap.alloc("shared"))]);
    let left = depset(2, vec![Transitive(shared)]);
    let right = depset(2, vec![Transitive(shared)]);
    let root = depset(
        3,
        vec![
            Direct(heap.alloc("first")),
            Transitive(left),
            Direct(heap.alloc("last")),
            Transitive(right),
        ],
    );
    let module = Module::new();
    let mut lowerer = AnalysisValueLowerer::default();
    let mut builder = PublicationBuilder::new(&module);
    let root_id = builder.add_value(root.to_value(), &mut lowerer).unwrap();
    assert_eq!(builder.graph.charged_visits(), 8);
    assert_eq!(builder.remaining, CALLABLE_GRAPH_NODE_LIMIT - 15);
    assert_eq!(builder.roots.len(), 7);
    let id = |value: starlark::values::FrozenValue| builder.values[&value.to_value().identity()];
    let left_id = id(left);
    let right_id = id(right);
    let shared_id = id(shared);
    let parent = depset(
        4,
        vec![Transitive(root), Transitive(left), Transitive(right)],
    );
    let before = builder.remaining;
    let parent_id = builder.add_value(parent.to_value(), &mut lowerer).unwrap();
    // The header, finish and type read need Host work.
    assert_eq!(before - builder.remaining, 3);
    let (graph, roots) = builder.finish();
    let arena = graph.seal(Arc::new(Originals(roots.len()))).unwrap();
    let successors = |id| {
        let PublishedNode::Depset(row) = arena.node(id).unwrap() else {
            panic!("expected depset row");
        };
        assert_eq!(row.order, DepsetOrder::Preorder);
        assert_eq!(row.element_type, AnalysisValueType::String);
        arena
            .depset_inputs(row)
            .unwrap()
            .iter()
            .map(|input| match input.edge() {
                PublishedEdge::Local(id) => (input.is_transitive(), id.index()),
                _ => panic!("expected local edge"),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        successors(root_id),
        [(false, 5), (true, 1), (false, 6), (true, 4)],
    );
    assert_eq!(successors(left_id), [(true, shared_id.index())]);
    assert_eq!(successors(right_id), [(true, shared_id.index())]);
    assert_eq!(successors(shared_id), [(false, 3)]);
    assert_eq!(
        successors(parent_id),
        [
            (true, root_id.index()),
            (true, left_id.index()),
            (true, right_id.index()),
        ],
    );

    for (remaining, allowed) in [(8, true), (7, false)] {
        let mut builder = PublicationBuilder::new(&module);
        while builder.graph.charged_visits() < NODE_LIMIT - remaining {
            builder.graph.charge_visit().unwrap();
        }
        let result = builder.add_value(root.to_value(), &mut lowerer);
        assert_eq!(result.is_ok(), allowed);
        assert_eq!(builder.graph.charged_visits(), NODE_LIMIT);
        if !allowed {
            assert!(builder.graph.charge_bytes(0).is_err());
        }
    }
}

#[test]
fn sequential_depset_drafts_reuse_paid_storage_and_admit_growth_before_writing() {
    let heap = FrozenHeap::new();
    let members = ["one", "two", "three", "four", "five"].map(|value| heap.alloc(value));
    let depset = |members: &[FrozenValue]| {
        alloc_starlark_depset_parts(
            &heap,
            DepsetOrder::Preorder,
            Some("string".into()),
            AnalysisDepsetOccurrence::new(),
            None,
            1,
            members.iter().copied().map(Direct).collect(),
        )
    };
    let small = depset(&members[..1]);
    let equal_shape = depset(&members[1..2]);
    let wide = depset(&members);
    let module = Module::new();
    let setup = || {
        let mut builder = PublicationBuilder::new(&module);
        let mut lowerer = AnalysisValueLowerer::default();
        for member in members {
            builder.add_value(member.to_value(), &mut lowerer).unwrap();
        }
        let first = builder.graph.reserve().unwrap();
        let next = builder.graph.reserve().unwrap();
        (builder, lowerer, first, next)
    };
    let (mut control, mut lowerer, first, next) = setup();
    let baseline = control.graph.charged_bytes();
    assert!(
        control
            .depset(small.to_value(), first, &mut lowerer, 0)
            .unwrap()
    );
    let warm_bytes = control.graph.charged_bytes();
    assert!(
        control
            .depset(wide.to_value(), next, &mut lowerer, 0)
            .unwrap()
    );
    let first_bytes = warm_bytes - baseline;
    let growth_bytes = control.graph.charged_bytes() - warm_bytes;
    assert!(first_bytes > 0 && growth_bytes > 0);

    for (warm, required) in [(false, first_bytes), (true, growth_bytes)] {
        for deficit in 0..=1 {
            let (mut builder, mut lowerer, first, next) = setup();
            let (value, destination) = if warm {
                assert!(
                    builder
                        .depset(small.to_value(), first, &mut lowerer, 0)
                        .unwrap()
                );
                (wide, next)
            } else {
                (small, first)
            };
            let edges_before = builder.graph.local_shape().edges;
            builder
                .graph
                .charge_bytes(BYTE_LIMIT - builder.graph.charged_bytes() - required + deficit)
                .unwrap();
            let result = builder.depset(value.to_value(), destination, &mut lowerer, 0);
            if deficit == 0 {
                assert!(result.unwrap());
                assert_eq!(builder.graph.charged_bytes(), BYTE_LIMIT);
                if !warm {
                    assert!(
                        builder
                            .depset(equal_shape.to_value(), next, &mut lowerer, 0)
                            .unwrap()
                    );
                    assert_eq!(builder.graph.charged_bytes(), BYTE_LIMIT);
                }
            } else {
                assert!(result.is_err());
                assert!(builder.graph.node(destination).is_err());
                assert_eq!(builder.graph.local_shape().edges, edges_before);
                assert!(builder.graph.charge_bytes(0).is_err());
            }
        }
    }
}

#[test]
fn nested_depset_drafts_preserve_both_ordered_successor_spans() {
    let heap = FrozenHeap::new();
    let depset = |element_type: &str, members: [FrozenValue; 2]| {
        alloc_starlark_depset_parts(
            &heap,
            DepsetOrder::Preorder,
            Some(element_type.into()),
            AnalysisDepsetOccurrence::new(),
            None,
            1,
            members.into_iter().map(Direct).collect(),
        )
    };
    let strings = [heap.alloc("first"), heap.alloc("second")];
    let inner = depset("string", strings);
    let structs = [
        heap.alloc(AllocStruct([("nested", inner)])),
        heap.alloc(AllocStruct([("nested", strings[0])])),
    ];
    let outer = depset("struct", structs);
    let module = Module::new();
    let mut builder = PublicationBuilder::new(&module);
    let outer_id = builder
        .add_value(outer.to_value(), &mut AnalysisValueLowerer::default())
        .unwrap();
    let id = |value: FrozenValue| builder.values[&value.to_value().identity()];
    let expected = [(outer_id, structs.map(id)), (id(inner), strings.map(id))];
    let (graph, roots) = builder.finish();
    let arena = graph.seal(Arc::new(Originals(roots.len()))).unwrap();
    for (node, members) in expected {
        let PublishedNode::Depset(row) = arena.node(node).unwrap() else {
            panic!("expected a depset row");
        };
        assert!(
            arena
                .depset_inputs(row)
                .unwrap()
                .iter()
                .eq(members
                    .map(|member| PublishedDepsetInput::direct(PublishedEdge::Local(member))))
        );
    }
}

#[test]
fn value_record_literal_and_memo_keep_host_and_native_work_distinct() {
    let module = Module::new();
    let mut lowerer = AnalysisValueLowerer::default();
    let mut b = PublicationBuilder::new(&module);
    let id = b.add_value(Value::new_none(), &mut lowerer).unwrap();
    assert_eq!(
        b.graph.charged_visits(),
        1,
        "the encounter installs the scalar"
    );
    assert_eq!(b.remaining, CALLABLE_GRAPH_NODE_LIMIT - 1);
    let bytes = b.graph.charged_bytes();
    let roots = b.roots.len();
    assert_eq!(b.add_value(Value::new_none(), &mut lowerer).unwrap(), id);
    assert_eq!(b.graph.charged_visits(), 2, "memo encounter is still paid");
    assert_eq!(b.remaining, CALLABLE_GRAPH_NODE_LIMIT - 1);
    assert_eq!(b.graph.charged_bytes(), bytes);
    assert_eq!(b.roots.len(), roots);
    assert_eq!(b.values.len(), 1);
    assert_eq!(b.graph.local_shape().nodes, 1);
    let (native, roots) = b.finish();
    let producer_bytes = native.charged_bytes();
    let actual = native.seal(Arc::new(Originals(roots.len()))).unwrap();
    let mut reference = PublishedValueArenaBuilder::new();
    let row = reference.reserve().unwrap(); // Public reserve remains paid.
    let leaf = reference.none_leaf().unwrap();
    reference.set_node(row, leaf).unwrap();
    reference
        .set_original_slot(row, PublishedRootSlot::new(0).unwrap())
        .unwrap();
    let reference_bytes = reference.charged_bytes();
    let reference = reference.seal(Arc::new(Originals(1))).unwrap();
    let mut map_forecast = PublishedValueArenaBuilder::new();
    storage::PeakCredit::default()
        .map::<ValueIdentity<'_>, PublishedNodeId>(&mut map_forecast, 1)
        .unwrap();
    assert_eq!(
        actual.shape().bytes - reference.shape().bytes,
        producer_bytes - reference_bytes - map_forecast.charged_bytes(),
        "only the dead lookup map is excluded; the root and leaf stay retained"
    );
    assert_eq!(
        actual.shape().visits,
        reference.shape().visits,
        "both routes retain the same leaf and original"
    );
    assert!(
        actual
            .value(id)
            .unwrap()
            .publication_eq(&reference.value(row).unwrap())
    );
    for (remaining, allowed) in [(1, true), (0, false)] {
        let mut b = PublicationBuilder::new(&module);
        while b.graph.charged_visits() < NODE_LIMIT - remaining {
            b.graph.charge_visit().unwrap();
        }
        let result = b.add_value(Value::new_none(), &mut lowerer);
        assert_eq!(result.is_ok(), allowed);
        assert_eq!(b.graph.charged_visits(), NODE_LIMIT);
        if allowed {
            assert_eq!(b.roots.len(), 1);
            assert_eq!(b.remaining, CALLABLE_GRAPH_NODE_LIMIT - 1);
        } else {
            assert_eq!(b.remaining, CALLABLE_GRAPH_NODE_LIMIT);
            assert!(b.roots.is_empty());
            assert!(b.graph.charge_bytes(0).is_err());
        }
    }
}

#[tokio::test]
async fn compiled_inspection_debits_both_budgets_without_spending_host_headroom() {
    use starlark::eval::DefDependency;
    use starlark::eval::InspectionBudget;

    let loaded = loaded_source::LoadedSource::new(
        "def callback(value): return value\ndef entry(ctx): return callback\n",
    )
    .await;
    let module = Module::new();
    let callback = loaded.invoke(&module, Value::new_none());
    let code = inspect_def(callback, Some(&module)).unwrap().code();
    let mut builder = PublicationBuilder::new(&module);
    builder
        .sources
        .authority(
            code.original_module_client_data(),
            code.source(),
            &mut builder.graph,
            &mut builder.remaining,
        )
        .unwrap();

    let mut budget = InspectionBudget {
        remaining_nodes: CALLABLE_GRAPH_NODE_LIMIT,
        maximum_depth: CALLABLE_GRAPH_DEPTH_LIMIT,
    };
    let mut source_checks = 0;
    code.visit_dependencies(&mut budget, &mut |event| {
        assert!(matches!(event, DefDependency::Source(_)));
        source_checks += 1;
        Ok(())
    })
    .unwrap();
    let inspected = CALLABLE_GRAPH_NODE_LIMIT - budget.remaining_nodes;
    assert!(inspected > 0);
    // Enter the code and look up its primed authority before walking the body.
    let code_visits = 2 + inspected + source_checks;
    let native_before = NODE_LIMIT - code_visits - 1;
    while builder.graph.charged_visits() < native_before {
        builder.graph.charge_visit().unwrap();
    }
    let host_before = builder.remaining;
    let mut lowerer = AnalysisValueLowerer::default();
    builder.code(code, &mut lowerer, 0).unwrap();
    assert_eq!(builder.graph.charged_visits() - native_before, code_visits);
    assert_eq!(host_before - builder.remaining, code_visits);

    // A new scalar uses the final native visit and one Host-only visit.
    builder.add_value(Value::new_none(), &mut lowerer).unwrap();
    assert_eq!(builder.graph.charged_visits(), NODE_LIMIT);
    assert_eq!(host_before - builder.remaining, code_visits + 1);
}

#[test]
fn value_record_real_list_aliases_and_in_progress_cycle_keep_actual_ids() {
    let module = Module::new();
    Evaluator::new(&module)
        .eval_module(
            AstModule::parse(
                "record.star",
                "shared = []\npayload = [shared, shared, []]\ncycle = []\ncycle.append(cycle)\n"
                    .into(),
                &Dialect::Standard,
            )
            .unwrap(),
            &GlobalsBuilder::new().build(),
        )
        .unwrap();
    let payload = module.get("payload").unwrap();
    let mut lowerer = AnalysisValueLowerer::default();
    let mut b = PublicationBuilder::new(&module);
    let root = b.add_value(payload, &mut lowerer).unwrap();
    assert_eq!(
        b.roots.len(),
        3,
        "root, actual shared list, independent equal list"
    );
    assert_eq!(b.graph.local_shape().nodes, 3);
    assert_eq!(
        b.graph.charged_visits(),
        4,
        "three container records and one exact memo encounter"
    );
    assert_eq!(b.remaining, CALLABLE_GRAPH_NODE_LIMIT - 3);
    let (native, roots) = b.finish();
    let arena = native.seal(Arc::new(Originals(roots.len()))).unwrap();
    let PublishedNode::List(range) = arena.node(root).unwrap() else {
        panic!("list")
    };
    let edges = arena.edges(*range).unwrap();
    assert_eq!(edges.len(), 3);
    assert_eq!(edges.get(0), edges.get(1));
    assert_ne!(edges.get(0), edges.get(2));
    let cycle = module.get("cycle").unwrap();
    let mut b = PublicationBuilder::new(&module);
    let id = b.add_value(cycle, &mut lowerer).unwrap();
    assert_eq!(b.values.get(&cycle.identity()), Some(&id));
    assert_eq!(b.roots.len(), 1);
    assert_eq!(b.graph.local_shape().nodes, 1);
    assert_eq!(
        b.graph.local_shape().edges,
        1,
        "the inline range retains its complete row membership"
    );
    assert_eq!(
        b.graph.charged_visits(),
        2,
        "one container record and one in-progress memo encounter"
    );
    let (native, roots) = b.finish();
    assert!(matches!(
        native.seal(Arc::new(Originals(roots.len()))),
        Err(PublishedValueError::Unsupported("cyclic native projection"))
    ));
    // No cyclic VM freeze is needed to prove its exact native structural refusal.

    let mut bounded = PublicationBuilder::new(&module);
    assert!(bounded.value(payload, &mut lowerer, DEPTH_LIMIT).is_err());
    assert_eq!(bounded.graph.charged_visits(), 1);
    assert_eq!(bounded.roots.len(), 1, "depth is checked before any child");

    let mut bounded = PublicationBuilder::new(&module);
    bounded.remaining = 0;
    assert_eq!(
        bounded.add_value(payload, &mut lowerer).unwrap_err(),
        "Args callable inspection visit limit"
    );
    assert_eq!(bounded.graph.charged_visits(), 1);
    assert_eq!(bounded.roots.len(), 1, "host admission precedes any child");
}

#[test]
fn container_members_can_spend_native_credit_after_the_host_header() {
    use starlark::values::list::AllocList;

    let module = Module::new();
    let value = module.heap().alloc(AllocList([Value::new_none(); 3]));
    let mut lowerer = AnalysisValueLowerer::default();
    for (native_left, allowed) in [(4, true), (3, false)] {
        let mut b = PublicationBuilder::new(&module);
        b.add_value(Value::new_none(), &mut lowerer).unwrap();
        b.remaining = 1;
        while b.graph.charged_visits() < NODE_LIMIT - native_left {
            b.graph.charge_visit().unwrap();
        }
        let result = b.add_value(value, &mut lowerer);
        assert_eq!(b.remaining, 0);
        if allowed {
            assert!(result.is_ok());
            assert_eq!(b.graph.charged_visits(), NODE_LIMIT);
        } else {
            assert!(
                result
                    .unwrap_err()
                    .starts_with("Args borrowed container membership limit")
            );
            assert_eq!(b.graph.charged_visits(), NODE_LIMIT - native_left + 1);
        }
    }
    let mut b = PublicationBuilder::new(&module);
    assert!(b.check_capture_membership(NODE_LIMIT).is_ok());
    assert!(b.check_capture_membership(NODE_LIMIT + 1).is_err());
    b.remaining = 2;
    while b.graph.charged_visits() < NODE_LIMIT - 3 {
        b.graph.charge_visit().unwrap();
    }
    assert!(b.check_capture_membership(5).is_ok());
    assert!(b.check_capture_membership(6).is_err());
    assert!(b.check_membership(2).is_ok());
    assert!(b.check_membership(3).is_err());
}

#[test]
fn value_record_host_and_scratch_failure_precede_copy_and_memo_growth() {
    let module = Module::new();
    let mut lowerer = AnalysisValueLowerer::default();
    let mut b = PublicationBuilder::new(&module);
    b.remaining = 1;
    let scalar = b.add_value(Value::new_none(), &mut lowerer).unwrap();
    assert_eq!(b.remaining, 0);
    assert_eq!(
        b.add_value(Value::new_none(), &mut lowerer).unwrap(),
        scalar
    );
    let before = b.graph.charged_visits();
    let nodes = b.graph.local_shape().nodes;
    let error = b
        .add_value(Value::new_bool(true), &mut lowerer)
        .unwrap_err();
    assert_eq!(error, "Args callable inspection visit limit");
    assert_eq!(b.graph.charged_visits(), before + 1);
    assert_eq!(b.graph.local_shape().nodes, nodes);
    assert_eq!(b.roots.len(), 1);
    assert_eq!(b.values.len(), 1);
    assert!(
        b.graph.charge_bytes(0).is_err(),
        "explicit host abort poisons without another visit"
    );
    let mut b = PublicationBuilder::new(&module);
    assert!(
        b.value(Value::new_none(), &mut lowerer, DEPTH_LIMIT + 1)
            .is_err()
    );
    assert_eq!(b.graph.charged_visits(), 0);
    assert_eq!(b.remaining, CALLABLE_GRAPH_NODE_LIMIT);
    assert!(b.roots.is_empty());
    assert!(b.values.is_empty());
    let mut forecast = PublishedValueArenaBuilder::new();
    storage::PeakCredit::default()
        .map::<ValueIdentity<'_>, PublishedNodeId>(&mut forecast, 1)
        .unwrap();
    let map_bytes = forecast.charged_bytes();
    for allowance in [1, map_bytes] {
        let mut b = PublicationBuilder::new(&module);
        b.graph.charge_bytes(BYTE_LIMIT - allowance).unwrap();
        assert!(b.add_value(Value::new_none(), &mut lowerer).is_err());
        assert_eq!(b.graph.charged_visits(), 1);
        assert_eq!(b.remaining, CALLABLE_GRAPH_NODE_LIMIT);
        assert_eq!(
            b.graph.local_shape().nodes,
            0,
            "row and slot storage follow BOTH credits"
        );
        assert!(b.roots.is_empty());
        assert_eq!(b.roots.capacity(), 0);
        assert!(b.values.is_empty());
        assert!(b.graph.charge_bytes(0).is_err());
        if allowance == map_bytes {
            assert_eq!(
                b.graph.charged_bytes(),
                BYTE_LIMIT,
                "map fits; root credit refuses before row allocation"
            );
        }
    }
}
