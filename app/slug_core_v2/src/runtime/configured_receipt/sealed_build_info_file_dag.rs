//! Bounded BuildInfo File DAGs with original and native backing coordinates.

use std::ops::Range;
use std::sync::Arc;

use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueIdentity;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptValue;
use starlark_map::small_map::SmallMap;

use super::ArtifactRole;
use super::BuildInfoRefusal;
use super::File;
use super::MAX_MEMBERS;
use super::NATIVE_LEAF;
use super::Originals;
use super::Written;
use super::artifact;
use super::descriptor_error;
use super::order_tag;
use super::original_ordinal;
use super::read_file;

const MAX_NODES: usize = MAX_MEMBERS + 1;

#[derive(Clone)]
enum Node {
    Sealed(PublishedValueRef),
    Native(AnalysisDepset),
}

impl Node {
    fn key(&self) -> Key {
        match self {
            Self::Sealed(value) => Key::Sealed(value.identity()),
            Self::Native(set) => Key::Native(set.node_identity()),
        }
    }
}

#[derive(Eq, PartialEq, Hash)]
enum Key {
    Sealed(PublishedValueIdentity),
    Native(AnalysisDepsetNodeIdentity),
}

enum Definition {
    Pending(Node),
    Complete {
        coordinates: [u32; 7],
        slots: Range<usize>,
    },
}

enum Slot {
    File(File),
    Child(u32),
}

type Definitions = SmallMap<Key, Definition>;

pub(super) struct FileDag {
    definitions: Definitions,
    slots: Vec<Slot>,
}

impl FileDag {
    pub(super) fn scratch_bytes() -> Option<usize> {
        Definitions::storage_bytes_for_capacity(MAX_NODES)?
            .checked_add(MAX_MEMBERS * std::mem::size_of::<Slot>())
    }

    fn register(&mut self, node: Node) -> u32 {
        let key = node.key();
        if let Some(id) = self.definitions.get_index_of(&key) {
            return id as u32;
        }
        let id = self.definitions.len();
        // Each non-root definition consumes an already admitted successor.
        assert!(id < MAX_NODES);
        self.definitions.insert(key, Definition::Pending(node));
        id as u32
    }

    fn admit_successors(
        &self,
        originals: &mut Originals,
        count: usize,
        refusal: &mut BuildInfoRefusal,
    ) -> bool {
        *refusal = BuildInfoRefusal::CompileDataMembers;
        if count > MAX_MEMBERS - self.slots.len() {
            return false;
        }
        *refusal = BuildInfoRefusal::CompileDataWork;
        originals.build_info.probe(count + 1)
    }

    pub(super) fn capture(
        originals: &mut Originals,
        root: &PublishedValueRef,
        [root_original, root_occurrence, root_backing]: [u32; 3],
        refusal: &mut BuildInfoRefusal,
    ) -> Result<Option<Self>, GraphReceiptError> {
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(MAX_MEMBERS)
            .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        if slots.capacity() > MAX_MEMBERS {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
        }
        let mut dag = Self {
            definitions: Definitions::with_capacity(MAX_NODES),
            slots,
        };
        dag.register(Node::Sealed(root.clone()));
        let mut index = 0;
        while let Some((_, Definition::Pending(node))) = dag.definitions.get_index(index) {
            *refusal = BuildInfoRefusal::CompileDataDag;
            let node = node.clone();
            let start = dag.slots.len();
            let coordinates = match &node {
                Node::Sealed(value) => {
                    // The outer frame admitted the same immutable root and
                    // its alias coordinates before choosing the DAG lane.
                    let original = if index == 0 {
                        root_original
                    } else {
                        admit!(original_ordinal(originals, value)?)
                    };
                    let root_ids = (index == 0).then_some([root_occurrence, root_backing]);
                    match value.node() {
                        PublishedNode::Depset(set) => {
                            let coordinates = admit!(coordinates(
                                originals,
                                1,
                                original,
                                None,
                                &set.occurrence,
                                set.order,
                                set.depth,
                                set.element_type,
                                root_ids,
                            ));
                            let arena = value.arena();
                            let inputs = arena.depset_inputs(set).map_err(descriptor_error)?;
                            if !dag.admit_successors(originals, inputs.len(), refusal) {
                                return Ok(None);
                            }
                            for input in inputs.iter() {
                                let child =
                                    arena.resolve(input.edge()).map_err(descriptor_error)?;
                                let slot = if input.is_transitive() {
                                    Slot::Child(dag.register(Node::Sealed(child)))
                                } else {
                                    *refusal = BuildInfoRefusal::CompileDataDag;
                                    Slot::File(admit!(read_file(
                                        originals,
                                        &child,
                                        ArtifactRole::CompileData,
                                        false
                                    )?))
                                };
                                dag.slots.push(slot);
                            }
                            coordinates
                        }
                        PublishedNode::Native(atom) if atom.value().original_origin().is_none() => {
                            let AnalysisValueKind::Depset(set) = atom.value().kind() else {
                                return Ok(None);
                            };
                            admit!(dag.capture_native(originals, set, original, root_ids, refusal)?)
                        }
                        _ => return Ok(None),
                    }
                }
                Node::Native(set) => {
                    admit!(dag.capture_native(originals, set, NATIVE_LEAF, None, refusal)?)
                }
            };
            let definition = dag
                .definitions
                .get_mut(&node.key())
                .expect("registered definition");
            *definition = Definition::Complete {
                coordinates,
                slots: start..dag.slots.len(),
            };
            index += 1;
        }
        Ok(Some(dag))
    }

    fn capture_native(
        &mut self,
        originals: &mut Originals,
        set: &AnalysisDepset,
        original: u32,
        root_ids: Option<[u32; 2]>,
        refusal: &mut BuildInfoRefusal,
    ) -> Result<Option<[u32; 7]>, GraphReceiptError> {
        let representation = if original == NATIVE_LEAF { 3 } else { 2 };
        let coordinates = admit!(coordinates(
            originals,
            representation,
            original,
            Some(set.node_identity()),
            &set.occurrence(),
            set.order(),
            set.depth(),
            set.element_type(),
            root_ids,
        ));
        let successors = set.successors();
        if !self.admit_successors(originals, successors.len(), refusal) {
            return Ok(None);
        }
        *refusal = BuildInfoRefusal::CompileDataDag;
        for successor in successors {
            let slot = match successor {
                AnalysisDepsetSuccessor::Direct(value) => Slot::File(File {
                    occurrence: NATIVE_LEAF,
                    artifact: Some(admit!(artifact(value, ArtifactRole::CompileData))),
                }),
                AnalysisDepsetSuccessor::Transitive(child) => {
                    Slot::Child(self.register(Node::Native(child)))
                }
            };
            self.slots.push(slot);
        }
        Ok(Some(coordinates))
    }

    pub(super) fn write(
        &self,
        value: GraphReceiptValue<'_>,
        mut configuration_id: impl FnMut(&Arc<[u8]>) -> Result<u32, GraphReceiptError>,
    ) -> Written {
        value.sequence(self.definitions.len(), |items| {
            for (_, definition) in self.definitions.iter() {
                let Definition::Complete { coordinates, slots } = definition else {
                    unreachable!("completed BuildInfo File DAG");
                };
                items.item(|value| {
                    value.record(1, |row| {
                        let coordinates = coordinates.map(u32::to_be_bytes);
                        row.field(1, |value| value.bytes(coordinates.as_flattened()))?;
                        row.field(2, |value| {
                            let slots = &self.slots[slots.clone()];
                            value.sequence(slots.len(), |items| {
                                for slot in slots {
                                    items.item(|value| match slot {
                                        // An admitted File is a byte value or a platform-bearing
                                        // sequence. Child definitions are u32 references.
                                        Slot::File(file) => {
                                            file.write(value, &mut configuration_id)
                                        }
                                        Slot::Child(index) => value.u32(*index),
                                    })?;
                                }
                                Ok(())
                            })
                        })
                    })
                })?;
            }
            Ok(())
        })
    }
}

fn coordinates(
    originals: &mut Originals,
    representation: u32,
    original: u32,
    backing: Option<AnalysisDepsetNodeIdentity>,
    occurrence: &AnalysisDepsetOccurrence,
    order: DepsetOrder,
    depth: usize,
    kind: AnalysisValueType,
    root_ids: Option<[u32; 2]>,
) -> Option<[u32; 7]> {
    let kind = match kind {
        AnalysisValueType::Empty => 0,
        AnalysisValueType::Artifact => 1,
        _ => return None,
    };
    let [occurrence, backing] = match root_ids {
        Some(ids) => ids,
        None => {
            let backing = match backing {
                Some(backing) => originals.file_node_ordinal(backing)?,
                None => NATIVE_LEAF,
            };
            [originals.depset_ordinal(occurrence)?, backing]
        }
    };
    Some([
        representation,
        original,
        backing,
        occurrence,
        order_tag(order),
        u32::try_from(depth).ok()?,
        kind,
    ])
}

#[cfg(test)]
#[test]
fn file_dag_keeps_the_prepaid_root_and_pays_each_new_child_alias() {
    use std::num::NonZeroUsize;

    use slug_build_api_v2::AnalysisArtifact;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::published_value::PublishedDepsetInput;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_identity_v2::CanonicalLabel;

    #[derive(Debug)]
    struct OriginalsBinding;
    impl PublishedOriginalBinding for OriginalsBinding {
        fn as_any(&self) -> &dyn std::any::Any { self }
        fn root_count(&self) -> usize { 3 }
        fn imported_arenas(&self) -> &[PublishedValueArena] { &[] }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            NonZeroUsize::new(slot.index() + 1)
        }
    }

    let root_occurrence = AnalysisDepsetOccurrence::new();
    let mut draft = PublishedValueArenaBuilder::new();
    let [root, child, leaf] = std::array::from_fn(|_| draft.reserve().unwrap());
    let artifact = AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//src:input").unwrap(),
    ));
    let atom = draft.native_atom(artifact).unwrap();
    draft.set_node(leaf, PublishedNode::Native(atom)).unwrap();
    for (id, depth, occurrence, input) in [
        (root, 1, root_occurrence.clone(), PublishedDepsetInput::transitive(PublishedEdge::Local(child))),
        (child, 0, AnalysisDepsetOccurrence::new(), PublishedDepsetInput::direct(PublishedEdge::Local(leaf))),
    ] {
        draft.set_depset(id, DepsetOrder::Default, AnalysisValueType::Artifact, depth, occurrence, &[input])
            .unwrap();
    }
    for id in [root, child, leaf] {
        draft.set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap()).unwrap();
    }
    let root = draft.seal(Arc::new(OriginalsBinding)).unwrap().value(root).unwrap();
    let capture = |work| {
        let mut originals = Originals::new().unwrap();
        let original = original_ordinal(&mut originals, &root).unwrap().unwrap();
        let occurrence = originals.depset_ordinal(&root_occurrence).unwrap();
        let remaining = originals.resolver.remaining_work();
        originals.resolver.charge_terminal_work(remaining - work).unwrap();
        let mut refusal = BuildInfoRefusal::Schema;
        let graph = originals.try_capture(|originals| FileDag::capture(
            originals, &root, [original, occurrence, NATIVE_LEAF], &mut refusal,
        )).unwrap();
        let rows = graph.as_ref().map(|dag| {
            [0, 1].map(|index| {
                let (_, Definition::Complete { coordinates, .. }) = dag.definitions.get_index(index).unwrap()
                    else { panic!("expected a complete File definition") };
                *coordinates
            })
        });
        (rows, originals.resolver.remaining_work(), originals.ordinal_checkpoint().frozen)
    };
    let (ample, remaining, count) = capture(16);
    assert_eq!(ample.unwrap().map(|row| [row[1], row[3]]), [[0, 0], [1, 1]]);
    assert_eq!((remaining, count), (14, 3));
    assert_eq!(capture(2), (ample, 0, 3));
    assert_eq!(capture(1), (None, 0, 1));
}
