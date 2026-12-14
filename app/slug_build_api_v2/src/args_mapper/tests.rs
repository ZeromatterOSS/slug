use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use super::*;
use crate::callable_graph::CallableGraphBuilder;
use crate::callable_graph::CallableIntrinsic;
use crate::callable_graph::CallableNode;
use crate::callable_graph::NativeCallableApiId;

#[derive(Debug)]
struct Driver {
    drops: Arc<AtomicUsize>,
    fail: bool,
}
impl Drop for Driver {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}
impl RuntimeMapper for Driver {
    fn map_batch(
        &self,
        values: &[AnalysisValue],
        _: &dyn ArgsDirectoryContext,
    ) -> Result<Vec<CompactString>, ArgsExpansionError> {
        if self.fail {
            return Err(ArgsExpansionError::Callback("real failure".into()));
        }
        Ok(values
            .iter()
            .map(|v| match v.kind() {
                AnalysisValueKind::String(s) => s.into(),
                _ => "value".into(),
            })
            .collect())
    }
}
fn mapper(runtime: Arc<dyn RuntimeMapper>, receiver: Option<AnalysisValue>) -> RetainedArgsMapper {
    let mut b = CallableGraphBuilder::new();
    let root = b.reserve().unwrap();
    let receiver = receiver.map(|value| {
        let id = b.reserve().unwrap();
        let atom = b.native_atom(value).unwrap();
        b.set_node(id, CallableNode::Native(atom)).unwrap();
        b.set_original_slot(id, crate::PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
        crate::PublishedEdge::Local(id)
    });
    b.set_node(
        root,
        CallableNode::Intrinsic(CallableIntrinsic {
            api: NativeCallableApiId::new("native.identity", 1).unwrap(),
            parameters: Arc::from([]),
            return_annotation: None,
            receiver,
        }),
    )
    .unwrap();
    b.set_original_slot(root, crate::PublishedRootSlot::new(root.index()).unwrap())
        .unwrap();
    RetainedArgsMapper::from_published(
        b.seal(Arc::new(TestOriginals(2)))
            .unwrap()
            .value(root)
            .unwrap(),
        runtime,
    )
    .unwrap()
}
#[test]
fn detached_runtime_guard_survives_producer_drop_and_errors_are_fallible() {
    let drops = Arc::new(AtomicUsize::new(0));
    let runtime: Arc<dyn RuntimeMapper> = Arc::new(Driver {
        drops: drops.clone(),
        fail: false,
    });
    let retained = mapper(runtime.clone(), None);
    drop(runtime);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    assert_eq!(
        retained
            .map_batch(&[AnalysisValue::string("ok")], &NoopArgsDirectoryContext)
            .unwrap(),
        [CompactString::new("ok")]
    );
    let failed = mapper(
        Arc::new(Driver {
            drops: drops.clone(),
            fail: true,
        }),
        None,
    );
    assert!(matches!(
        failed.map_batch(&[], &NoopArgsDirectoryContext),
        Err(ArgsExpansionError::Callback(_))
    ));
    // Executable addresses and behavior do not participate in semantic identity.
    assert_eq!(retained, failed);
    drop(retained);
    drop(failed);
    assert_eq!(drops.load(Ordering::SeqCst), 2);
}
#[test]
fn input_capture_native_container_aliases_share_one_publication_state() {
    let drops = Arc::new(AtomicUsize::new(0));
    let driver = || {
        Arc::new(Driver {
            drops: drops.clone(),
            fail: false,
        }) as Arc<dyn RuntimeMapper>
    };
    let (lm, left) = list_mapper(driver());
    let (rm, right) = list_mapper(driver());
    let (split, _) = list_mapper(driver());
    let li = RetainedArgsInputs::Sequence(Arc::from([left]));
    let ri = RetainedArgsInputs::Sequence(Arc::from([right]));
    let mut state = PublicationEqState::default();
    assert!(li.publication_eq_with(&ri, &mut state));
    assert!(lm.publication_eq_with(&rm, &mut state));
    let mut state = PublicationEqState::default();
    assert!(li.publication_eq_with(&ri, &mut state));
    assert!(!lm.publication_eq_with(&split, &mut state));
    assert_eq!(li.values().unwrap().len(), 1);
    let too_many = RetainedArgsInputs::Sequence(
        vec![AnalysisValue::string("x"); CALLABLE_GRAPH_NODE_LIMIT + 1].into(),
    );
    assert!(matches!(
        too_many.values(),
        Err(ArgsExpansionError::Limit(_))
    ));
}

#[test]
fn mapped_depset_unproved_native_origin_keeps_expansion() {
    use crate::DepsetOrder;
    use crate::PublishedNode;
    use crate::PublishedRootSlot;
    use crate::PublishedValueArenaBuilder;

    let sealed = AnalysisDepset::new(
        DepsetOrder::Default,
        vec![AnalysisValue::string("sealed")],
        Vec::new(),
    )
    .unwrap();
    let projected = AnalysisDepset::new_with_occurrence(
        sealed.occurrence(),
        sealed.order(),
        vec![AnalysisValue::string("projected")],
        Vec::new(),
    )
    .unwrap();
    assert_ne!(sealed.node_identity(), projected.node_identity());

    let mut builder = PublishedValueArenaBuilder::new();
    let root = builder.reserve().unwrap();
    let atom = builder.depset_atom_borrowed(&sealed).unwrap();
    builder.set_node(root, PublishedNode::Native(atom)).unwrap();
    builder
        .set_original_slot(root, PublishedRootSlot::new(0).unwrap())
        .unwrap();
    let original = builder
        .seal(Arc::new(TestOriginals(1)))
        .unwrap()
        .value(root)
        .unwrap();
    let input = AnalysisValue::with_original_origin(AnalysisValue::depset(projected), original)
        .unwrap();
    let retained = RetainedArgsInputs::from_projected_depset(input).unwrap();
    assert!(matches!(&retained, RetainedArgsInputs::Depset(_)));
    assert_eq!(retained.values().unwrap(), [AnalysisValue::string("projected")]);
}

#[test]
fn mapped_file_projection_pays_for_canonical_rewrap_before_comparing_leaves() {
    use slug_identity_v2::CanonicalLabel;

    use crate::AnalysisArtifact;
    use crate::AnalysisDepsetOccurrence;
    use crate::AnalysisValueType;
    use crate::DepsetOrder;
    use crate::PublishedRootSlot;
    use crate::PublishedValueArenaBuilder;
    use crate::published_value::PublishedDepsetInput;
    use crate::published_value::PublishedEdge;
    use crate::published_value::PublishedNode;
    use crate::published_value::PublishedValueError;

    let file = |label| {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(label).unwrap(),
        ))
    };
    let leaves = [file("@@//:first"), file("@@//:second")];
    let native = |leaves| AnalysisDepset::new(DepsetOrder::Default, leaves, Vec::new()).unwrap();
    let child = native(leaves.to_vec());
    let occurrence = AnalysisDepsetOccurrence::new();
    let rewrap = |occurrence, child| {
        AnalysisDepset::new_with_occurrence(
            occurrence,
            DepsetOrder::Preorder,
            Vec::new(),
            vec![child],
        )
        .unwrap()
    };
    let mapped = rewrap(occurrence.clone(), child.clone());
    assert_eq!(mapped.depth(), child.depth());
    assert_ne!(mapped.node_identity(), child.node_identity());

    let mut draft = PublishedValueArenaBuilder::new();
    let members = leaves.each_ref().map(|leaf| {
        let node = draft.reserve().unwrap();
        let atom = draft.native_atom_borrowed(leaf).unwrap();
        draft.set_node(node, PublishedNode::Native(atom)).unwrap();
        node
    });
    let child_row = draft.reserve().unwrap();
    draft
        .set_depset(
            child_row,
            child.order(),
            AnalysisValueType::Artifact,
            child.depth(),
            child.occurrence(),
            &members.map(|node| PublishedDepsetInput::direct(PublishedEdge::Local(node))),
        )
        .unwrap();
    let root = draft.reserve().unwrap();
    draft
        .set_depset(
            root,
            mapped.order(),
            AnalysisValueType::Artifact,
            mapped.depth(),
            occurrence.clone(),
            &[PublishedDepsetInput::transitive(PublishedEdge::Local(
                child_row,
            ))],
        )
        .unwrap();
    for node in [members[0], members[1], child_row, root] {
        draft
            .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
            .unwrap();
    }
    let original = draft
        .seal(Arc::new(TestOriginals(4)))
        .unwrap()
        .value(root)
        .unwrap();
    let mut visits = 0;
    let mut peak = 0;
    original
        .validate_depset_projection_metered(&mapped, |work, bytes| {
            visits += work;
            peak = peak.max(bytes);
            Ok(())
        })
        .unwrap();
    assert_eq!(visits, 7);
    assert!(peak > 0);

    let budget = |mut work: usize, scratch: usize| {
        move |visits, bytes| {
            if bytes > scratch {
                return Err(PublishedValueError::Limit("receipt projection bytes"));
            }
            work = work
                .checked_sub(visits)
                .ok_or(PublishedValueError::Limit("receipt projection visits"))?;
            Ok(())
        }
    };
    assert!(
        original
            .validate_depset_projection_metered(&mapped, budget(visits, peak))
            .is_ok()
    );
    for (remaining, scratch, reason) in [
        (visits - 1, peak, "receipt projection visits"),
        (visits, peak - 1, "receipt projection bytes"),
    ] {
        assert!(matches!(
            original.validate_depset_projection_metered(&mapped, budget(remaining, scratch)),
            Err(PublishedValueError::Limit(actual)) if actual == reason
        ));
    }

    let foreign_body = rewrap(
        occurrence,
        native(vec![leaves[0].clone(), file("@@//:other")]),
    );
    assert!(matches!(
        original.validate_depset_projection_metered(&foreign_body, budget(visits, peak)),
        Err(PublishedValueError::Invalid("projection child origin"))
    ));
    let foreign_alias = rewrap(AnalysisDepsetOccurrence::new(), child);
    assert!(matches!(
        original.validate_depset_projection_metered(&foreign_alias, budget(visits, peak)),
        Err(PublishedValueError::Invalid("depset metadata"))
    ));
}

#[test]
fn mapped_depset_preserves_its_original_alias_across_inputs() {
    use crate::AnalysisValueType;
    use crate::DepsetOrder;
    use crate::PublishedRootSlot;
    use crate::PublishedValueArenaBuilder;

    let make = || {
        let depset = AnalysisDepset::empty(DepsetOrder::Default);
        let mut builder = PublishedValueArenaBuilder::new();
        let root = builder.reserve().unwrap();
        builder
            .set_depset(
                root,
                depset.order(),
                AnalysisValueType::Empty,
                depset.depth(),
                depset.occurrence(),
                &[],
            )
            .unwrap();
        builder
            .set_original_slot(root, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let original = builder
            .seal(Arc::new(TestOriginals(1)))
            .unwrap()
            .value(root)
            .unwrap();
        AnalysisValue::with_original_origin(AnalysisValue::depset(depset), original).unwrap()
    };
    let left = make();
    let right = make();
    let independent = make();
    let left_depset = RetainedArgsInputs::from_projected_depset(left.clone()).unwrap();
    let right_depset = RetainedArgsInputs::from_projected_depset(right.clone()).unwrap();
    assert_eq!(
        left_depset,
        RetainedArgsInputs::from_projected_depset(independent.clone()).unwrap()
    );
    let left_seq = RetainedArgsInputs::Sequence(Arc::from([left]));
    let right_seq = RetainedArgsInputs::Sequence(Arc::from([right]));
    let split_seq = RetainedArgsInputs::Sequence(Arc::from([independent]));
    let mut state = PublicationEqState::default();
    assert!(left_depset.publication_eq_with(&right_depset, &mut state));
    assert!(left_seq.publication_eq_with(&right_seq, &mut state));
    assert!(!left_seq.publication_eq_with(&split_seq, &mut state));
}

#[test]
fn args_projection_reuses_sealed_file_atoms_and_preserves_other_bindings() {
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_configuration_v2::native::host::HostPathFlavor;
    use slug_identity_v2::CanonicalLabel;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let root =
        crate::DerivedArtifactRoot::bin(SlugConfiguration::default_target(&host).unwrap()).unwrap();
    let artifacts = [
        AnalysisArtifact::Source(CanonicalLabel::parse("@@other+//pkg:input.txt").unwrap()),
        AnalysisArtifact::Derived {
            owner: crate::AnalysisConfiguredTargetKey::new(
                CanonicalLabel::parse("@@//pkg:owner").unwrap(),
                b"configuration".as_slice(),
            ),
            output: crate::ActionOutput::new(root, "tree", crate::ActionOutputKind::Directory),
        },
    ];
    let mut builder = CallableGraphBuilder::new();
    let natives = artifacts
        .iter()
        .cloned()
        .map(AnalysisValue::artifact)
        .chain([AnalysisValue::string("original string")]);
    let stored = natives
        .map(|value| {
            let node = builder.reserve().unwrap();
            let atom = builder.native_atom(value.clone()).unwrap();
            builder.set_node(node, CallableNode::Native(atom)).unwrap();
            builder
                .set_original_slot(node, crate::PublishedRootSlot::new(node.index()).unwrap())
                .unwrap();
            (value, node)
        })
        .collect::<Vec<_>>();
    let arena = builder.seal(Arc::new(TestOriginals(stored.len()))).unwrap();
    let retained: Arc<[AnalysisValue]> = stored
        .into_iter()
        .map(|(value, node)| {
            AnalysisValue::with_original_origin(value, arena.value(node).unwrap()).unwrap()
        })
        .collect();
    let expanded = RetainedArgsInputs::Sequence(retained.clone())
        .values()
        .unwrap();
    for (value, artifact) in expanded.iter().zip(&artifacts) {
        assert!(value.original_origin().is_none());
        assert!(matches!(value.kind(), AnalysisValueKind::Artifact(actual) if actual == artifact));
        let text_bytes = match artifact {
            AnalysisArtifact::Source(label) => label.cloned_text_lengths().iter().sum::<usize>(),
            _ => 0,
        };
        let charge = std::mem::size_of::<AnalysisValue>()
            + std::mem::size_of::<AnalysisArtifact>()
            + 2 * std::mem::size_of::<usize>()
            + text_bytes;
        let mut budget = NativeArgsBudget {
            bytes: CALLABLE_GRAPH_BYTE_LIMIT - charge,
            ..NativeArgsBudget::default()
        };
        budget.audit(value).unwrap();
        assert_eq!(budget.bytes(), CALLABLE_GRAPH_BYTE_LIMIT);
        let mut budget = NativeArgsBudget {
            bytes: CALLABLE_GRAPH_BYTE_LIMIT - charge + 1,
            ..NativeArgsBudget::default()
        };
        assert_eq!(
            budget.audit(value),
            Err(ArgsExpansionError::Limit("native input bytes".into())),
        );
    }
    assert!(
        retained
            .iter()
            .all(|value| value.original_origin().is_some())
    );
    assert!(
        expanded[2]
            .original_origin()
            .unwrap()
            .same_original(retained[2].original_origin().unwrap())
    );
}

#[test]
fn args_audit_charges_original_input_cells_without_recounting_certified_arenas() {
    use crate::PublishedNode;
    use crate::PublishedRootSlot;

    let mut builder = CallableGraphBuilder::new();
    let node = builder.reserve().unwrap();
    let value = AnalysisValue::string("original");
    let atom = builder.native_atom_borrowed(&value).unwrap();
    builder.set_node(node, PublishedNode::Native(atom)).unwrap();
    builder
        .set_original_slot(node, PublishedRootSlot::new(0).unwrap())
        .unwrap();
    let arena = builder
        .seal(Arc::new(TestOriginals(CALLABLE_GRAPH_NODE_LIMIT)))
        .unwrap();
    assert!(arena.shape().visits > CALLABLE_GRAPH_NODE_LIMIT);
    let original = arena.value(node).unwrap();
    let value = AnalysisValue::with_original_origin(value, original.clone()).unwrap();
    let inputs = RetainedArgsInputs::Sequence(Arc::from([value.clone(), value.clone()]));
    let expanded = inputs.values().unwrap();
    assert_eq!(expanded.len(), 2);
    assert!(expanded.iter().all(|value| {
        value
            .original_origin()
            .is_some_and(|retained| retained.same_original(&original))
    }));

    let mut budget = NativeArgsBudget {
        bytes: CALLABLE_GRAPH_BYTE_LIMIT - std::mem::size_of::<AnalysisValue>(),
        ..NativeArgsBudget::default()
    };
    budget.audit(&value).unwrap();
    assert_eq!(budget.visits, 1);
    assert_eq!(budget.bytes(), CALLABLE_GRAPH_BYTE_LIMIT);
    assert_eq!(
        budget.audit(&value),
        Err(ArgsExpansionError::Limit("native input bytes".into()))
    );
    let raw = AnalysisValue::list(vec![AnalysisValue::string("raw child")]);
    assert_eq!(
        NativeArgsBudget::default().audit_at(&raw, CALLABLE_GRAPH_DEPTH_LIMIT),
        Err(ArgsExpansionError::Limit("native input graph".into()))
    );
}

#[test]
fn run_environment_native_atoms_remain_outside_args_metadata_admission() {
    let value = AnalysisValue::run_environment_info(crate::RunEnvironmentInfo::empty());
    let inputs = RetainedArgsInputs::Sequence(Arc::from([value.clone()]));
    assert!(matches!(
        inputs.values(),
        Err(ArgsExpansionError::Unsupported(_))
    ));
    let mut graph = CallableGraphBuilder::new();
    // Native publication has its own complete borrowed audit, independent of
    // the closed ordinary Args input boundary checked above.
    assert!(graph.native_atom(value).is_ok());
}

#[derive(Debug)]
struct TestOriginals(usize);
impl crate::PublishedOriginalBinding for TestOriginals {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn root_count(&self) -> usize {
        self.0
    }
    fn imported_arenas(&self) -> &[crate::PublishedValueArena] {
        &[]
    }
}

// Match real publication: an ordinary list capture and the Args input refer to
// the same original arena row; a separate equal list keeps a distinct row.
fn list_mapper(runtime: Arc<dyn RuntimeMapper>) -> (RetainedArgsMapper, AnalysisValue) {
    use crate::published_value::*;
    let mut b = PublishedValueArenaBuilder::new();
    let root = b.reserve().unwrap();
    let list = b.reserve().unwrap();
    let item = b.reserve().unwrap();
    let native = b.native_atom(AnalysisValue::string("item")).unwrap();
    b.set_node(item, PublishedNode::Native(native)).unwrap();
    let edges = b.append_edges(&[PublishedEdge::Local(item)]).unwrap();
    b.set_node(list, PublishedNode::List(edges)).unwrap();
    b.set_node(
        root,
        PublishedNode::Intrinsic(PublishedIntrinsic {
            api: NativeCallableApiId::new("native.identity", 1).unwrap(),
            parameters: Arc::from([]),
            return_annotation: None,
            receiver: Some(PublishedEdge::Local(list)),
        }),
    )
    .unwrap();
    for id in [root, list, item] {
        b.set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
    }
    let a = b.seal(Arc::new(TestOriginals(3))).unwrap();
    let item =
        AnalysisValue::with_original_origin(AnalysisValue::string("item"), a.value(item).unwrap())
            .unwrap();
    let list = AnalysisValue::with_original_origin(
        AnalysisValue::list(vec![item]),
        a.value(list).unwrap(),
    )
    .unwrap();
    (
        RetainedArgsMapper::from_published(a.value(root).unwrap(), runtime).unwrap(),
        list,
    )
}
