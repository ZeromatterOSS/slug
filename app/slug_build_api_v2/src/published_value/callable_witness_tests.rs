use std::any::Any;
use std::hash::Hasher;
use std::sync::Arc;

use slug_identity_v2::CanonicalLabel;

use super::*;
use std::num::NonZeroUsize;

use crate::CallableDefinitionSpan;
use crate::CallableModuleIdentity;
use crate::CallableModuleSource;
use crate::CallableSourceAuthorityData;
use crate::ModuleSourceOrigin;
use crate::NativeCallableApiId;
use crate::published_value::PublishedFunction;
use crate::published_value::PublishedFunctionSymbol;
use crate::published_value::PublishedGlobal;
use crate::published_value::PublishedIntrinsic;
use crate::published_value::PublishedOriginalBinding;
use crate::published_value::PublishedRootSlot;
use crate::published_value::PublishedValueArena;
use crate::published_value::PublishedValueArenaBuilder;
use crate::published_value::StructuralFunctionOwnerPart;
use crate::published_value::closed_original_graph_with_bzl_callables;
use crate::published_value::closed_original_graph_witness;

#[derive(Debug, allocative::Allocative)]
struct Owner(u8);
impl StructuralFunctionOwnerPart for Owner {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn eq_part(&self, other: &dyn StructuralFunctionOwnerPart) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| self.0 == other.0)
    }
    fn hash_part(&self, hasher: &mut dyn Hasher) {
        hasher.write_u8(self.0);
    }
    fn retained_bytes(&self) -> usize {
        0
    }
}

#[derive(Debug)]
struct Binding(usize);
impl PublishedOriginalBinding for Binding {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn root_count(&self) -> usize {
        self.0
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &[]
    }
    fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
        (slot.index() < self.0).then(|| NonZeroUsize::new(slot.index() + 1).unwrap())
    }
}

#[derive(Clone)]
struct Shape {
    domain: FunctionOwnerDomain,
    owner: u8,
    source: u8,
    access: CallableGlobalAccess,
    exported: bool,
    repeated: bool,
    reverse_names: bool,
    defaulted: bool,
    intrinsic_version: u32,
    frozen_capture: bool,
}

fn fixture(shape: Shape) -> PublishedValueRef {
    let mut builder = PublishedValueArenaBuilder::new();
    let receiver = builder.reserve().unwrap();
    builder
        .set_original_slot(receiver, PublishedRootSlot::new(receiver.index()).unwrap())
        .unwrap();
    let receiver_body = builder.string_leaf("/").unwrap();
    builder.set_node(receiver, receiver_body).unwrap();
    let receiver = PublishedEdge::Local(receiver);
    let first = builder.reserve().unwrap();
    let second = builder.reserve().unwrap();
    for id in [first, second] {
        let intrinsic = PublishedIntrinsic {
            api: NativeCallableApiId::new("starlark.string.join", shape.intrinsic_version)
                .unwrap(),
            parameters: Arc::from([PublishedParameter {
                name: "value".into(),
                mode: CallableParameterMode::PositionalOnly,
                requirement: if shape.defaulted {
                    PublishedParameterRequirement::Defaulted(receiver)
                } else {
                    PublishedParameterRequirement::Optional
                },
                annotation: None,
            }]),
            return_annotation: None,
            receiver: Some(receiver),
        };
        builder
            .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
        builder
            .set_node(id, PublishedNode::Intrinsic(intrinsic))
            .unwrap();
    }
    let namespace = builder.reserve().unwrap();
    builder
        .set_original_slot(namespace, PublishedRootSlot::new(namespace.index()).unwrap())
        .unwrap();
    let peer = if shape.repeated { first } else { second };
    let values = builder
        .append_edges(&[PublishedEdge::Local(first), PublishedEdge::Local(peer)])
        .unwrap();
    let names = if shape.reverse_names {
        ["other", "join"]
    } else {
        ["join", "other"]
    };
    builder
        .set_node(
            namespace,
            PublishedNode::Struct {
                names: Arc::from(names.map(Into::into)),
                values,
            },
        )
        .unwrap();
    let identity = CallableModuleIdentity {
        label: CanonicalLabel::parse("@@//:callable.bzl").unwrap(),
        source: ModuleSourceOrigin::Workspace("/workspace/callable.bzl".into()),
        repository_mapping: Arc::from([]),
    };
    let source = CallableSourceAuthority::new(CallableSourceAuthorityData {
        root: identity.clone(),
        direct_children: Arc::from([]),
        environment_bindings: Arc::from([]),
        reachable: Arc::from([CallableModuleSource::new(identity, [shape.source; 32])]),
        fingerprint: [0; 32],
    })
    .unwrap();
    let owner = FunctionEvaluationOwner::new(
        shape.domain,
        Arc::new(Owner(shape.owner)),
        Arc::new(Owner(0)),
    )
    .unwrap();
    let symbol = PublishedFunctionSymbol::new(
        owner,
        if shape.exported {
            FunctionSymbolName::Exported("map".into())
        } else {
            FunctionSymbolName::Local(7)
        },
    );
    let dependencies = builder
        .append_edges(&[PublishedEdge::Local(first)])
        .unwrap();
    let capture = builder.reserve().unwrap();
    if shape.frozen_capture {
        builder
            .set_original_slot(capture, PublishedRootSlot::new(capture.index()).unwrap())
            .unwrap();
    }
    builder
        .set_node(capture, PublishedNode::Cell { contents: Some(receiver) })
        .unwrap();
    let captures = builder.append_edges(&[PublishedEdge::Local(capture)]).unwrap();
    let root = builder.reserve().unwrap();
    let slot = root.index();
    builder
        .set_original_slot(root, PublishedRootSlot::new(slot).unwrap())
        .unwrap();
    builder
        .set_node(
            root,
            PublishedNode::Function(PublishedFunction {
                symbol,
                code: PublishedCode {
                    source,
                    name: "map".into(),
                    definition: CallableDefinitionSpan { start: 4, end: 16 },
                    dependencies,
                    globals: Arc::from([PublishedGlobal {
                        name: "paths".into(),
                        access: shape.access,
                        value: Some(PublishedEdge::Local(namespace)),
                    }]),
                },
                parameters: Arc::from([]),
                return_annotation: None,
                capture_names: Arc::from(["capture".into()]),
                captures,
            }),
        )
        .unwrap();
    builder
        .seal(Arc::new(Binding(slot + 1)))
        .unwrap()
        .value(root)
        .unwrap()
}

fn witness(roots: &[&PublishedValueRef], budget: &mut WitnessBudget) -> Result<[u8; 32]> {
    closed_original_graph_with_bzl_callables(
        roots,
        budget,
        32,
        24 << 10,
        |owner, budget| {
            let mut wire = WitnessWriter::new(budget, b"test-owner")?;
            for part in [owner.stable_key(), owner.input_validity()] {
                wire.tag(part.as_any().downcast_ref::<Owner>().unwrap().0)?;
            }
            Ok(wire.finish())
        },
        |source, budget| {
            let mut wire = WitnessWriter::new(budget, b"test-pinned-source")?;
            wire.label(&source.data().root.label)?;
            wire.bytes(&source.data().reachable[0].source_digest)?;
            Ok(wire.finish())
        },
    )
}

#[test]
fn bzl_callable_registry_checks_global_namespace_and_alternate_aliases() {
    let base = Shape {
        domain: FunctionOwnerDomain::BzlLoad,
        owner: 1,
        source: 1,
        access: CallableGlobalAccess::Read,
        exported: false,
        repeated: true,
        reverse_names: false,
        defaulted: false,
        intrinsic_version: 1,
        frozen_capture: false,
    };
    let root = fixture(base.clone());
    let ample = (1_024, 16 << 10);
    let mut budget = WitnessBudget::new(ample.0, ample.1);
    let exact = witness(&[&root], &mut budget).unwrap();
    let (work_left, bytes_left) = budget.remaining();
    let (work, bytes) = (ample.0 - work_left, ample.1 - bytes_left);
    let mut exact_budget = WitnessBudget::new(work, bytes);
    assert_eq!(
        witness(&[&fixture(base.clone())], &mut exact_budget),
        Ok(exact)
    );
    assert_eq!(exact_budget.remaining(), (0, 0));
    for limit in [(work - 1, bytes), (work, bytes - 1)] {
        assert_eq!(
            witness(&[&root], &mut WitnessBudget::new(limit.0, limit.1)),
            Err(WitnessError::Limit)
        );
    }
    for change in [
        Shape {
            owner: 2,
            ..base.clone()
        },
        Shape {
            source: 2,
            ..base.clone()
        },
        Shape {
            access: CallableGlobalAccess::ReadWrite,
            ..base.clone()
        },
        Shape {
            exported: true,
            ..base.clone()
        },
        Shape {
            repeated: false,
            ..base.clone()
        },
        Shape {
            reverse_names: true,
            ..base.clone()
        },
        Shape {
            defaulted: true,
            ..base.clone()
        },
        Shape {
            intrinsic_version: 2,
            ..base.clone()
        },
    ] {
        assert_ne!(
            witness(
                &[&fixture(change)],
                &mut WitnessBudget::new(ample.0, ample.1)
            )
            .unwrap(),
            exact
        );
    }
    let new_layout = fixture(Shape {
        frozen_capture: true,
        ..base.clone()
    });
    assert!(root.publication_eq(&new_layout));
    assert_eq!(
        witness(&[&new_layout], &mut WitnessBudget::new(ample.0, ample.1)),
        Ok(exact)
    );
    // Separate captured arenas with the same frozen aliases. Freeze the
    // cell too, so an alternate can refer to the exact same child
    // without claiming equality of two unrelated synthetic descriptors.
    let second = fixture(Shape {
        frozen_capture: true,
        ..base.clone()
    });
    let repeated = witness(
        &[&new_layout, &new_layout],
        &mut WitnessBudget::new(ample.0, ample.1),
    )
    .unwrap();
    let mut alternate_budget = WitnessBudget::new(ample.0, ample.1);
    assert_eq!(
        witness(&[&new_layout, &second], &mut alternate_budget),
        Ok(repeated)
    );
    let used = (
        ample.0 - alternate_budget.remaining().0,
        ample.1 - alternate_budget.remaining().1,
    );
    for limit in [used, (used.0 - 1, used.1), (used.0, used.1 - 1)] {
        assert_eq!(
            witness(
                &[&new_layout, &second],
                &mut WitnessBudget::new(limit.0, limit.1)
            ),
            if limit == used {
                Ok(repeated)
            } else {
                Err(WitnessError::Limit)
            }
        );
    }
    for altered in [
        Shape {
            frozen_capture: true,
            access: CallableGlobalAccess::Write,
            ..base.clone()
        },
        Shape {
            frozen_capture: true,
            repeated: false,
            ..base.clone()
        },
    ] {
        assert_eq!(
            witness(
                &[&new_layout, &fixture(altered)],
                &mut WitnessBudget::new(ample.0, ample.1)
            ),
            Err(WitnessError::Unsupported)
        );
    }
    assert_eq!(
        closed_original_graph_witness(
            &[&new_layout],
            &mut WitnessBudget::new(ample.0, ample.1),
            32,
            24 << 10
        ),
        Err(WitnessError::Unsupported)
    );
    let foreign = fixture(Shape {
        domain: FunctionOwnerDomain::ConfiguredRule,
        ..base
    });
    assert_eq!(
        witness(&[&foreign], &mut WitnessBudget::new(ample.0, ample.1)),
        Err(WitnessError::Unsupported)
    );
}

#[test]
fn closed_callable_refusal_distinguishes_definitions_and_authorities() {
    use crate::analysis_value::owner_witness::WitnessObservation;
    use crate::published_value::observe_compact_sealed_file_graph_with_bzl_callables;

    let shape = Shape {
        domain: FunctionOwnerDomain::BzlLoad,
        owner: 1,
        source: 1,
        access: CallableGlobalAccess::Read,
        exported: false,
        repeated: true,
        reverse_names: false,
        defaulted: false,
        intrinsic_version: 1,
        frozen_capture: true,
    };
    let root = fixture(shape.clone());
    let wrong_domain = fixture(Shape {
        domain: FunctionOwnerDomain::ConfiguredRule,
        ..shape.clone()
    });
    let wrong_aspect = fixture(Shape {
        domain: FunctionOwnerDomain::ConfiguredAspect,
        ..shape.clone()
    });
    let alternate = fixture(shape);
    let observe = |roots: &[&PublishedValueRef], owner_limit, source_limit| {
        let mut owner_calls = 0;
        let mut source_calls = 0;
        let mut refused = Vec::new();
        let result = observe_compact_sealed_file_graph_with_bzl_callables(
            roots,
            &mut WitnessBudget::new(1 << 16, 1 << 20),
            32,
            32,
            256 << 10,
            |_, _| panic!("the callable-only body has no Files"),
            |_, _| {
                owner_calls += 1;
                if Some(owner_calls) == owner_limit {
                    Err(WitnessError::Unsupported)
                } else {
                    Ok([1; 32])
                }
            },
            |_, _| {
                source_calls += 1;
                if Some(source_calls) == source_limit {
                    Err(WitnessError::Limit)
                } else {
                    Ok([2; 32])
                }
            },
            &mut |event| {
                if let WitnessObservation::OriginalBodyRefusal { definition, kind } = event {
                    refused.push((definition, kind));
                }
            },
        );
        (result, refused)
    };
    let (ordinary, no_refusal) = observe(&[&root, &root], None, None);
    assert!(ordinary.is_ok());
    assert!(no_refusal.is_empty());
    assert_eq!(
        observe(&[&wrong_domain], None, None),
        (Err(WitnessError::Unsupported), vec![(0, "callable_configured_rule")])
    );
    assert_eq!(
        observe(&[&wrong_aspect], None, None),
        (Err(WitnessError::Unsupported), vec![(0, "callable_configured_aspect")])
    );
    assert_eq!(
        observe(&[&root, &alternate], None, None),
        (ordinary, Vec::new())
    );
    assert_eq!(
        observe(&[&root], Some(1), None),
        (Err(WitnessError::Unsupported), vec![(0, "callable_owner")])
    );
    assert_eq!(
        observe(&[&root], None, Some(1)),
        (Err(WitnessError::Limit), vec![(0, "callable_source")])
    );
    assert_eq!(
        observe(&[&root, &alternate], Some(2), None),
        (
            Err(WitnessError::Unsupported),
            vec![(0, "alternate_callable_owner")]
        )
    );
    assert_eq!(
        observe(&[&root, &alternate], None, Some(2)),
        (
            Err(WitnessError::Limit),
            vec![(0, "alternate_callable_source")]
        )
    );
}

#[test]
fn configured_callable_graph_requires_owner_source_and_exact_alternates() {
    use crate::published_value::{
        observe_compact_sealed_file_graph_with_bzl_callables,
        observe_compact_sealed_file_graph_with_configured_callables,
    };

    fn prove_owner(owner: &FunctionEvaluationOwner, budget: &mut WitnessBudget) -> Result<[u8; 32]> {
        let mut wire = WitnessWriter::new(budget, b"test-exact-callable-owner")?;
        wire.tag(match owner.domain() {
            FunctionOwnerDomain::BzlLoad => 0,
            FunctionOwnerDomain::ConfiguredRule => 1,
            FunctionOwnerDomain::ConfiguredAspect => return Err(WitnessError::Unsupported),
        })?;
        for part in [owner.stable_key(), owner.input_validity()] {
            wire.tag(part.as_any().downcast_ref::<Owner>().ok_or(WitnessError::Invalid)?.0)?;
        }
        Ok(wire.finish())
    }
    fn prove_source(source: &CallableSourceAuthority, budget: &mut WitnessBudget) -> Result<[u8; 32]> {
        let mut wire = WitnessWriter::new(budget, b"test-exact-callable-source")?;
        wire.label(&source.data().root.label)?;
        wire.bytes(&source.data().reachable[0].source_digest)?;
        Ok(wire.finish())
    }
    let shape = Shape {
        domain: FunctionOwnerDomain::ConfiguredRule, owner: 1, source: 1,
        access: CallableGlobalAccess::Read, exported: false, repeated: true,
        reverse_names: false, defaulted: false, intrinsic_version: 1, frozen_capture: true,
    };
    let root = fixture(shape.clone());
    let equal = fixture(shape.clone());
    let foreign = fixture(Shape { owner: 2, ..shape.clone() });
    let changed_source = fixture(Shape { source: 2, ..shape.clone() });
    let changed_alias = fixture(Shape { repeated: false, ..shape.clone() });
    let exported = fixture(Shape { exported: true, ..shape.clone() });
    let aspect = fixture(Shape { domain: FunctionOwnerDomain::ConfiguredAspect, ..shape.clone() });
    let bzl = fixture(Shape { domain: FunctionOwnerDomain::BzlLoad, ..shape });
    let ample = (1 << 16, 1 << 20);
    let mut configured_calls = 0usize;
    let mut run = |roots: &[&PublishedValueRef], offer: (usize, usize), owner_refusal: bool, source_refusal: bool| {
        let mut budget = WitnessBudget::new(offer.0, offer.1);
        let result = observe_compact_sealed_file_graph_with_configured_callables(
            roots, &mut budget, 32, 32, 256 << 10,
            |_, _| panic!("no File in callable fixture"),
            |owner, budget, scratch| {
                if owner.domain() == FunctionOwnerDomain::ConfiguredRule {
                    configured_calls += 1;
                    assert!(scratch > 0 && scratch < 256 << 10);
                    if owner_refusal { return Err(WitnessError::Invalid); }
                }
                prove_owner(owner, budget)
            },
            |source, budget| {
                if source_refusal { return Err(WitnessError::Unsupported); }
                prove_source(source, budget)
            },
            &mut |_| {},
        );
        let left = budget.remaining();
        (result, (offer.0 - left.0, offer.1 - left.1))
    };
    let mut old_budget = WitnessBudget::new(ample.0, ample.1);
    let old = observe_compact_sealed_file_graph_with_bzl_callables(
        &[&bzl], &mut old_budget, 32, 32, 256 << 10,
        |_, _| panic!("no File in callable fixture"), prove_owner, prove_source, &mut |_| {},
    );
    let old_left = old_budget.remaining();
    assert_eq!(run(&[&bzl], ample, false, false), (old, (ample.0-old_left.0, ample.1-old_left.1)));
    assert!(old.is_ok());
    let (same, _) = run(&[&root, &root], ample, false, false);
    let (same_alternate, spent) = run(&[&root, &equal], ample, false, false);
    assert!(same.is_ok());
    assert_eq!(same, same_alternate);
    assert_eq!(run(&[&root, &equal], spent, false, false).0, same);
    for offer in [(spent.0 - 1, spent.1), (spent.0, spent.1 - 1)] {
        assert_eq!(run(&[&root, &equal], offer, false, false).0, Err(WitnessError::Limit));
    }
    for wrong in [&foreign, &changed_source, &changed_alias] {
        assert_eq!(run(&[&root, wrong], ample, false, false).0, Err(WitnessError::Unsupported));
    }
    assert_eq!(run(&[&root], ample, true, false).0, Err(WitnessError::Invalid));
    assert_eq!(run(&[&root], ample, false, true).0, Err(WitnessError::Unsupported));
    assert_eq!(run(&[&exported], ample, false, false).0, Err(WitnessError::Unsupported));
    assert_eq!(run(&[&aspect], ample, false, false).0, Err(WitnessError::Unsupported));
    drop(run);
    assert!(configured_calls > 0);

    use crate::published_value::{AuthoredFileDepset, ClosedRecipeWorkspace};
    use crate::{AnalysisValue, ArgsDirectoryContext, ArgsExpansionError, RetainedArgsInputs,
        RetainedArgsMapper, RetainedArgCall, RetainedVectorArg, RetainedVectorOptions,
        RetainedVectorSource, RuntimeMapper};
    #[derive(Debug)]
    struct NoEvaluation;
    impl RuntimeMapper for NoEvaluation {
        fn map_batch(&self, _: &[AnalysisValue], _: &dyn ArgsDirectoryContext)
            -> std::result::Result<Vec<compact_str::CompactString>, ArgsExpansionError> {
            panic!("retained callable proof must not evaluate the mapper")
        }
    }
    let mapped = |value: &PublishedValueRef| RetainedArgCall::AddAll(RetainedVectorArg::new(
        RetainedVectorSource::Mapped {
            inputs: RetainedArgsInputs::Sequence(Arc::from([AnalysisValue::string("operand")])),
            mapper: RetainedArgsMapper::from_published(value.clone(), Arc::new(NoEvaluation)).unwrap(),
            registration_location: Some("exact.bzl:3".into()),
        },
        RetainedVectorOptions {
            arg_name: None, format_each: None, before_each: None, join_with: None,
            format_joined: None, omit_if_empty: true, uniquify: false,
            expand_directories: false, terminate_with: None,
        },
    ));
    let trial = |value: &PublishedValueRef, offer: (usize, usize)| {
        let call = mapped(value);
        let mut budget = WitnessBudget::new(offer.0, offer.1);
        let result = (|| {
            let mut workspace = ClosedRecipeWorkspace::new(&mut budget, 32, 32, 256 << 10)?;
            let result = workspace.prove_observed_with_configured_callables(
                &[&root], &[AuthoredFileDepset::MappedCall(&call)],
                |_, _| panic!("no File in callable fixture"),
                |owner, budget, scratch| {
                    assert!(scratch > 0 && scratch < 256 << 10);
                    prove_owner(owner, budget)
                }, prove_source, &mut |_| {},
            );
            assert!(workspace.registry_empty_for_test());
            result
        })();
        let left = budget.remaining();
        (result, (offer.0 - left.0, offer.1 - left.1))
    };
    let (same, _) = trial(&root, ample);
    let (alternate, spent) = trial(&equal, ample);
    assert!(same.is_ok());
    assert_eq!(same, alternate);
    assert_eq!(trial(&equal, spent).0, alternate);
    for offer in [(spent.0 - 1, spent.1), (spent.0, spent.1 - 1)] {
        assert_eq!(trial(&equal, offer).0, Err(WitnessError::Limit));
    }
    for wrong in [&foreign, &changed_source, &changed_alias] {
        assert_eq!(trial(wrong, ample).0, Err(WitnessError::Unsupported));
    }
}
