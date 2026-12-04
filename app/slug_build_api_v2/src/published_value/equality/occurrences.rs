//! Compare actual frozen aliases independently of descriptor traversal.
use std::num::NonZeroUsize;

use fxhash::FxHashMap;
use fxhash::FxHashSet;

use super::*;

type NodeKey = (usize, u32);

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum OccurrenceKey {
    Frozen(NonZeroUsize),
    Synthetic(NodeKey),
}

#[derive(Default)]
enum OccurrenceSlots {
    #[default]
    Anchors,
    Decoded(Box<[Option<NonZeroUsize>]>),
    Synthetic,
}

#[derive(Default)]
struct Occurrences {
    // Owning arena keys keep the addresses valid across all roots in this comparison.
    arenas: FxHashMap<PublishedArenaIdentity, OccurrenceSlots>,
    decoded_slots: usize,
    decode_work: usize,
}

impl Occurrences {
    fn key(&mut self, value: &PublishedValueRef) -> Result<OccurrenceKey, ()> {
        let Some(slot) = value.original_slot() else {
            return Ok(OccurrenceKey::Synthetic(value.key()));
        };
        let arena = value.arena();
        let original = arena.originals();
        let slots = self.arenas.entry(arena.identity()).or_default();
        if matches!(slots, OccurrenceSlots::Anchors) {
            if let Some(key) = original.anchored_occurrence(slot) {
                return Ok(OccurrenceKey::Frozen(key));
            }
            let next = self
                .decoded_slots
                .checked_add(original.root_count())
                .ok_or(())?;
            if next > RETAINED_FACT_LIMIT {
                return Err(());
            }
            let spend = |work: &mut usize, amount| {
                *work = work
                    .checked_add(amount)
                    .filter(|total| *total <= 8 * RETAINED_FACT_LIMIT)
                    .ok_or(PublishedValueError::Limit("compared original occurrences"))?;
                Ok(())
            };
            spend(
                &mut self.decode_work,
                arena.local_nodes().len() + original.root_count(),
            )
            .map_err(|_| ())?;
            *slots = match original
                .decode_occurrences(arena, &mut |amount| spend(&mut self.decode_work, amount))
                .map_err(|_| ())?
            {
                Some(decoded) if decoded.len() == original.root_count() => {
                    self.decoded_slots = next;
                    OccurrenceSlots::Decoded(decoded)
                }
                Some(_) => return Err(()),
                None => OccurrenceSlots::Synthetic,
            };
        }
        match slots {
            OccurrenceSlots::Anchors => unreachable!(),
            OccurrenceSlots::Decoded(values) => values
                .get(slot.index())
                .copied()
                .flatten()
                .map(OccurrenceKey::Frozen)
                .ok_or(()),
            OccurrenceSlots::Synthetic => Ok(OccurrenceKey::Synthetic(value.key())),
        }
    }
}

#[derive(Default)]
pub(crate) struct OriginalComparison {
    left: Occurrences,
    right: Occurrences,
    left_to_right: FxHashMap<OccurrenceKey, OccurrenceKey>,
    right_to_left: FxHashMap<OccurrenceKey, OccurrenceKey>,
    descriptors: FxHashSet<(NodeKey, NodeKey)>,
}

impl OriginalComparison {
    pub(crate) fn enter(
        &mut self,
        left: &PublishedValueRef,
        right: &PublishedValueRef,
    ) -> Result<bool, ()> {
        let left_key = self.left.key(left)?;
        let right_key = self.right.key(right)?;
        let new_pair = if let Some(prior) = self.left_to_right.get(&left_key) {
            if *prior != right_key {
                return Err(());
            }
            false
        } else {
            if self.left_to_right.len() >= RETAINED_FACT_LIMIT
                || self.right_to_left.contains_key(&right_key)
            {
                return Err(());
            }
            self.left_to_right.insert(left_key, right_key);
            self.right_to_left.insert(right_key, left_key);
            true
        };
        if matches!(
            (left_key, right_key),
            (OccurrenceKey::Synthetic(_), OccurrenceKey::Synthetic(_))
        ) {
            return Ok(new_pair);
        }
        // One actual object may have several certified descriptions across
        // arenas. Compare each pair of descriptions even when its alias pair
        // was already established through another edge.
        let pair = (left.key(), right.key());
        if self.descriptors.contains(&pair) {
            return Ok(false);
        }
        if self.descriptors.len() >= RETAINED_FACT_LIMIT {
            return Err(());
        }
        self.descriptors.insert(pair);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Binding {
        slots: &'static [usize],
        imports: Vec<PublishedValueArena>,
    }

    impl PublishedOriginalBinding for Binding {
        fn as_any(&self) -> &dyn Any {
            self
        }

        fn root_count(&self) -> usize {
            self.slots.len()
        }

        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &self.imports
        }

        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            self.slots
                .get(slot.index())
                .copied()
                .and_then(NonZeroUsize::new)
        }
    }

    fn append(builder: &mut PublishedValueArenaBuilder, row: PublishedNode) -> PublishedNodeId {
        let id = builder.reserve().unwrap();
        builder.set_node(id, row).unwrap();
        builder
            .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
        id
    }

    fn integer(builder: &mut PublishedValueArenaBuilder, value: i64) -> PublishedNodeId {
        let atom = builder
            .native_atom(crate::AnalysisValue::integer(value))
            .unwrap();
        append(builder, PublishedNode::Native(atom))
    }

    fn seal(builder: PublishedValueArenaBuilder, slots: &'static [usize]) -> PublishedValueArena {
        let imports = builder.imports().to_vec();
        builder.seal(Arc::new(Binding { slots, imports })).unwrap()
    }

    fn mixed(imported_payload: i64) -> PublishedValueRef {
        let mut donor = PublishedValueArenaBuilder::new();
        let remote = integer(&mut donor, imported_payload);
        let donor = seal(donor, &[2]);
        let mut draft = PublishedValueArenaBuilder::new();
        let arena = draft.import(donor).unwrap();
        let local = integer(&mut draft, 7);
        let edges = draft
            .append_edges(&[
                PublishedEdge::Local(local),
                PublishedEdge::Imported {
                    arena,
                    node: remote,
                },
            ])
            .unwrap();
        let root = append(&mut draft, PublishedNode::List(edges));
        seal(draft, &[2, 1]).value(root).unwrap()
    }

    fn local(split: bool) -> PublishedValueRef {
        let mut draft = PublishedValueArenaBuilder::new();
        let first = integer(&mut draft, 7);
        let second = if split { integer(&mut draft, 7) } else { first };
        let edges = draft
            .append_edges(&[PublishedEdge::Local(first), PublishedEdge::Local(second)])
            .unwrap();
        let root = append(&mut draft, PublishedNode::List(edges));
        seal(draft, if split { &[4, 5, 3] } else { &[4, 3] })
            .value(root)
            .unwrap()
    }

    #[test]
    fn same_frozen_value_across_imports_keeps_aliases_and_checks_both_descriptors() {
        let reused = mixed(7);
        let shared = local(false);
        assert!(reused.publication_eq(&shared));
        assert!(shared.publication_eq(&reused));
        assert!(!reused.publication_eq(&local(true)));
        assert!(!mixed(8).publication_eq(&shared));
    }
}
