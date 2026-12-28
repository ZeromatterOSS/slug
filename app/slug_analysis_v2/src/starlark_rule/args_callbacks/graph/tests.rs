use starlark::environment::GlobalsBuilder;
use starlark::environment::LibraryExtension;
use starlark::eval::Evaluator;
use starlark::syntax::AstModule;
use starlark::syntax::Dialect;
use starlark::values::ValueLike;

use super::*;

fn globals() -> starlark::environment::Globals {
    let mut globals = GlobalsBuilder::new();
    slug_starlark_v2::populate_universe(&mut globals);
    LibraryExtension::StructType.add(&mut globals);
    globals.build()
}
#[test]
fn actual_native_wrapper_rows_preserve_parameter_layout_and_reject_unknown_def_source() {
    let module = Module::new();
    let globals = globals();
    let actual = globals
        .iter()
        .find(|(name, _)| *name == "list")
        .unwrap()
        .1
        .to_value();
    let native = inspect_native_function(actual).unwrap();
    let mut lowerer = AnalysisValueLowerer::default();
    let mut builder = PublicationBuilder::new(&module);
    let root = builder.add_callable(actual, &mut lowerer).unwrap();
    let (graph, _) = builder.finish();
    let PublishedNode::Intrinsic(row) = graph.node(root).unwrap() else {
        panic!("actual native callable must retain an intrinsic row")
    };
    assert_eq!(row.parameters.len(), native.parameter_count());
    assert_eq!(row.api.canonical(), "starlark.universe.list");
    let ast = AstModule::parse(
        "unowned.bzl",
        "def independent(x):\n    return x\n".into(),
        &Dialect::Standard,
    )
    .unwrap();
    Evaluator::new(&module).eval_module(ast, &globals).unwrap();
    let mut builder = PublicationBuilder::new(&module);
    assert!(
        builder
            .add_callable(module.get("independent").unwrap(), &mut lowerer)
            .unwrap_err()
            .contains("source metadata")
    );
}
#[test]
fn module_slot_audit_reaches_private_values_and_refuses_unknown_capabilities() {
    let module = Module::new();
    module.set("_private", module.heap().alloc("safe"));
    let mut lowerer = AnalysisValueLowerer::default();
    let mut builder = PublicationBuilder::new(&module);
    builder.audit_module(&mut lowerer).unwrap();
    let _ = builder.finish();
    let bad = Module::new();
    // An opaque native object is not admitted by an arbitrary representation.
    bad.set("_private", bad.heap().alloc_simple(UnknownCapability));
    let mut builder = PublicationBuilder::new(&bad);
    assert!(
        builder
            .audit_module(&mut AnalysisValueLowerer::default())
            .unwrap_err()
            .contains("unsupported value/capability")
    );
    let mut calls = 0;
    bad.visit_assigned_values(&mut |_| {
        calls += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(calls, 1);
}

#[derive(
    Debug,
    allocative::Allocative,
    starlark::any::ProvidesStaticType,
    starlark::values::NoSerialize
)]
struct UnknownCapability;
impl std::fmt::Display for UnknownCapability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<opaque capability>")
    }
}
starlark::starlark_simple_value!(UnknownCapability);
#[starlark::values::starlark_value(type = "test_unknown_capability")]
impl<'v> starlark::values::StarlarkValue<'v> for UnknownCapability {}

#[test]
fn native_inputs_preserve_aliases_and_admit_actual_callable_descriptors() {
    let module = Module::new();
    let actual = module
        .heap()
        .alloc(starlark::values::list::AllocList(["item"]));
    let mut lowerer = AnalysisValueLowerer::default();
    let mut publisher = super::super::Publisher::new(&module);
    let a = publisher.capture(actual, &mut lowerer).unwrap();
    let b = publisher.capture(actual, &mut lowerer).unwrap();
    assert_eq!(a, b);
    let globals = globals();
    let function = globals
        .iter()
        .find(|(name, _)| *name == "str")
        .unwrap()
        .1
        .to_value();
    let callable = publisher.capture(function, &mut lowerer).unwrap();
    let builder = publisher.seal(&mut lowerer).unwrap();
    drop(lowerer);
    let module = module.freeze().unwrap();
    let frozen =
        super::super::FrozenPublisher::from_draft(builder, module.owned_extra_value().unwrap())
            .unwrap();
    let a = frozen.value(a).unwrap();
    let b = frozen.value(b).unwrap();
    assert!(a.shares_storage_with(&b));
    let slug_build_api_v2::AnalysisValueKind::List(items) = a.kind() else {
        panic!("list input")
    };
    assert_eq!(items[0].as_str(), Some("item"));
    assert!(
        frozen
            .value(callable)
            .unwrap_err()
            .contains("native API descriptors")
    );
}

#[test]
fn restored_depset_member_import_preserves_a_child_also_captured_locally() {
    use slug_build_api_v2::AnalysisDepsetOccurrence;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::ProviderId;
    use slug_loading_v2::provider::StarlarkDepsetSuccessorGen;
    use slug_loading_v2::provider::alloc_starlark_depset_parts;
    use slug_loading_v2::provider::alloc_starlark_user_provider;
    use starlark::values::tuple::AllocTuple;

    use crate::analysis_value::AnalysisValueMaterializer;

    let source = Module::new();
    let item = source.frozen_heap().alloc(AllocTuple(["payload"]));
    let child = alloc_starlark_user_provider(
        source.frozen_heap(),
        ProviderId::new("@@//:providers.bzl", "ChildInfo").unwrap(),
        true,
        [("item".into(), item)],
    );
    let mut lowerer = AnalysisValueLowerer::default();
    let mut publisher = super::super::Publisher::new(&source);
    let id = publisher.capture(child.to_value(), &mut lowerer).unwrap();
    let draft = publisher.seal(&mut lowerer).unwrap();
    drop(lowerer);
    let source = source.freeze().unwrap();
    let sealed =
        super::super::FrozenPublisher::from_draft(draft, source.owned_extra_value().unwrap())
            .unwrap();
    let child = sealed.value(id).unwrap();

    let capture = |reuse: bool, split: bool| {
        let consumer = Module::new();
        let heap = consumer.frozen_heap();
        let mut materializer = AnalysisValueMaterializer::new(heap);
        if reuse {
            materializer.track_capture_origins();
        }
        let restored = materializer.value(&child).unwrap();
        let mut visible_item = None;
        visit_provider_fields(restored.to_value(), &mut |name, value| {
            if name == "item" {
                visible_item = value.unpack_frozen();
            }
            Ok(())
        })
        .unwrap();
        let alias = if split {
            heap.alloc(AllocTuple(["payload"]))
        } else {
            visible_item.unwrap()
        };
        let member = alloc_starlark_user_provider(
            heap,
            ProviderId::new("@@//:providers.bzl", "MemberInfo").unwrap(),
            true,
            [("dependency".into(), restored)],
        );
        let members = alloc_starlark_depset_parts(
            heap,
            DepsetOrder::Default,
            Some("struct".into()),
            AnalysisDepsetOccurrence::new(),
            None,
            1,
            vec![StarlarkDepsetSuccessorGen::Direct(member)],
        );
        let outer = alloc_starlark_user_provider(
            heap,
            ProviderId::new("@@//:providers.bzl", "OuterInfo").unwrap(),
            true,
            [("alias".into(), alias), ("members".into(), members)],
        );
        let mut lowerer = AnalysisValueLowerer::default();
        let mut publisher = super::super::Publisher::new(&consumer);
        publisher
            .attach_capture_origins(materializer.into_capture_origins())
            .unwrap();
        let root = publisher.capture(outer.to_value(), &mut lowerer).unwrap();
        let draft = publisher.seal(&mut lowerer).unwrap();
        drop(lowerer);
        let consumer = consumer.freeze().unwrap();
        let sealed =
            super::super::FrozenPublisher::from_draft(draft, consumer.owned_extra_value().unwrap())
                .unwrap();
        assert_eq!(sealed.aggregate().imports().len(), usize::from(reuse));
        sealed.value(root).unwrap()
    };
    assert!(capture(true, false).publication_eq(&capture(false, false)));
    assert!(!capture(true, false).publication_eq(&capture(false, true)));
}

#[test]
fn regional_empty_list_anchors_preserve_exact_frozen_occurrences() {
    use slug_build_api_v2::published_value::PublishedValueRef;
    use slug_build_api_v2::published_value::SealedOccurrenceResolver;
    use starlark::values::FrozenValue;
    use starlark::values::list::AllocImmutableList;
    use starlark::values::list::AllocList;
    use starlark::values::tuple::AllocTuple;

    let singleton = FrozenValue::new_empty_list();
    let capture = || {
        let module = Module::new();
        let heap = module.heap();
        let mutable = heap.alloc(AllocList::EMPTY);
        let independent = module
            .frozen_heap()
            .alloc(AllocImmutableList(Vec::<FrozenValue>::new()));
        assert!(mutable.unpack_frozen().is_none());
        let tuple = heap.alloc(AllocTuple([
            singleton.to_value(),
            mutable,
            independent.to_value(),
            heap.alloc(AllocList([true])),
        ]));

        let mut lowerer = AnalysisValueLowerer::default();
        let mut publisher = super::super::Publisher::new(&module);
        publisher.track_retention_regions().unwrap();
        let id = publisher.capture_provider(tuple, &mut lowerer, 0).unwrap();
        let draft = publisher.seal_regions(&mut lowerer, &[&[id]]).unwrap();
        drop(lowerer);
        let module = module.freeze().unwrap();
        let frozen =
            super::super::FrozenPublisher::from_draft(draft, module.owned_extra_value().unwrap())
                .unwrap();
        let tuple = frozen.published(id).unwrap();
        let PublishedNode::Tuple(range) = tuple.node() else {
            panic!("expected tuple carrier");
        };
        let arena = tuple.arena();
        let children = arena.edges(*range).unwrap();
        [0, 1, 2, 3].map(|index| {
            let child = arena.resolve(children.get(index).unwrap()).unwrap();
            assert!(matches!(child.node(), PublishedNode::List(_)));
            assert_eq!(arena.identity(), child.arena().identity());
            child
        })
    };

    let [frozen, mutable, independent, nonempty] = capture();
    let [second, _, _, _] = capture();
    let anchor = |value: &PublishedValueRef| {
        value
            .arena()
            .originals()
            .anchored_occurrence(value.original_slot().unwrap())
    };
    assert_eq!(anchor(&frozen), Some(singleton.occurrence_key()));
    assert_eq!(anchor(&mutable), anchor(&frozen));
    assert_eq!(anchor(&second), anchor(&frozen));
    assert_ne!(anchor(&independent).unwrap(), singleton.occurrence_key());
    assert_eq!(anchor(&nonempty), None);

    let mut resolver = SealedOccurrenceResolver::new(4, 128, 16 << 10).unwrap();
    let ordinal = resolver.identify(&frozen).unwrap().unwrap();
    let checkpoint = resolver.ordinal_checkpoint();
    let work = resolver.remaining_work();
    for value in [&mutable, &second] {
        assert_eq!(resolver.existing_resolved_ordinal(value), Some(ordinal));
    }
    assert_eq!(resolver.existing_resolved_ordinal(&independent), None);
    assert_eq!(resolver.ordinal_checkpoint(), checkpoint);
    assert_eq!(resolver.remaining_work(), work);
    assert_ne!(resolver.identify(&independent).unwrap(), Some(ordinal));
}

#[test]
fn direct_file_occurrence_probe_distinguishes_equal_independent_files() {
    use slug_build_api_v2::AnalysisDepsetOccurrence;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::ProviderId;
    use slug_identity_v2::CanonicalLabel;
    use slug_loading_v2::provider::StarlarkDepsetSuccessorGen;
    use slug_loading_v2::provider::alloc_starlark_depset_parts;
    use slug_loading_v2::provider::alloc_starlark_user_provider;

    let module = Module::new();
    let heap = module.frozen_heap();
    let file = || {
        heap.alloc(AnalysisArtifactValue::new(AnalysisArtifact::Source(
            CanonicalLabel::parse("@@//pkg:same").unwrap(),
        )))
    };
    let first = file();
    let second = file();
    assert_ne!(first.occurrence_key(), second.occurrence_key());
    let files = alloc_starlark_depset_parts(
        heap,
        DepsetOrder::Default,
        Some("File".into()),
        AnalysisDepsetOccurrence::new(),
        None,
        1,
        [first, first, second]
            .into_iter()
            .map(StarlarkDepsetSuccessorGen::Direct)
            .collect(),
    );
    let provider = alloc_starlark_user_provider(
        heap,
        ProviderId::new("@@//:providers.bzl", "RustLike").unwrap(),
        true,
        [("compile_data".into(), files)],
    );
    let mut lowerer = AnalysisValueLowerer::default();
    let mut publisher = super::super::Publisher::new(&module);
    publisher.track_retention_regions().unwrap();
    let id = publisher
        .capture_provider(provider.to_value(), &mut lowerer, 0)
        .unwrap();
    let draft = publisher.seal_regions(&mut lowerer, &[&[id]]).unwrap();
    drop(lowerer);
    let module = module.freeze().unwrap();
    let frozen =
        super::super::FrozenPublisher::from_draft(draft, module.owned_extra_value().unwrap())
            .unwrap();
    let provider = frozen.published(id).unwrap();
    let PublishedNode::Provider(row) = provider.node() else {
        panic!("expected provider")
    };
    let arena = provider.arena();
    let files = arena
        .resolve(arena.edges(row.values).unwrap().get(0).unwrap())
        .unwrap();
    let probe = crate::analysis_value::published::receipt_direct_file_occurrences(
        &provider,
        "compile_data",
        &files,
    )
    .unwrap()
    .unwrap();
    assert_eq!(probe.route, 2);
    assert_eq!(probe.count, 3);
    assert_eq!(probe.frozen_keys().len(), 4);
    let keys = probe.frozen_keys();
    assert!(keys[1] == keys[2] && keys[2] != keys[3]);
    let PublishedNode::Depset(set) = files.node() else {
        panic!("expected File depset");
    };
    let file_arena = files.arena();
    let inputs = file_arena.depset_inputs(set).unwrap();
    let expected = [(first, [0, 0, 0]), (first, [0, 0, 0]), (second, [0, 2, 2])];
    for ((slot, input), (actual, partition)) in
        probe.slots[..3].iter().zip(inputs.iter()).zip(expected)
    {
        let descriptor = file_arena.resolve(input.edge()).unwrap();
        let anchored = descriptor
            .arena()
            .originals()
            .anchored_occurrence(descriptor.original_slot().unwrap());
        if let Some(key) = anchored {
            assert_eq!(key, actual.occurrence_key());
        }
        assert_eq!(slot[..3], partition);
        assert_eq!(slot[3], u8::from(anchored.is_some()));
    }
    assert!(
        crate::analysis_value::published::receipt_direct_file_occurrences(
            &provider,
            "compile_data",
            &provider
        )
        .is_err()
    );
}

#[test]
fn regional_source_members_keep_exact_frozen_anchors() {
    use slug_build_api_v2::AnalysisDepsetOccurrence;
    use slug_build_api_v2::AnalysisTargetIdentity;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::ConfiguredTargetValue;
    use slug_build_api_v2::DefaultInfo;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::ProviderCollection;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::ProviderValue;
    use slug_build_api_v2::published_value::SealedOccurrenceResolver;
    use slug_identity_v2::CanonicalLabel;
    use slug_loading_v2::provider::StarlarkDepsetSuccessorGen;
    use slug_loading_v2::provider::alloc_starlark_depset_parts;
    use slug_loading_v2::provider::alloc_starlark_user_provider;
    use starlark::values::tuple::AllocTuple;

    use crate::analysis_value::AnalysisValueMaterializer;

    let capture = |regional| {
        let module = Module::new();
        let heap = module.frozen_heap();
        let label = CanonicalLabel::parse("@@//pkg:source").unwrap();
        let default = DefaultInfo::from_source_file_target(label.clone(), None);
        let source = ConfiguredTargetValue::new(
            AnalysisTargetIdentity::null(label),
            ProviderCollection::from_values(vec![ProviderValue::DefaultInfo(default)], false)
                .unwrap(),
        );
        let mut materializer = AnalysisValueMaterializer::new(heap);
        let first = AnalysisValue::configured_target(source.clone());
        let independent = AnalysisValue::configured_target(source);
        let first = materializer.value(&first).unwrap();
        let independent = materializer.value(&independent).unwrap();
        assert!(!first.to_value().ptr_eq(independent.to_value()));
        drop(materializer);
        let targets = |target| {
            alloc_starlark_depset_parts(
                heap,
                DepsetOrder::Default,
                Some("Target".into()),
                AnalysisDepsetOccurrence::new(),
                None,
                1,
                vec![StarlarkDepsetSuccessorGen::Direct(target)],
            )
        };
        let unrelated = heap.alloc(AllocTuple(
            (0..32)
                .map(|i| heap.alloc(AllocTuple([i])))
                .collect::<Vec<_>>(),
        ));
        let outer = alloc_starlark_user_provider(
            heap,
            ProviderId::new("@@//:providers.bzl", "Sources").unwrap(),
            true,
            [
                ("decoy".into(), unrelated),
                ("first".into(), targets(first)),
                ("second".into(), targets(first)),
                ("third".into(), targets(independent)),
            ],
        );
        let mut lowerer = AnalysisValueLowerer::default();
        let mut publisher = super::super::Publisher::new(&module);
        if regional {
            publisher.track_retention_regions().unwrap();
        }
        let id = publisher
            .capture_provider(outer.to_value(), &mut lowerer, 0)
            .unwrap();
        let draft = if regional {
            publisher.seal_regions(&mut lowerer, &[&[id]]).unwrap()
        } else {
            publisher.seal(&mut lowerer).unwrap()
        };
        drop(lowerer);
        let module = module.freeze().unwrap();
        let frozen =
            super::super::FrozenPublisher::from_draft(draft, module.owned_extra_value().unwrap())
                .unwrap();
        let provider = frozen.published(id).unwrap();
        let PublishedNode::Provider(row) = provider.node() else {
            panic!("source fixture provider");
        };
        ["first", "second", "third"].map(|name| {
            let arena = provider.arena();
            let edge = arena
                .edges(row.values)
                .unwrap()
                .get(row.names.field_index(name).unwrap())
                .unwrap();
            let depset = arena.resolve(edge).unwrap();
            let PublishedNode::Depset(row) = depset.node() else {
                panic!("source fixture depset");
            };
            let input = depset
                .arena()
                .depset_inputs(row)
                .unwrap()
                .iter()
                .next()
                .unwrap();
            assert!(!input.is_transitive());
            let member = depset.arena().resolve(input.edge()).unwrap();
            assert!(matches!(member.node(), PublishedNode::FileTarget(target)
                if target.compact_source_files().is_some()));
            [depset, member]
        })
    };

    let anchored = |value: &slug_build_api_v2::published_value::PublishedValueRef| {
        value
            .arena()
            .originals()
            .anchored_occurrence(value.original_slot().unwrap())
    };
    let dense = capture(false);
    assert!(
        dense
            .iter()
            .flatten()
            .all(|value| anchored(value).is_none())
    );
    let regional = capture(true);
    assert!(
        regional
            .iter()
            .flatten()
            .all(|value| anchored(value).is_some())
    );
    let mut resolver = SealedOccurrenceResolver::new(8, 6, 16 << 10).unwrap();
    let [a, b, c] =
        regional.map(|pair| pair.map(|value| resolver.identify(&value).unwrap().unwrap()));
    assert_ne!(a[0], b[0]);
    assert_ne!(b[0], c[0]);
    assert_eq!(a[1], b[1]);
    assert_ne!(a[1], c[1]);
    assert_eq!(resolver.remaining_work(), 0);
}

#[tokio::test]
async fn restored_provider_depset_is_reused_as_a_transitive_successor() {
    for (expression, element_type) in [("'source'", "string"), ("Leaf(value='source')", "struct")] {
        check_restored_provider_depset(expression, element_type).await;
    }
}

async fn check_restored_provider_depset(expression: &str, element_type: &str) {
    use slug_build_api_v2::AnalysisDepsetOccurrence;
    use slug_build_api_v2::DepsetOrder;
    use slug_loading_v2::provider::StarlarkDepsetSuccessorGen;
    use slug_loading_v2::provider::alloc_starlark_depset_parts;

    use crate::analysis_value::AnalysisValueMaterializer;

    let loaded = support::LoadedSource::new(&format!(
        "Leaf = provider(fields=['value'])\nP = provider(fields=['sources'])\ndef entry(ctx):\n    return P(sources=depset([{expression}]))\n"
    ))
    .await;
    let source = Module::new();
    let original = loaded.invoke(&source, Value::new_none());
    let mut publisher = super::super::Publisher::new(&source);
    let mut lowerer = AnalysisValueLowerer::default();
    let root = publisher.capture(original, &mut lowerer).unwrap();
    let draft = publisher.seal(&mut lowerer).unwrap();
    drop(lowerer);
    let source = source.freeze().unwrap();
    let sealed =
        super::super::FrozenPublisher::from_draft(draft, source.owned_extra_value().unwrap())
            .unwrap();
    let original = sealed.value(root).unwrap();
    let prior = sealed.published(root).unwrap();
    let PublishedNode::Provider(provider) = prior.node() else {
        panic!("expected the published provider");
    };
    let prior_sources = prior
        .arena()
        .resolve(
            prior
                .arena()
                .edges(provider.values)
                .unwrap()
                .get(0)
                .unwrap(),
        )
        .unwrap();

    let independent = Module::new();
    independent.set("other", loaded.invoke(&independent, Value::new_none()));
    let independent = independent.freeze().unwrap().get("other").unwrap();

    let publish = |reuse: bool, separate: bool| {
        let consumer = Module::new();
        let heap = consumer.frozen_heap();
        let mut materializer = AnalysisValueMaterializer::new(heap);
        if reuse {
            materializer.track_capture_origins();
        }
        let restored = materializer.value(&original).unwrap();
        let selected = if separate {
            independent.owned_value(heap)
        } else {
            restored.to_value()
        };
        let mut sources = None;
        visit_provider_fields(selected, &mut |name, child| {
            assert_eq!(name, "sources");
            sources = child.unpack_frozen();
            Ok(())
        })
        .unwrap();
        let sources = sources.unwrap();
        let depset = alloc_starlark_depset_parts(
            heap,
            DepsetOrder::Default,
            Some(element_type.into()),
            AnalysisDepsetOccurrence::new(),
            None,
            2,
            vec![StarlarkDepsetSuccessorGen::Transitive(sources)],
        );
        let mut origins = materializer.into_capture_origins();
        let should_import = reuse && !separate;
        let captured = origins.get(sources.to_value());
        assert_eq!(captured.is_some(), should_import);
        if let Some(captured) = captured {
            let mut probe = PublishedValueArenaBuilder::new();
            probe.track_retention_regions().unwrap();
            let edge = origins.import_edge(captured, &mut probe).unwrap();
            let before = probe.charged_visits();
            assert_eq!(origins.import_edge(captured, &mut probe).unwrap(), edge);
            assert_eq!(probe.charged_visits(), before);
        }
        let mut publisher = super::super::Publisher::new(&consumer);
        publisher.attach_capture_origins(origins).unwrap();
        let mut lowerer = AnalysisValueLowerer::default();
        let row = publisher.capture(depset.to_value(), &mut lowerer).unwrap();
        if should_import {
            let host_left = std::mem::replace(&mut publisher.graph.remaining, 0);
            let native_before = publisher.graph.producer_visits();
            let edge = publisher
                .graph
                .reuse_captured_value(sources.to_value(), 1, false)
                .unwrap();
            assert!(matches!(edge, Some(PublishedEdge::Imported { .. })));
            assert_eq!(publisher.graph.remaining, 0);
            assert_eq!(publisher.graph.producer_visits() - native_before, 1);
            publisher.graph.remaining = host_left;
        }
        let draft = publisher.seal(&mut lowerer).unwrap();
        drop(lowerer);
        let consumer = consumer.freeze().unwrap();
        let frozen =
            super::super::FrozenPublisher::from_draft(draft, consumer.owned_extra_value().unwrap())
                .unwrap();
        let value = frozen.published(row).unwrap();
        let PublishedNode::Depset(depset) = value.node() else {
            panic!("expected typed depset");
        };
        let inputs = value.arena().depset_inputs(depset).unwrap();
        let successor = inputs.get(0).unwrap();
        assert!(successor.is_transitive());
        assert_eq!(
            matches!(successor.edge(), PublishedEdge::Imported { .. }),
            should_import
        );
        let child = value.arena().resolve(successor.edge()).unwrap();
        assert_eq!(child.same_original(&prior_sources), should_import);
        if separate && element_type == "struct" {
            let PublishedNode::Depset(depset) = child.node() else {
                panic!("expected the locally captured depset");
            };
            let inputs = child.arena().depset_inputs(depset).unwrap();
            let direct = inputs.get(0).unwrap();
            assert!(!direct.is_transitive());
            assert!(matches!(direct.edge(), PublishedEdge::Local(_)));
            let leaf = child.arena().resolve(direct.edge()).unwrap();
            assert!(matches!(leaf.node(), PublishedNode::Provider(_)));
        }
        frozen.value(row).unwrap()
    };
    let exact = publish(true, false);
    assert!(exact.publication_eq(&publish(false, false)));
    assert!(exact.publication_eq(&publish(true, true)));
}

#[test]
fn a_file_depset_borrows_complete_source_shards_with_exact_occurrences() {
    use slug_build_api_v2::AnalysisArtifact;
    use slug_build_api_v2::AnalysisDepsetOccurrence;
    use slug_build_api_v2::DepsetOrder;
    use slug_identity_v2::CanonicalLabel;
    use slug_loading_v2::provider::StarlarkDepset;
    use slug_loading_v2::provider::StarlarkDepsetSuccessorGen as Successor;
    use slug_loading_v2::provider::alloc_starlark_depset_parts;
    use slug_loading_v2::subrule_invocation::AnalysisArtifactValue;
    use starlark::values::FrozenValue;

    use crate::analysis_value::AnalysisValueMaterializer;
    use crate::analysis_value::published::original_roots::OriginalReplay;

    let alloc_depset = |module: &Module, files: &[FrozenValue], prefix: Option<FrozenValue>| {
        alloc_starlark_depset_parts(
            module.frozen_heap(),
            DepsetOrder::Default,
            Some("File".into()),
            AnalysisDepsetOccurrence::new(),
            None,
            if prefix.is_some() { 2 } else { 1 },
            prefix
                .into_iter()
                .map(Successor::Transitive)
                .chain(files.iter().copied().map(Successor::Direct))
                .collect(),
        )
    };
    let source = Module::new();
    let files = ["@@//pkg:first", "@@//pkg:second"].map(|label| {
        source
            .frozen_heap()
            .alloc(AnalysisArtifactValue::new(AnalysisArtifact::Source(
                CanonicalLabel::parse(label).unwrap(),
            )))
    });
    let mut lowerer = AnalysisValueLowerer::default();
    let mut publisher = super::super::Publisher::new(&source);
    publisher.track_retention_regions().unwrap();
    let id = publisher
        .capture(alloc_depset(&source, &files, None).to_value(), &mut lowerer)
        .unwrap();
    let draft = publisher.seal_regions(&mut lowerer, &[&[id]]).unwrap();
    drop(lowerer);
    let source = source.freeze().unwrap();
    let sealed =
        super::super::FrozenPublisher::from_draft(draft, source.owned_extra_value().unwrap())
            .unwrap();
    let source_root = sealed.published(id).unwrap();
    let [source_shard] = source_root.arena().imports() else {
        panic!("the File rows belong to their own region");
    };
    assert_eq!(source_shard.local_nodes().len(), 2);
    assert_eq!(
        source_shard.file_rows(),
        slug_build_api_v2::published_value::ArenaFileRows::SourceArtifactsOnly,
    );
    assert!(source_shard.imports().is_empty());
    let original = sealed.value(id).unwrap();
    // Exercise the same retained operand after a real regional freeze. Native
    // and sealed edges both still refer to the checked Source Files.
    {
        use slug_build_api_v2::RetainedArgsInputs;
        use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
        use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
        use slug_build_api_v2::published_value::AuthoredFileDepset;
        use slug_build_api_v2::published_value::closed_original_graph_with_file_depsets;

        let RetainedArgsInputs::PublishedDepset(operand) =
            RetainedArgsInputs::from_projected_depset(original.clone()).unwrap()
        else {
            panic!("the captured File depset lost its sealed original");
        };
        assert!(operand.original().same_original(&source_root));
        let expected = ["@@//pkg:first", "@@//pkg:second"]
            .map(|label| AnalysisArtifact::Source(CanonicalLabel::parse(label).unwrap()));
        let mut seen = [false; 2];
        closed_original_graph_with_file_depsets(
            &[],
            &[AuthoredFileDepset::Published(&operand)],
            |actual, budget| {
                budget.charge(expected.len(), 0)?;
                let index = expected
                    .iter()
                    .position(|artifact| actual == artifact)
                    .ok_or(WitnessError::Unsupported)?;
                seen[index] = true;
                Ok(())
            },
            &mut WitnessBudget::new(4096, 64 << 10),
            64,
            64,
            32 << 10,
            |_, _| Err(WitnessError::Unsupported),
            |_, _| Err(WitnessError::Unsupported),
        )
        .unwrap();
        assert_eq!(seen, [true, true]);
    }
    let mut complete_shard_work = None;

    for (all_files, same_occurrence, repeated, transitive_prefix) in [
        (true, true, false, false),
        (false, true, false, false),
        (true, false, false, false),
        (true, true, true, false),
        (false, true, true, false),
        (false, true, false, true),
    ] {
        let consumer = Module::new();
        let mut materializer = AnalysisValueMaterializer::new(consumer.frozen_heap());
        materializer.track_capture_origins();
        let restored = materializer.value(&original).unwrap();
        let view = StarlarkDepset::borrow_from_value(restored.to_value()).unwrap();
        let [first, second] = [0, 1].map(|index| match view.successor(index).unwrap() {
            Successor::Direct(value) => value.unpack_frozen().unwrap(),
            _ => panic!("expected original File"),
        });
        let first = if same_occurrence {
            first
        } else {
            let file = AnalysisArtifactValue::from_starlark(first.to_value()).unwrap();
            consumer
                .frozen_heap()
                .alloc(AnalysisArtifactValue::from_analysis_value(file.analysis_value()).unwrap())
        };
        let mut requested = vec![first];
        if repeated {
            requested.push(first);
        }
        if all_files {
            requested.push(second);
        }
        let prefix =
            transitive_prefix.then(|| {
                let file = consumer.frozen_heap().alloc(AnalysisArtifactValue::new(
                    AnalysisArtifact::Source(CanonicalLabel::parse("@@//pkg:prefix").unwrap()),
                ));
                alloc_depset(&consumer, &[file], None)
            });
        let mut publisher = super::super::Publisher::new(&consumer);
        publisher
            .attach_capture_origins(materializer.into_capture_origins())
            .unwrap();
        let mut lowerer = AnalysisValueLowerer::default();
        let remaining = publisher.graph.remaining;
        let graph_before = publisher.graph.graph.charged_visits();
        let id = publisher
            .capture(
                alloc_depset(&consumer, &requested, prefix).to_value(),
                &mut lowerer,
            )
            .unwrap();
        if all_files && same_occurrence {
            // Frame entry, frame completion and shard binding, plus one
            // examination for each original successor.
            assert_eq!(remaining - publisher.graph.remaining, 3 + requested.len());
            let graph_work = publisher.graph.graph.charged_visits() - graph_before;
            if let Some(previous) = complete_shard_work {
                assert_eq!(graph_work, previous, "another File uses the admitted shard");
            }
            complete_shard_work = Some(graph_work);
        }
        let draft = publisher.seal(&mut lowerer).unwrap();
        drop(lowerer);
        let consumer = consumer.freeze().unwrap();
        let sealed =
            super::super::FrozenPublisher::from_draft(draft, consumer.owned_extra_value().unwrap())
                .unwrap();
        let root = sealed.published(id).unwrap();
        let PublishedNode::Depset(row) = root.node() else {
            panic!("expected typed depset");
        };
        let inputs = root.arena().depset_inputs(row).unwrap();
        assert_eq!(
            inputs.len(),
            requested.len() + usize::from(prefix.is_some())
        );
        assert_eq!(
            root.arena().imports().len(),
            usize::from(all_files && same_occurrence)
        );
        let expected = prefix
            .into_iter()
            .map(|value| (true, value))
            .chain(requested.into_iter().map(|value| (false, value)));
        for (input, (transitive, expected)) in inputs.iter().zip(expected) {
            assert_eq!(input.is_transitive(), transitive);
            let actual = root.arena().resolve(input.edge()).unwrap();
            if all_files && same_occurrence {
                assert_eq!(actual.arena().identity(), source_shard.identity());
            }
            let actual = OriginalReplay::default()
                .owned_root(&actual, |_, _| Ok(()))
                .unwrap();
            assert!(actual.value().ptr_eq(expected.to_value()));
        }
    }
}

#[tokio::test]
async fn packed_original_roots_replay_exact_provider_and_sequence_occurrences() {
    use slug_build_api_v2::published_value::PublishedOriginalBinding;

    use crate::analysis_value::published::original_roots::OriginalReplay;

    let loaded = support::LoadedSource::new(concat!(
        "P = provider(fields=['right', 'left'])\n",
        "def entry(ctx):\n",
        "    shared = [str(i) for i in range(70)]\n",
        "    return (P(right=(shared, list(shared)), left=shared), 'tail')\n",
    ))
    .await;
    let module = Module::new();
    let roots = loaded.invoke(&module, Value::new_none());
    let provider = TupleRef::from_value(roots).unwrap().content()[0];
    let mut left = None;
    visit_provider_fields(provider, &mut |name, child| {
        if name == "left" {
            left = Some(child);
        }
        Ok(())
    })
    .unwrap();
    let mut lowerer = AnalysisValueLowerer::default();
    let mut publisher = super::super::Publisher::new(&module);
    publisher.track_retention_regions().unwrap();
    let parent = publisher.capture_provider(roots, &mut lowerer, 0).unwrap();
    let shared = publisher
        .capture_provider(left.unwrap(), &mut lowerer, 0)
        .unwrap();
    let last = publisher
        .capture_provider(
            ListRef::from_value(left.unwrap()).unwrap().content()[69],
            &mut lowerer,
            0,
        )
        .unwrap();
    let draft = publisher.seal_regions(&mut lowerer, &[&[parent]]).unwrap();
    drop(lowerer);
    let module = module.freeze().unwrap();
    let frozen =
        super::super::FrozenPublisher::from_draft(draft, module.owned_extra_value().unwrap())
            .unwrap();
    let parent_root = frozen.published(parent).unwrap();
    let shared_root = frozen.published(shared).unwrap();
    let last_root = frozen.published(last).unwrap();
    let arena = parent_root.arena();
    assert_eq!(arena.identity(), shared_root.arena().identity());
    assert_eq!(arena.identity(), last_root.arena().identity());
    assert!(arena.originals().root_count() > 64);
    assert!(arena.originals().retained_root_records() < 8);
    assert!(shared_root.node_id().index() < last_root.node_id().index());
    drop(loaded);
    drop(module);

    let mut replay = OriginalReplay::default();
    let parent = replay
        .owned_root(&parent_root, |_, _| unreachable!())
        .unwrap();
    let fields = TupleRef::from_value(parent.value()).unwrap().content()[0];
    let (mut expected, mut equal_but_distinct) = (None, None);
    visit_provider_fields(fields, &mut |name, value| {
        if name == "left" {
            expected = Some(value);
        }
        if name == "right" {
            equal_but_distinct = Some(TupleRef::from_value(value).unwrap().content()[1]);
        }
        Ok(())
    })
    .unwrap();
    let (mut initial_work, mut initial_bytes) = (0, 0);
    let shared = replay
        .owned_root(&shared_root, |work, bytes| {
            initial_work += work;
            initial_bytes += bytes;
            Ok(())
        })
        .unwrap();
    assert!(initial_work > 0);
    assert!(initial_bytes > 0);
    assert!(shared.value().ptr_eq(expected.unwrap()));
    assert!(!shared.value().ptr_eq(equal_but_distinct.unwrap()));
    let mut extension_work = 0;
    let last = replay
        .owned_root(&last_root, |work, bytes| {
            assert_eq!(bytes, 0);
            extension_work += work;
            Ok(())
        })
        .unwrap();
    assert!(extension_work > 0);
    let repeated = replay
        .owned_root(&shared_root, |_, _| unreachable!())
        .unwrap();
    assert!(repeated.value().ptr_eq(shared.value()));
    drop((frozen, parent_root, shared_root, last_root));
    drop((parent, shared, replay));
    assert!(
        last.value()
            .ptr_eq(ListRef::from_value(repeated.value()).unwrap().content()[69])
    );
    drop(repeated);
    assert_eq!(last.value().unpack_str(), Some("69"));
}

#[tokio::test]
async fn exact_shared_provider_subset_replays_field_slots_without_name_work() {
    use std::num::NonZeroU64;

    use slug_build_api_v2::published_value::PublishedProviderNames;
    use slug_loading_v2::provider::provider_instance_header;

    use crate::analysis_value::published::original_roots::OriginalReplay;
    use crate::analysis_value::published::original_roots::visit_children;

    let loaded = support::LoadedSource::new(concat!(
        "P = provider(fields=['a', 'b', 'c', 'd'])\n",
        "def entry(ctx):\n",
        "    return P(d=40, b=20)\n",
    ))
    .await;
    let module = Module::new();
    let value = loaded.invoke(&module, Value::new_none());
    let mut lowerer = AnalysisValueLowerer::default();
    let mut publisher = super::super::Publisher::new(&module);
    publisher.track_retention_regions().unwrap();
    let id = publisher.capture_provider(value, &mut lowerer, 0).unwrap();
    let draft = publisher.seal_regions(&mut lowerer, &[&[id]]).unwrap();
    drop(lowerer);
    let module = module.freeze().unwrap();
    let published =
        super::super::FrozenPublisher::from_draft(draft, module.owned_extra_value().unwrap())
            .unwrap();
    let root = published.published(id).unwrap();
    let original = OriginalReplay::default()
        .owned_root(&root, |_, _| unreachable!())
        .unwrap();
    let (schema, mask) = provider_instance_header(original.value())
        .unwrap()
        .field_selection
        .unwrap();
    let PublishedNode::Provider(row) = root.node() else {
        panic!("expected schemaful user provider");
    };
    assert_eq!(mask.get(), 0b1010);

    let replay = |row| {
        let mut work = 0;
        let mut result = Vec::new();
        visit_children(
            root.arena(),
            &PublishedNode::Provider(row),
            original.value(),
            &mut |visits, _| {
                work += visits;
                Ok(())
            },
            |edge, value, _| {
                result.push((edge, value.unpack_i32().unwrap()));
                Ok(())
            },
        )?;
        Ok::<_, crate::analysis_value::published::original_roots::ReplayError>((work, result))
    };
    let (indexed_work, indexed) = replay(row.clone()).unwrap();
    let mut copied = row.clone();
    copied.names =
        std::sync::Arc::<[_]>::from(row.names.iter().cloned().collect::<Vec<_>>()).into();
    let (lookup_work, ordinary) = replay(copied).unwrap();
    let edges = root.arena().edges(row.values).unwrap();
    assert_eq!(
        indexed,
        [(edges.get(1).unwrap(), 40), (edges.get(0).unwrap(), 20)]
    );
    assert_eq!(indexed, ordinary);
    assert_eq!((indexed_work, lookup_work), (2, 14));

    let mut wrong_subset = row.clone();
    wrong_subset.names =
        PublishedProviderNames::from_schema(schema.clone(), NonZeroU64::new(0b0101).unwrap())
            .unwrap();
    assert!(matches!(
        replay(wrong_subset),
        Err(crate::analysis_value::published::original_roots::ReplayError::Invalid(_))
    ));
}

#[test]
fn original_roots_follow_ordered_dictionary_set_and_struct_children() {
    use crate::analysis_value::published::original_roots::OriginalReplay;

    for regional in [false, true] {
        let module = Module::new();
        Evaluator::new(&module)
            .eval_module(
                AstModule::parse(
                    "original_containers.bzl",
                    concat!(
                        "shared = ['same text']\n",
                        "other = list(shared)\n",
                        "result = ({'z': shared, 'a': other}, ",
                        "set(['three', 'one', 'two']), struct(z=other, a=shared))\n",
                    )
                    .into(),
                    &Dialect::Standard,
                )
                .unwrap(),
                &globals(),
            )
            .unwrap();
        let value = module.get("result").unwrap();
        let mut lowerer = AnalysisValueLowerer::default();
        let mut publisher = super::super::Publisher::new(&module);
        let (root, draft) = if regional {
            publisher.track_retention_regions().unwrap();
            let root = publisher.capture_provider(value, &mut lowerer, 0).unwrap();
            (
                root,
                publisher.seal_regions(&mut lowerer, &[&[root]]).unwrap(),
            )
        } else {
            let root = publisher.capture(value, &mut lowerer).unwrap();
            (root, publisher.seal(&mut lowerer).unwrap())
        };
        drop(lowerer);
        let module = module.freeze().unwrap();
        let frozen =
            super::super::FrozenPublisher::from_draft(draft, module.owned_extra_value().unwrap())
                .unwrap();
        let root = frozen.published(root).unwrap();
        assert_eq!(root.arena().originals().retained_root_records(), 2);
        drop(frozen);
        drop(module);

        let mut replay = OriginalReplay::default();
        let original = replay.owned_root(&root, |_, _| unreachable!()).unwrap();
        let PublishedNode::Tuple(range) = root.node() else {
            panic!("root tuple")
        };
        let children = TupleRef::from_value(original.value()).unwrap();
        for (edge, &parent) in root
            .arena()
            .edges(*range)
            .unwrap()
            .iter()
            .zip(children.content())
        {
            let container = root.arena().resolve(edge).unwrap();
            let (range, values): (_, Vec<_>) = match container.node() {
                PublishedNode::Dictionary(range) => (
                    *range,
                    DictRef::from_value(parent)
                        .unwrap()
                        .iter()
                        .flat_map(|(key, value)| [key, value])
                        .collect(),
                ),
                PublishedNode::Set(range) => (
                    *range,
                    SetRef::unpack_value_opt(parent).unwrap().iter().collect(),
                ),
                PublishedNode::Struct { values, .. } => (
                    *values,
                    StructRef::from_value(parent)
                        .unwrap()
                        .iter()
                        .map(|(_, value)| value)
                        .collect(),
                ),
                _ => panic!("expected captured container"),
            };
            let edges = container.arena().edges(range).unwrap();
            assert_eq!(edges.len(), values.len());
            for (edge, expected) in edges.iter().zip(values) {
                let child = container.arena().resolve(edge).unwrap();
                let recovered = replay.owned_root(&child, |_, _| Ok(())).unwrap();
                assert!(recovered.value().ptr_eq(expected));
            }
        }
    }
}

#[test]
fn split_originals_promote_only_the_child_with_a_foreign_carrier() {
    use slug_build_api_v2::published_value::PublishedValueError;
    use slug_build_api_v2::published_value::SealedOccurrenceResolver;
    use starlark::values::tuple::AllocTuple;

    use crate::analysis_value::published::original_roots::OriginalReplay;

    let module = Module::new();
    let shared = module
        .frozen_heap()
        .alloc(AllocTuple((1000..1070).collect::<Vec<_>>()));
    let expected_occurrence = shared.occurrence_key();
    let first = module
        .heap()
        .alloc(AllocTuple([shared.to_value(), Value::new_none()]));
    let second = module.heap().alloc(AllocTuple([shared.to_value()]));
    let (draft, first, shared) = {
        let mut publisher = super::super::Publisher::new(&module);
        let mut lowerer = AnalysisValueLowerer::default();
        publisher.track_retention_regions().unwrap();
        let first = publisher.capture_provider(first, &mut lowerer, 0).unwrap();
        let second = publisher.capture_provider(second, &mut lowerer, 1).unwrap();
        let shared = publisher.capture(shared.to_value(), &mut lowerer).unwrap();
        let draft = publisher
            .seal_regions(&mut lowerer, &[&[first], &[second]])
            .unwrap();
        (draft, first, shared)
    };
    let module = module.freeze().unwrap();
    let bound =
        super::super::FrozenPublisher::from_draft(draft, module.owned_extra_value().unwrap())
            .unwrap();
    let first = bound.published(first).unwrap();
    let expected_shared = bound.published(shared).unwrap().identity();
    assert_eq!(first.arena().imports().len(), 1);
    assert_eq!(first.arena().local_nodes().len(), 2);
    drop(bound);
    drop(module);
    let PublishedNode::Tuple(children) = first.node() else {
        panic!("expected first tuple");
    };
    let child = first.arena().edges(*children).unwrap().get(0).unwrap();
    assert!(matches!(child, PublishedEdge::Imported { .. }));
    let shared = first.arena().resolve(child).unwrap();
    assert_eq!(shared.identity(), expected_shared);
    assert_eq!(shared.arena().originals().root_count(), 71);
    assert!(shared.arena().originals().retained_root_records() < 8);

    let mut replay = OriginalReplay::default();
    let original = replay.owned_root(&shared, |_, _| Ok(())).unwrap();
    assert_eq!(
        original.value().unpack_frozen().unwrap().occurrence_key(),
        expected_occurrence
    );
    let PublishedNode::Tuple(children) = shared.node() else {
        panic!("expected shared tuple");
    };
    let last = shared.arena().edges(*children).unwrap().get(69).unwrap();
    let last = shared.arena().resolve(last).unwrap();
    let restored = replay.owned_root(&last, |_, _| Ok(())).unwrap();
    assert!(
        restored
            .value()
            .ptr_eq(TupleRef::from_value(original.value()).unwrap().content()[69])
    );

    let edges = shared.arena().edges(*children).unwrap();
    let early = shared.arena().resolve(edges.get(0).unwrap()).unwrap();
    let binding = shared.arena().originals();
    assert!(matches!(
        binding.occurrence_prefix(first.arena(), &mut |_, _| unreachable!()),
        Err(PublishedValueError::Invalid(
            "receipt original occurrence arena"
        ))
    ));
    let mut cursor = binding
        .occurrence_prefix(shared.arena(), &mut |_, _| Ok(()))
        .unwrap()
        .unwrap();
    assert!(matches!(
        cursor.omitted_occurrence(&first, &mut |_| unreachable!()),
        Err(PublishedValueError::Invalid("original occurrence bindings"))
    ));

    const WORK: usize = 4096;
    let resolver = |work| SealedOccurrenceResolver::new(256, work, 256 << 10).unwrap();
    let mut sparse = resolver(WORK);
    let early_key = sparse.identify(&early).unwrap().unwrap();
    let early_work = WORK - sparse.remaining_work();
    assert_eq!(sparse.identify(&early).unwrap(), Some(early_key));
    assert_eq!(WORK - sparse.remaining_work(), early_work + 1);
    let last_key = sparse.identify(&last).unwrap().unwrap();
    assert_ne!(early_key, last_key);
    assert!(WORK - sparse.remaining_work() > early_work + 1);

    let mut dense_work = shared.arena().local_nodes().len() + binding.root_count();
    let dense = binding
        .decode_occurrences(shared.arena(), &mut |work| {
            dense_work += work;
            Ok(())
        })
        .unwrap()
        .unwrap();
    assert!(early_work < dense_work);
    for value in [&early, &last] {
        let slot = value.original_slot().unwrap();
        let exact = replay.owned_root(value, |_, _| unreachable!()).unwrap();
        assert_eq!(
            dense[slot.index()],
            Some(exact.value().unpack_frozen().unwrap().occurrence_key())
        );
    }
    assert_eq!(
        resolver(early_work).identify(&early).unwrap(),
        Some(early_key)
    );
    let mut short = resolver(early_work - 1);
    for _ in 0..2 {
        assert!(matches!(
            short.identify(&early),
            Err(PublishedValueError::Limit(
                "receipt original occurrence work"
            ))
        ));
    }
    assert!(short.identify(&shared).unwrap().is_some());
}

#[test]
fn packed_original_roots_replay_typed_depset_diamond() {
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_loading_v2::provider::StarlarkDepset;
    use slug_loading_v2::provider::StarlarkDepsetSuccessorGen as Successor;

    use crate::analysis_value::published::original_roots::OriginalReplay;

    fn child<'v>(parent: Value<'v>, transitive: bool, index: usize) -> Value<'v> {
        let view = StarlarkDepset::borrow_from_value(parent).unwrap();
        (0..view.successor_count())
            .filter_map(|position| match view.successor(position).unwrap() {
                Successor::Direct(value) if !transitive => Some(value),
                Successor::Transitive(value) if transitive => Some(value),
                _ => None,
            })
            .nth(index)
            .unwrap()
    }

    let module = Module::new();
    module.set(
        "depset",
        slug_loading_v2::alloc_frozen_analysis_builtin_callable(
            module.frozen_heap(),
            slug_loading_v2::AnalysisBuiltinCallableApi::Depset,
        )
        .to_value(),
    );
    Evaluator::new(&module)
        .eval_module(
            AstModule::parse(
                "root_diamond.bzl",
                concat!(
                    "shared = depset([str(i) for i in range(80)])\n",
                    "left = depset(['left'], transitive=[shared])\n",
                    "right = depset(['right'], transitive=[shared])\n",
                    "root = depset(['root'], transitive=[left, right])\n",
                )
                .to_owned(),
                &Dialect::Bazel,
            )
            .unwrap(),
            &GlobalsBuilder::standard().build(),
        )
        .unwrap();
    let root = module.get("root").unwrap();
    let shared = module.get("shared").unwrap();
    let mut lowerer = AnalysisValueLowerer::default();
    let mut publisher = super::super::Publisher::new(&module);
    let root_id = publisher.capture(root, &mut lowerer).unwrap();
    let shared_id = publisher.capture(shared, &mut lowerer).unwrap();
    let last_id = publisher
        .capture(child(shared, false, 79), &mut lowerer)
        .unwrap();
    let draft = publisher.seal(&mut lowerer).unwrap();
    drop(lowerer);
    let module = module.freeze().unwrap();
    let frozen =
        super::super::FrozenPublisher::from_draft(draft, module.owned_extra_value().unwrap())
            .unwrap();
    assert!(frozen.aggregate().originals().root_count() > 80);
    assert!(frozen.aggregate().originals().retained_root_records() < 8);
    drop(module);

    let mut replay = OriginalReplay::default();
    let root = replay
        .owned_root(&frozen.published(root_id).unwrap(), |_, _| unreachable!())
        .unwrap();
    let left = child(root.value(), true, 0);
    let right = child(root.value(), true, 1);
    assert!(!left.ptr_eq(right));
    let shared = replay
        .owned_root(&frozen.published(shared_id).unwrap(), |_, _| Ok(()))
        .unwrap();
    assert!(shared.value().ptr_eq(child(left, true, 0)));
    assert!(shared.value().ptr_eq(child(right, true, 0)));
    let last = replay
        .owned_root(&frozen.published(last_id).unwrap(), |_, _| Ok(()))
        .unwrap();
    assert!(last.value().ptr_eq(child(shared.value(), false, 79)));
}

#[test]
fn bounded_cc_variable_inputs_preserve_semantic_seed_and_aliases() {
    use slug_build_api_v2::cc_variables::CcVariableCacheEntry;
    use slug_build_api_v2::cc_variables::CcVariablesKind;
    use slug_build_api_v2::cc_variables::CcVariablesOccurrence;
    let module = Module::new();
    let heap = module.frozen_heap();
    let child = heap.alloc("cached");
    let value = slug_loading_v2::alloc_frozen_cc_variables(
        heap,
        CcVariablesKind::Map,
        CcVariablesOccurrence::new(),
        None,
        vec![("local".into(), child)],
        vec![
            (
                "seed".into(),
                CcVariableCacheEntry::Sequence(vec![child, child].into_boxed_slice()),
            ),
            ("missing".into(), CcVariableCacheEntry::Missing),
            (
                "error".into(),
                CcVariableCacheEntry::Error("semantic error".into()),
            ),
        ],
    );
    let mut lowerer = AnalysisValueLowerer::default();
    let mut publisher = super::super::Publisher::new(&module);
    let id = publisher.capture(value.to_value(), &mut lowerer).unwrap();
    assert_eq!(
        id,
        publisher.capture(value.to_value(), &mut lowerer).unwrap()
    );
    let builder = publisher.seal(&mut lowerer).unwrap();
    drop(lowerer);
    let module = module.freeze().unwrap();
    let frozen =
        super::super::FrozenPublisher::from_draft(builder, module.owned_extra_value().unwrap())
            .unwrap();
    let value = frozen.value(id).unwrap();
    let slug_build_api_v2::AnalysisValueKind::CcToolchainVariables(value) = value.kind() else {
        panic!("variables")
    };
    let model = value.model();
    assert_eq!(model.locals[0].1.as_str(), Some("cached"));
    assert!(
        model.cache.iter().any(
            |(name, value)| name == "missing" && matches!(value, CcVariableCacheEntry::Missing)
        )
    );
    assert!(model.cache.iter().any(|(name, value)| name == "error"
        && matches!(value,CcVariableCacheEntry::Error(message) if message=="semantic error")));
    let (_, CcVariableCacheEntry::Sequence(sequence)) =
        model.cache.iter().find(|(name, _)| name == "seed").unwrap()
    else {
        panic!("sequence seed")
    };
    assert_eq!(sequence[0], sequence[1]);
}

#[test]
fn actual_loading_builtin_rows_certify_state_and_preserve_instance_aliases() {
    use slug_loading_v2::AnalysisBuiltinCallableApi;
    use slug_loading_v2::alloc_frozen_analysis_builtin_callable;
    let module = Module::new();
    let heap = starlark::values::FrozenHeap::new();
    let depset = alloc_frozen_analysis_builtin_callable(&heap, AnalysisBuiltinCallableApi::Depset);
    let other = alloc_frozen_analysis_builtin_callable(&heap, AnalysisBuiltinCallableApi::Depset);
    let default =
        alloc_frozen_analysis_builtin_callable(&heap, AnalysisBuiltinCallableApi::DefaultInfo);
    let mut lowerer = AnalysisValueLowerer::default();
    let mut builder = PublicationBuilder::new(&module);
    let a = builder
        .add_callable(depset.to_value(), &mut lowerer)
        .unwrap();
    let alias = builder
        .add_callable(depset.to_value(), &mut lowerer)
        .unwrap();
    let b = builder
        .add_callable(other.to_value(), &mut lowerer)
        .unwrap();
    let c = builder
        .add_callable(default.to_value(), &mut lowerer)
        .unwrap();
    assert_eq!(a, alias);
    assert_ne!(
        a, b,
        "equal API certificates cannot collapse actual instances"
    );
    let (graph, roots) = builder.finish();
    let PublishedNode::Intrinsic(row) = graph.node(a).unwrap() else {
        panic!("intrinsic row")
    };
    assert_eq!(row.api.canonical(), "slug.loading.analysis_builtin.depset");
    assert_eq!(row.api.version(), 1);
    assert!(
        row.parameters.is_empty(),
        "custom class stores no parameter metadata, not zero arity"
    );
    assert!(row.receiver.is_none());
    assert!(row.return_annotation.is_none());
    module.set_extra_value(
        module
            .heap()
            .alloc(starlark::values::tuple::AllocTuple(roots)),
    );
    drop(lowerer);
    let module = module.freeze().unwrap();
    let frozen =
        super::super::FrozenPublisher::new(graph, module.owned_extra_value().unwrap()).unwrap();
    assert!(
        frozen
            .published(a)
            .unwrap()
            .publication_eq(&frozen.published(b).unwrap())
    );
    assert!(
        !frozen
            .published(a)
            .unwrap()
            .publication_eq(&frozen.published(c).unwrap())
    );
    assert!(
        frozen
            .value(a)
            .unwrap_err()
            .contains("native API descriptors")
    );
}

#[test]
fn run_environment_inputs_and_module_roots_roundtrip_through_borrowed_native_audit() {
    let module = Module::new();
    let value = slug_loading_v2::provider::alloc_frozen_run_environment_info(
        module.frozen_heap(),
        slug_build_api_v2::RunEnvironmentInfo::empty(),
    );
    module.set("_environment", value.to_value());
    let mut lowerer = AnalysisValueLowerer::default();
    let mut publisher = super::super::Publisher::new(&module);
    let id = publisher.capture(value.to_value(), &mut lowerer).unwrap();
    let builder = publisher.seal(&mut lowerer).unwrap();
    drop(lowerer);
    let module = module.freeze().unwrap();
    let frozen =
        super::super::FrozenPublisher::from_draft(builder, module.owned_extra_value().unwrap())
            .unwrap();
    let value = frozen.value(id).unwrap();
    assert!(matches!(
        value.kind(),
        slug_build_api_v2::AnalysisValueKind::RunEnvironmentInfo(_)
    ));
}

use super::loaded_source as support;

#[path = "set_capture_tests.rs"]
mod set_capture;

#[tokio::test]
async fn genuine_function_provider_inputs_retain_originals_and_refuse_captured_capabilities() {
    let loaded=support::LoadedSource::new("def transform(value): return 'original:' + value\nP = provider(fields=['callable'])\ndef entry(ctx): return (transform, P(callable=transform))\n").await;
    let module = Module::new();
    let values = loaded.invoke(&module, Value::new_none());
    let values = TupleRef::from_value(values).unwrap();
    let mut lowerer = AnalysisValueLowerer::default();
    let mut publisher = super::super::Publisher::new(&module);
    let function = publisher
        .capture(values.content()[0], &mut lowerer)
        .unwrap();
    let provider = publisher
        .capture(values.content()[1], &mut lowerer)
        .unwrap();
    let builder = publisher.seal(&mut lowerer).unwrap();
    drop(lowerer);
    let module = module.freeze().unwrap();
    let frozen =
        super::super::FrozenPublisher::from_draft(builder, module.owned_extra_value().unwrap())
            .unwrap();
    drop(loaded);
    drop(module);
    let function = frozen.value(function).unwrap();
    assert!(matches!(
        function.kind(),
        slug_build_api_v2::AnalysisValueKind::Function(_)
    ));
    let provider = frozen.value(provider).unwrap();
    let slug_build_api_v2::AnalysisValueKind::Provider(provider) = provider.kind() else {
        panic!("provider input")
    };
    assert_eq!(provider.field("callable").unwrap(), &function);
    let consumer = Module::new();
    let original = crate::analysis_value::published::materialize_original(
        function.original_origin().unwrap(),
        consumer.frozen_heap(),
    )
    .unwrap();
    let result = Evaluator::new(&consumer)
        .eval_function(original.to_value(), &[consumer.heap().alloc("input")], &[])
        .unwrap();
    assert_eq!(result.unpack_str(), Some("original:input"));
    let loaded = support::LoadedSource::new(
        "def entry(ctx):\n    def captured(value): return ctx\n    return captured\n",
    )
    .await;
    let module = Module::new();
    let callback = loaded.invoke(&module, module.heap().alloc_simple(UnknownCapability));
    let error = PublicationBuilder::new(&module)
        .add_value(callback, &mut AnalysisValueLowerer::default())
        .unwrap_err();
    assert!(error.contains("unsupported value/capability"), "{error}");
}

#[tokio::test]
async fn transient_function_publication_refuses_with_genuine_lexical_source_metadata() {
    let loaded = support::LoadedSource::new(
        "def entry(ctx):\n    def transient(value): return value\n    return transient\n",
    )
    .await;
    let module = Module::new();
    let callback = loaded.invoke_transient(&module, Value::new_none());
    let error = PublicationBuilder::new(&module)
        .add_value(callback, &mut AnalysisValueLowerer::default())
        .unwrap_err();
    assert!(error.contains("structural evaluation owner"), "{error}");
}
