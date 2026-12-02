//! Real declaration storage and positive completion, never padded main witnesses.
use super::*;
use crate::published_value::builder::owner_accounting::owner_completion::SETUP_WORK;
use crate::published_value::builder::owner_accounting::owner_completion::completion_read_work;
use crate::published_value::builder::owner_accounting::owner_completion::completion_scratch_bytes;

#[derive(Debug, Allocative)]
struct Opaque {
    tag: u8,
    owners: Vec<FunctionEvaluationOwner>,
    arenas: Vec<PublishedValueArena>,
    shared: Vec<SharedPublicationInput>,
}
impl StructuralFunctionOwnerPart for Opaque {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn eq_part(&self, other: &dyn StructuralFunctionOwnerPart) -> bool {
        other.as_any().downcast_ref::<Self>().is_some_and(|p| {
            self.tag == p.tag
                && self.owners == p.owners
                && self
                    .arenas
                    .iter()
                    .map(PublishedValueArena::identity)
                    .eq(p.arenas.iter().map(PublishedValueArena::identity))
                && self
                    .shared
                    .iter()
                    .map(SharedPublicationInput::storage_identity)
                    .eq(p
                        .shared
                        .iter()
                        .map(SharedPublicationInput::storage_identity))
        })
    }
    fn hash_part(&self, h: &mut dyn Hasher) {
        h.write_u8(self.tag);
    }
    fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.owners.capacity() * std::mem::size_of::<FunctionEvaluationOwner>()
            + self.arenas.capacity() * std::mem::size_of::<PublishedValueArena>()
            + self.shared.capacity() * std::mem::size_of::<SharedPublicationInput>()
    }
    // Deliberately use the legitimate default opaque visits1: R must cover cells.
    fn retained_owners(&self) -> &[FunctionEvaluationOwner] {
        &self.owners
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &self.arenas
    }
    fn shared_inputs(&self) -> &[SharedPublicationInput] {
        &self.shared
    }
}
fn part(
    tag: u8,
    owners: Vec<FunctionEvaluationOwner>,
    arenas: Vec<PublishedValueArena>,
    shared: Vec<SharedPublicationInput>,
) -> Arc<Opaque> {
    Arc::new(Opaque {
        tag,
        owners,
        arenas,
        shared,
    })
}
fn empty(tag: u8) -> Arc<Opaque> {
    part(tag, vec![], vec![], vec![])
}
fn owner(tag: u8) -> FunctionEvaluationOwner {
    FunctionEvaluationOwner::new(FunctionOwnerDomain::ConfiguredRule, empty(tag), empty(tag))
        .unwrap()
}
#[derive(Debug)]
struct Bindings {
    imports: Vec<PublishedValueArena>,
    roots: usize,
}
impl PublishedOriginalBinding for Bindings {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn root_count(&self) -> usize {
        self.roots
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &self.imports
    }
}
fn finish_builder(b: PublishedValueArenaBuilder) -> PublishedValueArena {
    let originals = Arc::new(Bindings {
        imports: b.imports().to_vec(),
        roots: 0,
    });
    b.seal(originals).unwrap()
}
fn arena(edges: usize) -> PublishedValueArena {
    let mut b = PublishedValueArenaBuilder::new();
    let id = b.reserve().unwrap();
    b.set_node(id, PublishedNode::Cell { contents: None })
        .unwrap();
    b.append_edges(&vec![PublishedEdge::Local(id); edges])
        .unwrap();
    let arena = finish_builder(b);
    assert_eq!(arena.0.local_shape.visits, edges + 2);
    arena
}

#[test]
fn owner_and_seal_count_the_same_feature_body_once_across_arenas() {
    use crate::AnalysisValue;
    use crate::published_value::builder::feature_proof::basic_tests::features;
    let make_arena = |value: AnalysisValue| {
        let mut builder = PublishedValueArenaBuilder::new();
        let atom = builder.native_atom(value).unwrap();
        let (_, model_visits) = atom.feature_model_backing().unwrap();
        let id = builder.reserve().unwrap();
        builder.set_node(id, PublishedNode::Native(atom)).unwrap();
        builder
            .set_original_slot(id, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let originals = Arc::new(Bindings {
            imports: Vec::new(),
            roots: 1,
        });
        (builder.seal(originals).unwrap(), model_visits)
    };
    let model = features("feature".into());
    let (first, model_visits) = make_arena(AnalysisValue::cc_toolchain_features(model.clone()));
    let configured = |model: crate::cc_features::CcToolchainFeatures| {
        AnalysisValue::cc_feature_configuration(model.configure_features(vec![]).unwrap())
    };
    let shared = make_arena(configured(model)).0;
    let separate = make_arena(configured(features("feature".into()))).0;
    let mut draft = PublishedValueArenaBuilder::new();
    draft.charge_visit().unwrap();
    draft.audit_arena_closure(&first, 0).unwrap();
    draft.audit_arena_closure(&shared, 0).unwrap();
    let retained = draft.owner_draft_shape();
    assert_eq!(retained.visits, 1);
    assert!(draft.charged_visits() > retained.visits);
    let memo_bytes = draft.retained_backings.scratch_bytes;
    assert!(memo_bytes > 0);
    assert_eq!(draft.intrinsic_shape().bytes - retained.bytes, memo_bytes);
    let composed_owner = |second| {
        FunctionEvaluationOwner::new(
            FunctionOwnerDomain::ConfiguredRule,
            part(1, vec![], vec![first.clone(), second], vec![]),
            empty(2),
        )
        .unwrap()
    };
    let composed_seal = |second| {
        let mut builder = PublishedValueArenaBuilder::new();
        builder.import(first.clone()).unwrap();
        builder.import(second).unwrap();
        finish_builder(builder)
    };
    assert_eq!(
        composed_owner(shared.clone()).retained_shape().visits + model_visits,
        composed_owner(separate.clone()).retained_shape().visits,
    );
    assert_eq!(
        composed_seal(shared).shape().visits + model_visits,
        composed_seal(separate).shape().visits,
    );
}
fn raw_audit(
    a: &dyn StructuralFunctionOwnerPart,
    b: &dyn StructuralFunctionOwnerPart,
) -> PublishedValueArenaBuilder {
    let mut audit = PublishedValueArenaBuilder::new_strict_shared_audit();
    // Complete part bodies are real. OwnerData's extra byte-only header cannot
    // affect this independent old work/visits oracle; no OwnerData is allocated.
    for p in [a, b] {
        let s = p.retained_shape();
        audit
            .charge_storage(crate::DepsetStorageCharge {
                nodes: s.nodes,
                edges: s.edges,
                bytes: s.bytes,
                visits: s.visits,
            })
            .unwrap();
        audit.observe_depth(s.depth).unwrap();
    }
    for p in [a, b] {
        for input in p.shared_inputs() {
            audit.audit_shared_input(input, 1).unwrap();
        }
        for owner in p.retained_owners() {
            audit.audit_owner_shape_at_depth(owner, 1).unwrap();
        }
        for arena in p.imported_arenas() {
            audit.audit_arena_closure(arena, 1).unwrap();
        }
    }
    audit
}

#[test]
fn genuine_alias_storage_old_work_total_refuses_and_positive_constructor_retains_all_facts() {
    let alias_count = NODE_LIMIT / 3;
    let imported_visits = RETAINED_FACT_LIMIT - alias_count - 5;
    let prior = arena(imported_visits - 2);
    let prior_weak = Arc::downgrade(&prior.0);
    let child = owner(1);
    let child_guard = child.clone();
    let a = part(2, vec![child; alias_count], vec![], vec![]);
    let b = part(3, vec![], vec![prior], vec![]);
    assert_eq!(
        (a.retained_shape().visits, b.retained_shape().visits),
        (1, 1)
    );
    let mut raw = raw_audit(&*a, &*b);
    assert_eq!(
        (
            raw.charged_visits(),
            raw.visits,
            raw.import_visits,
            raw.owner_payload.visits
        ),
        (alias_count + 4, alias_count + 6, imported_visits, 2)
    );
    assert_eq!(
        raw.complete_shape().unwrap().visits,
        RETAINED_FACT_LIMIT + 1
    );
    assert!(raw.import_visits + raw.owner_payload.visits < RETAINED_FACT_LIMIT);
    let before = raw.charged_visits();
    let added = SETUP_WORK
        + completion_read_work(raw.owner_seen.capacity(), raw.shared_seen.capacity(), 1, 0)
            .unwrap();
    let completion = raw.complete_owner_shape(&*a, &*b, 2).unwrap();
    assert_eq!(completion.declaration_references, alias_count + 1);
    assert_eq!(completion.shape.visits, RETAINED_FACT_LIMIT);
    assert_eq!(raw.charged_visits(), before + added);
    assert_eq!(raw.certified_shared_visits, 0);
    let weak = (Arc::downgrade(&a), Arc::downgrade(&b));
    drop(raw);
    let actual = FunctionEvaluationOwner::new(FunctionOwnerDomain::ConfiguredRule, a, b).unwrap();
    assert_eq!(actual.intrinsic_shape().visits, 2);
    assert_eq!(actual.retained_shape().visits, RETAINED_FACT_LIMIT);
    assert!(actual.retained_shape().bytes < BYTE_LIMIT);
    let mut consumer = PublishedValueArenaBuilder::new();
    consumer.audit_owner_shape(&actual).unwrap();
    assert_eq!(consumer.import_visits, imported_visits);
    drop(actual);
    assert!(weak.0.upgrade().is_some() && prior_weak.upgrade().is_some());
    drop(consumer);
    assert!(weak.0.upgrade().is_none() && weak.1.upgrade().is_none());
    assert!(prior_weak.upgrade().is_none());
    assert_eq!(child_guard.intrinsic_shape().visits, 2);
    drop(child_guard);
}

#[path = "owner_completion_tests/boundaries.rs"]
mod boundaries;
#[path = "owner_completion_tests/coverage.rs"]
mod coverage;

#[path = "owner_completion_meter_tests.rs"]
mod meter_tests;
