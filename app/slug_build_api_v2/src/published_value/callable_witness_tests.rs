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
