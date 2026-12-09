//! Joint provider/action publication compares aliases without invoking callbacks.
use slug_build_api_v2::*;
use slug_configuration_v2::HostPathFlavor;
use slug_configuration_v2::SlugConfiguration;
use slug_configuration_v2::native::host::ActionEnvironmentHost;
use slug_configuration_v2::native::host::ActionEnvironmentHostOs;
use slug_configuration_v2::native::host::AutoCpuToken;
use slug_configuration_v2::native::host::HostConversionInputs;

use super::*;
use crate::key::ConfigurationKey;

#[derive(Debug)]
struct NeverRender;
impl RuntimeMapper for NeverRender {
    fn map_batch(
        &self,
        _: &[AnalysisValue],
        _: &dyn ArgsDirectoryContext,
    ) -> Result<Vec<CompactString>, ArgsExpansionError> {
        panic!("publication equality must never expand a callback")
    }
}

fn key(name: &str) -> ConfiguredTargetKey {
    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap()
    .with_action_environment_host(ActionEnvironmentHost::without_environment(
        ActionEnvironmentHostOs::Linux,
    ));
    ConfiguredTargetKey::new(
        CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
        ConfigurationKey::from_slug(SlugConfiguration::default_target(&host).unwrap()),
    )
}

fn depset() -> AnalysisDepset {
    AnalysisDepset::new(
        DepsetOrder::Default,
        vec![AnalysisValue::string("retained")],
        Vec::new(),
    )
    .unwrap()
}

fn recipe(captured: AnalysisDepset) -> RetainedArgsRecipe {
    let mut graph = CallableGraphBuilder::new();
    let capture = graph.reserve().unwrap();
    let atom = graph.native_atom(AnalysisValue::depset(captured)).unwrap();
    graph.set_node(capture, CallableNode::Native(atom)).unwrap();
    graph
        .set_original_slot(capture, PublishedRootSlot::new(capture.index()).unwrap())
        .unwrap();
    let root = graph.reserve().unwrap();
    graph
        .set_node(
            root,
            CallableNode::Intrinsic(CallableIntrinsic {
                api: NativeCallableApiId::new("test.result_mapper", 1).unwrap(),
                parameters: Arc::from([]),
                return_annotation: None,
                receiver: Some(PublishedEdge::Local(capture)),
            }),
        )
        .unwrap();
    graph
        .set_original_slot(root, PublishedRootSlot::new(root.index()).unwrap())
        .unwrap();
    let arena = graph
        .seal(Arc::new(DescriptorOriginals::default()))
        .unwrap();
    published_recipe(arena.value(root).unwrap())
}

fn published_recipe(callable: PublishedValueRef) -> RetainedArgsRecipe {
    let mapper = RetainedArgsMapper::from_published(callable, Arc::new(NeverRender)).unwrap();
    RetainedArgsRecipe::new(
        vec![RetainedArgCall::AddAll(RetainedVectorArg::new(
            RetainedVectorSource::Mapped {
                inputs: RetainedArgsInputs::Sequence(vec![AnalysisValue::string("input")].into()),
                mapper,
                registration_location: None,
            },
            RetainedVectorOptions {
                arg_name: None,
                format_each: None,
                before_each: None,
                join_with: None,
                format_joined: None,
                omit_if_empty: true,
                uniquify: false,
                expand_directories: false,
                terminate_with: None,
            },
        ))],
        RetainedParamFileFormat::Multiline,
    )
}

fn result(split_provider: bool, split_actions: bool) -> ConfiguredNodeResult {
    let owner = key("subject");
    let shared = depset();
    let provider = ProviderOccurrence::new(
        ProviderIdentity::user(ProviderId::new("//:unrelated.bzl", "Info").unwrap()),
        [("captured", AnalysisValue::depset(shared.clone()))],
    );
    let providers =
        ProviderCollection::from_values(vec![ProviderValue::Occurrence(provider)], false).unwrap();
    let mut result = ConfiguredNodeResult::new_rule(
        owner.clone(),
        providers,
        None,
        RunfilesPackageDepset::new(DepsetOrder::Default, Vec::new(), Vec::new()).unwrap(),
    );
    let context =
        Arc::new(ConfiguredActionOwnerContext::unresolved_default(owner.clone()).unwrap());
    let first = if split_provider { depset() } else { shared };
    let second = if split_actions {
        depset()
    } else {
        first.clone()
    };
    let root =
        DerivedArtifactRoot::bin(owner.configuration().slug_configuration().unwrap().clone())
            .unwrap();
    result.actions = vec![first, second]
        .into_iter()
        .enumerate()
        .map(|(index, captured)| ConfiguredAction {
            spec: ActionSpec::args_write(ArgsWriteSpec::new(
                ActionOutput::new(
                    root.clone(),
                    format!("{index}.params"),
                    ActionOutputKind::File,
                ),
                recipe(captured),
                false,
            )),
            context: context.clone(),
        })
        .collect::<Vec<_>>()
        .into();
    result
}

#[test]
fn result_publication_preserves_cross_provider_and_multi_action_callback_aliases() {
    let original = result(false, false);
    let restored = result(false, false);
    let provider_split = result(true, false);
    let action_split = result(false, true);
    // Separate field equality would accept all these pairs. The shared native
    // state must detect cross-boundary alias splits without executing the mapper.
    assert_eq!(original.providers, provider_split.providers);
    assert_eq!(original.actions, provider_split.actions);
    assert_eq!(original.actions, action_split.actions);
    assert_eq!(original, restored);
    assert_ne!(original, provider_split);
    assert_ne!(original, action_split);
    assert_eq!(original, result(false, false));
}

#[test]
fn configured_observation_equality_preserves_aliases_above_local_fact_limit() {
    use dice::Key;
    use slug_loading_v2::LoadingPreparationOutcome;
    use starlark::environment::Module;
    use starlark::values::Value;
    use starlark::values::tuple::AllocTuple;

    use crate::analysis_value::published::StarlarkPublishedOriginals;
    use crate::dice::ConfiguredNodeAnalysisObservationKey;

    const PAYLOAD: &str = "equal native strings with independent frozen occurrences";
    let native = AnalysisValue::string(PAYLOAD);
    let donor = || {
        let module = Module::new();
        // Each donor owns this real tuple, including the reserved root cells.
        let mut roots = vec![Value::new_none(); NODE_LIMIT];
        roots[0] = module.heap().alloc(PAYLOAD);
        module.set_extra_value(module.heap().alloc(AllocTuple(roots)));

        let mut draft = PublishedValueArenaBuilder::new();
        draft
            .charge_bytes(2 * NODE_LIMIT * std::mem::size_of::<Value<'_>>())
            .unwrap();
        let node = draft.reserve().unwrap();
        let atom = draft.native_atom_borrowed(&native).unwrap();
        draft.set_node(node, PublishedNode::Native(atom)).unwrap();
        draft
            .set_original_slot(node, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let frozen = module.freeze().unwrap();
        let originals =
            StarlarkPublishedOriginals::new(frozen.owned_extra_value().unwrap(), Arc::from([]))
                .unwrap();
        let arena = draft.seal(Arc::new(originals)).unwrap();
        assert!(arena.shape().visits <= RETAINED_FACT_LIMIT);
        arena.value(node).unwrap()
    };

    let seal_result = |split_provider| {
        let values = [donor(), donor(), donor()];
        let frozen_occurrence = |value: &PublishedValueRef| {
            value
                .arena()
                .originals()
                .anchored_occurrence(value.original_slot().unwrap())
                .unwrap()
        };
        let [first, second, third] = values.each_ref().map(frozen_occurrence);
        assert!(first != second && first != third && second != third);

        let mut draft = PublishedValueArenaBuilder::new();
        let edges = values.each_ref().map(|value| PublishedEdge::Imported {
            arena: draft.import(value.arena().clone()).unwrap(),
            node: value.node_id(),
        });
        let edges = draft.compact_edges(&edges).unwrap();
        let receiver = draft.reserve().unwrap();
        draft
            .set_node(receiver, PublishedNode::Tuple(edges))
            .unwrap();
        draft
            .set_original_slot(receiver, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let callable = draft.reserve().unwrap();
        draft
            .set_node(
                callable,
                PublishedNode::Intrinsic(PublishedIntrinsic {
                    api: NativeCallableApiId::new("test.result_mapper", 1).unwrap(),
                    parameters: Arc::from([]),
                    return_annotation: None,
                    receiver: Some(PublishedEdge::Local(receiver)),
                }),
            )
            .unwrap();
        draft
            .set_original_slot(callable, PublishedRootSlot::new(1).unwrap())
            .unwrap();
        let originals = DescriptorOriginals {
            imports: draft.imports().to_vec(),
        };
        let arena = draft.seal(Arc::new(originals)).unwrap();
        assert!(arena.shape().visits > RETAINED_FACT_LIMIT + NODE_LIMIT);
        assert!(arena.shape().visits <= RETAINED_CLOSURE_FACT_LIMIT);

        let capture = AnalysisValue::with_original_origin(
            native.clone(),
            values[if split_provider { 2 } else { 0 }].clone(),
        )
        .unwrap();
        let provider = ProviderOccurrence::new(
            ProviderIdentity::user(ProviderId::new("//:unrelated.bzl", "Info").unwrap()),
            [("captured", capture)],
        );
        let providers =
            ProviderCollection::from_values(vec![ProviderValue::Occurrence(provider)], false)
                .unwrap();
        let owner = key("subject");
        let root =
            DerivedArtifactRoot::bin(owner.configuration().slug_configuration().unwrap().clone())
                .unwrap();
        let context =
            Arc::new(ConfiguredActionOwnerContext::unresolved_default(owner.clone()).unwrap());
        let mut result =
            ConfiguredNodeResult::new_rule(owner, providers, None, RunfilesPackageDepset::empty());
        result.actions = Arc::from([ConfiguredAction {
            spec: ActionSpec::args_write(ArgsWriteSpec::new(
                ActionOutput::new(root, "wide.params", ActionOutputKind::File),
                published_recipe(arena.value(callable).unwrap()),
                false,
            )),
            context,
        }]);
        result
    };

    let original = seal_result(false);
    let restored = seal_result(false);
    let split = seal_result(true);
    assert_eq!(original.providers, split.providers);
    assert_eq!(original.actions, split.actions);
    let outcome = |value| LoadingPreparationOutcome::Complete(Ok(Arc::new(Ok(Arc::new(value)))));
    let original = outcome(original);
    let restored = outcome(restored);
    let split = outcome(split);
    assert!(ConfiguredNodeAnalysisObservationKey::validity(&original));
    assert!(ConfiguredNodeAnalysisObservationKey::validity(&split));
    assert!(ConfiguredNodeAnalysisObservationKey::equality(
        &original, &restored
    ));
    assert!(!ConfiguredNodeAnalysisObservationKey::equality(
        &original, &split
    ));
    assert!(!ConfiguredNodeAnalysisObservationKey::equality(
        &split, &restored
    ));
}

fn changed(
    original: &ConfiguredNodeResult,
    description: &str,
    change: impl FnOnce(&mut ConfiguredNodeResult),
) {
    let mut candidate = original.clone();
    change(&mut candidate);
    assert_ne!(
        original, &candidate,
        "{description} must remain in configured-result equality"
    );
}

#[test]
fn result_joint_publication_keeps_non_args_fields_action_context_and_count() {
    let original = result(false, false);
    changed(&original, "requested key", |value| {
        value.key = key("other").into()
    });
    changed(&original, "actual target", |value| {
        value.actual_target = key("other").into()
    });
    changed(&original, "kind", |value| {
        value.kind = ConfiguredNodeKind::Alias
    });
    changed(&original, "declared outputs", |value| {
        value.declared_outputs = Arc::from([CompactString::new("extra")])
    });
    changed(&original, "edges", |value| {
        value.edges = Arc::from([ConfiguredEdge::new(
            key("other").into(),
            ConfiguredEdgeKind::HostPlatform,
        )])
    });
    changed(&original, "diagnostics", |value| {
        value.diagnostics = Arc::from([AnalysisDiagnostic::new(
            DiagnosticSeverity::Warning,
            "changed",
        )])
    });
    changed(&original, "rule capability", |value| {
        value.rule_capability = Some(RuleCapability {
            rule_class: "unrelated".into(),
            executable: false,
            test_kind: None,
        });
    });
    changed(&original, "execution groups", |value| {
        let group = crate::execution_groups::ConfiguredExecGroupRow::new(
            crate::exec_group::ConfiguredExecGroup::Default,
            Arc::from([]),
            Arc::from([]),
            value.actions[0].context.clone(),
        )
        .unwrap();
        value.exec_groups = Some(
            ConfiguredExecGroupCollection::new(
                vec![group],
                Arc::from([]),
                ToolchainTopology::new(Vec::new(), None).unwrap(),
                false,
            )
            .unwrap(),
        );
    });
    changed(&original, "platform fact", |value| {
        value.platform_semantic_fact = Some(PlatformSemanticFact {
            exec_properties: Arc::from([]),
            missing_toolchain_error: Some(Arc::from("changed")),
        })
    });
    changed(&original, "constraint default", |value| {
        value.constraint_setting_default =
            Some(Arc::new(CanonicalLabel::parse("@@//:default").unwrap()))
    });
    changed(&original, "runfiles package closure", |value| {
        value.runfiles_packages = RunfilesPackageDepset::new(
            DepsetOrder::Default,
            vec![Arc::new(RunfilesPackageMetadata::new(
                key("metadata").label().package().clone(),
                Arc::new(RunfilesRepositoryMapping::empty()),
            ))],
            Vec::new(),
        )
        .unwrap();
    });
    changed(&original, "action count", |value| {
        value.actions = Arc::from([value.actions[0].clone()])
    });
    changed(&original, "action context", |value| {
        let mut actions = value.actions.to_vec();
        actions[0].context =
            Arc::new(ConfiguredActionOwnerContext::unresolved_default(key("other")).unwrap());
        value.actions = actions.into();
    });
    assert_eq!(original, original.clone());
}

// This test never invokes callbacks. The binding supplies only descriptor root
// slots; the fail-on-render driver above enforces that publication stays native.
#[derive(Debug, Default)]
struct DescriptorOriginals {
    imports: Vec<PublishedValueArena>,
}
impl PublishedOriginalBinding for DescriptorOriginals {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn root_count(&self) -> usize {
        2
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &self.imports
    }
}
