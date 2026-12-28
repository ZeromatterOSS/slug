//! Keep frozen anchors for roots that need independent identity or cannot be
//! recovered from an earlier root's exact children.
use std::cell::Cell;
use std::mem::size_of;
use std::num::NonZeroU16;
use std::ops::Range;

use slug_build_api_v2::published_value::*;
use slug_loading_v2::provider::StarlarkDepset;
use slug_loading_v2::provider::StarlarkDepsetSuccessorGen as Successor;
use starlark::eval::ExecutionLimit;
use starlark::values::FrozenValue;
use starlark::values::OwnedFrozenValue;
use starlark::values::UnpackValue;
use starlark::values::Value;
use starlark::values::ValueLike;
use starlark::values::dict::DictRef;
use starlark::values::list::ListRef;
use starlark::values::set::SetRef;
use starlark::values::structs::StructRef;
use starlark::values::tuple::TupleRef;
use starlark_map::unordered_map::UnorderedMap;

const BLOCK_SIZE: usize = u64::BITS as usize;

#[derive(Default)]
pub(crate) struct RootLayout {
    omitted: usize,
    blocks: Box<[RootBlock]>,
    // Only regional placement uses sparse blocks and certifies slot order.
    sparse: bool,
}

#[derive(Debug, Eq, PartialEq)]
enum RootPosition {
    Anchor(usize),
    Omitted(usize),
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RootBlock {
    omitted: u64,
    preceding: u32,
    index: u32,
}

impl RootBlock {
    pub(crate) fn blocks_for(slot: usize) -> usize {
        slot / BLOCK_SIZE + 1
    }

    pub(crate) fn omit(blocks: &mut Vec<Self>, slot: usize) {
        let needed = Self::blocks_for(slot);
        if blocks.len() < needed {
            blocks.resize(needed, Self::default());
        }
        blocks[needed - 1].omitted |= 1 << (slot % BLOCK_SIZE);
    }

    fn omit_sparse(blocks: &mut Vec<Self>, slot: usize) {
        let index = (slot / BLOCK_SIZE) as u32;
        if let Some(block) = blocks.last_mut()
            && block.index == index
        {
            block.omitted |= 1 << (slot % BLOCK_SIZE);
        } else {
            blocks.push(Self {
                omitted: 1 << (slot % BLOCK_SIZE),
                index,
                ..Self::default()
            });
        }
    }
}

impl RootLayout {
    pub(crate) fn pack(
        blocks: Vec<RootBlock>,
        roots: &mut Vec<Value<'_>>,
        graph: &mut PublishedValueArenaBuilder,
    ) -> Result<Self, String> {
        Self::pack_with(blocks, roots, |visits, bytes| {
            for _ in 0..visits {
                graph.charge_visit().map_err(|e| e.to_string())?;
            }
            if bytes != 0 {
                graph.charge_bytes(bytes).map_err(|e| e.to_string())?;
            }
            Ok(())
        })
    }

    fn pack_with(
        mut blocks: Vec<RootBlock>,
        roots: &mut Vec<Value<'_>>,
        mut charge: impl FnMut(usize, usize) -> Result<(), String>,
    ) -> Result<Self, String> {
        let omitted = Self::prefix_omissions(&mut blocks, &mut charge)?;
        let bytes = blocks.len() * size_of::<RootBlock>();
        if omitted <= blocks.len() || omitted * size_of::<Value<'_>>() <= bytes {
            return Ok(Self::default());
        }
        charge(0, bytes)?;
        let layout = Self {
            omitted,
            blocks: blocks.into_boxed_slice(),
            sparse: false,
        };
        // The original producer charge prepaid each logical value encounter.
        // Filter the draft before allocating the tuple on the Starlark heap.
        let mut slots = 0..roots.len();
        roots.retain(|_| layout.anchor_index(slots.next().unwrap()).is_some());
        Ok(layout)
    }

    fn prefix_omissions(
        blocks: &mut [RootBlock],
        charge: &mut impl FnMut(usize, usize) -> Result<(), String>,
    ) -> Result<usize, String> {
        let mut omitted = 0;
        for block in blocks {
            charge(1, 0)?;
            block.preceding = omitted;
            omitted += block.omitted.count_ones();
        }
        Ok(omitted as usize)
    }

    pub(crate) fn root_count(&self, anchors: usize) -> usize {
        anchors + self.omitted
    }

    pub(crate) fn retained_records(&self, anchors: usize) -> usize {
        anchors + self.blocks.len()
    }

    pub(super) fn anchor_index(&self, slot: usize) -> Option<usize> {
        match self.position(slot) {
            RootPosition::Anchor(index) => Some(index),
            RootPosition::Omitted(_) => None,
        }
    }

    fn position(&self, slot: usize) -> RootPosition {
        let index = slot / BLOCK_SIZE;
        let block = if self.sparse {
            let end = self
                .blocks
                .partition_point(|block| block.index as usize <= index);
            let Some(ordinal) = end.checked_sub(1) else {
                return RootPosition::Anchor(slot);
            };
            let block = &self.blocks[ordinal];
            if block.index as usize != index {
                return RootPosition::Anchor(
                    slot - block.preceding as usize - block.omitted.count_ones() as usize,
                );
            }
            block
        } else {
            let Some(block) = self.blocks.get(index) else {
                return RootPosition::Anchor(slot - self.omitted);
            };
            block
        };
        let bit = 1u64 << (slot % BLOCK_SIZE);
        let omitted_before =
            block.preceding as usize + (block.omitted & (bit - 1)).count_ones() as usize;
        if block.omitted & bit == 0 {
            RootPosition::Anchor(slot - omitted_before)
        } else {
            RootPosition::Omitted(omitted_before)
        }
    }
}

#[cfg(test)]
#[test]
fn original_blocks_rank_anchors_and_omissions_across_gaps() {
    let omitted = [66, 67, 193];
    for sparse in [false, true] {
        let mut blocks = Vec::new();
        for slot in omitted {
            if sparse {
                RootBlock::omit_sparse(&mut blocks, slot);
            } else {
                RootBlock::omit(&mut blocks, slot);
            }
        }
        let layout = RootLayout {
            omitted: RootLayout::prefix_omissions(&mut blocks, &mut |_, _| Ok(())).unwrap(),
            sparse,
            blocks: blocks.into_boxed_slice(),
        };
        let mut anchor = 0;
        for slot in 0..260 {
            if let Some(rank) = omitted.iter().position(|omitted| *omitted == slot) {
                assert_eq!(layout.position(slot), RootPosition::Omitted(rank));
                assert_eq!(layout.anchor_index(slot), None);
            } else {
                assert_eq!(layout.position(slot), RootPosition::Anchor(anchor));
                assert_eq!(layout.anchor_index(slot), Some(anchor));
                anchor += 1;
            }
        }
        assert_eq!(layout.root_count(anchor), 260);
        assert_eq!(
            layout.retained_records(anchor),
            if sparse { 259 } else { 261 }
        );
    }
}

#[cfg(test)]
#[test]
fn receipt_slot_words_leave_large_payload_empty() {
    const OMITTED: usize = 1088;
    let (work, bytes) = PackedReceiptSlots::quote(OMITTED).unwrap();
    assert_eq!(work, 272);
    assert_eq!(
        bytes,
        272 * size_of::<u64>() + OMITTED * size_of::<FrozenValue>()
    );
    let mut slots = PackedReceiptSlots::try_new(OMITTED).unwrap();
    assert_eq!(slots.ranks.len(), 272);
    assert_eq!((slots.values.len(), slots.values.capacity()), (0, OMITTED));
    assert!(slots.occurrence(OMITTED - 1).is_none());
    let owned = OwnedFrozenValue::alloc("exact later slot");
    let frozen = owned.value().unpack_frozen().unwrap();
    slots.store(OMITTED - 1, frozen).unwrap();
    slots.store(0, frozen).unwrap();
    slots.store(OMITTED - 1, frozen).unwrap();
    assert!(slots.occurrence(OMITTED - 2).is_none());
    assert_eq!(
        slots.occurrence(OMITTED - 1).unwrap().occurrence_key(),
        frozen.occurrence_key()
    );
    assert_eq!(slots.values.len(), 2);
    assert_eq!(PackedReceiptSlots::quote(u16::MAX as usize + 1), None);
}

#[cfg(test)]
#[test]
fn original_prefix_rejects_conflicting_earlier_carriers() {
    use std::sync::Arc;

    use starlark::environment::Module;
    use starlark::values::tuple::AllocTuple;

    let module = Module::new();
    let text = "equal values from distinct frozen heaps";
    let left = OwnedFrozenValue::alloc(text);
    let right = OwnedFrozenValue::alloc(text);
    assert!(!left.value().ptr_eq(right.value()));
    let parent = |value: &OwnedFrozenValue| {
        module
            .heap()
            .alloc(AllocTuple([value.owned_value(module.frozen_heap())]))
    };
    module.set_extra_value(
        module
            .heap()
            .alloc(AllocTuple([parent(&left), parent(&right)])),
    );
    let roots = module.freeze().unwrap().owned_extra_value().unwrap();
    let mut graph = PublishedValueArenaBuilder::new();
    let first = graph.reserve().unwrap();
    let second = graph.reserve().unwrap();
    let child = graph.reserve().unwrap();
    let edges = graph.compact_edges(&[PublishedEdge::Local(child)]).unwrap();
    for parent in [first, second] {
        graph.set_node(parent, PublishedNode::Tuple(edges)).unwrap();
    }
    let leaf = graph.string_leaf(text).unwrap();
    graph.set_node(child, leaf).unwrap();
    for id in [first, second, child] {
        graph
            .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
    }
    let mut blocks = Vec::new();
    RootBlock::omit_sparse(&mut blocks, child.index());
    let layout = RootLayout {
        omitted: 1,
        blocks: blocks.into_boxed_slice(),
        sparse: true,
    };
    let originals =
        super::StarlarkPublishedOriginals::with_layout(roots, layout, Arc::new([])).unwrap();
    let arena = graph.seal(Arc::new(originals)).unwrap();
    let original = arena.value(child).unwrap();
    let mut replay = OriginalReplay::default();
    let mut initial_work = None;
    assert_eq!(
        replay
            .owned_root(&original, |work, _| {
                initial_work.get_or_insert(work);
                Ok(())
            })
            .unwrap_err()
            .message(),
        "publication child occurrence changed during freeze"
    );
    assert_eq!(initial_work, Some(1 + child.index() + 1));
    assert_eq!(replay.values.get(&arena.identity()).unwrap().slots.len(), 1);
    assert_eq!(
        replay
            .owned_root(&original, |_, _| unreachable!())
            .unwrap_err()
            .message(),
        "original carrier replay failed"
    );

    let mut receipt = SealedOccurrenceResolver::new(8, 1024, 16 << 10).unwrap();
    for _ in 0..2 {
        assert!(matches!(
            receipt.identify(&original),
            Err(PublishedValueError::Invalid("original occurrence bindings"))
        ));
    }
    assert!(
        receipt
            .identify(&arena.value(first).unwrap())
            .unwrap()
            .is_some()
    );
}

#[cfg(test)]
#[test]
fn receipt_original_prefix_keeps_paid_rows_on_work_refusal() {
    use std::sync::Arc;

    use starlark::environment::Module;
    use starlark::values::tuple::AllocTuple;

    const WORK: PublishedValueError =
        PublishedValueError::Limit("receipt original occurrence work");
    let module = Module::new();
    let early = OwnedFrozenValue::alloc("first original");
    let late = OwnedFrozenValue::alloc("later original");
    let parent = |value: &OwnedFrozenValue| {
        module
            .heap()
            .alloc(AllocTuple([value.owned_value(module.frozen_heap())]))
    };
    module.set_extra_value(
        module
            .heap()
            .alloc(AllocTuple([
                parent(&early),
                parent(&late),
                early.owned_value(module.frozen_heap()),
            ])),
    );
    let roots = module.freeze().unwrap().owned_extra_value().unwrap();
    let bind = || {
        let mut graph = PublishedValueArenaBuilder::new();
        let first = graph.reserve().unwrap();
        let first_child = graph.reserve().unwrap();
        let second = graph.reserve().unwrap();
        let second_child = graph.reserve().unwrap();
        let first_anchored = graph.reserve().unwrap();
        let leaf = graph.string_leaf("first original").unwrap();
        graph.set_node(first_anchored, leaf).unwrap();
        graph
            .set_original_slot(
                first_anchored,
                PublishedRootSlot::new(first_anchored.index()).unwrap(),
            )
            .unwrap();
        for (parent, child, text) in [
            (first, first_child, "first original"),
            (second, second_child, "later original"),
        ] {
            let edges = graph.compact_edges(&[PublishedEdge::Local(child)]).unwrap();
            graph.set_node(parent, PublishedNode::Tuple(edges)).unwrap();
            let leaf = graph.string_leaf(text).unwrap();
            graph.set_node(child, leaf).unwrap();
            for id in [parent, child] {
                graph
                    .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
                    .unwrap();
            }
        }
        let mut blocks = Vec::new();
        RootBlock::omit_sparse(&mut blocks, first_child.index());
        RootBlock::omit_sparse(&mut blocks, second_child.index());
        let layout = RootLayout {
            omitted: 2,
            blocks: blocks.into_boxed_slice(),
            sparse: true,
        };
        let originals =
            super::StarlarkPublishedOriginals::with_layout(roots.clone(), layout, Arc::new([])).unwrap();
        let arena = graph.seal(Arc::new(originals)).unwrap();
        (arena, first_child, second_child, first_anchored)
    };
    let (arena, first_child, second_child, first_anchored) = bind();
    let foreign_child = bind().0.value(first_child).unwrap();

    let charge = |remaining: &mut usize, work| {
        *remaining = remaining.checked_sub(work).ok_or(WORK)?;
        Ok(())
    };
    let mut remaining = 8;
    let mut prefix = arena
        .originals()
        .occurrence_prefix(&arena, &mut |work, _| charge(&mut remaining, work))
        .unwrap()
        .unwrap();
    let first_child = arena.value(first_child).unwrap();
    let second_child = arena.value(second_child).unwrap();
    assert!(arena.originals().anchored_occurrence(first_child.original_slot().unwrap()).is_none());
    assert_eq!(prefix.resolved_omitted_occurrence(&first_child), None);
    let first_key = prefix
        .omitted_occurrence(&first_child, &mut |work| charge(&mut remaining, work))
        .unwrap();
    assert_eq!(
        first_key,
        early.value().unpack_frozen().unwrap().occurrence_key()
    );
    assert_eq!(remaining, 4);
    assert_eq!(
        prefix.resolved_omitted_occurrence(&first_child),
        Some(first_key)
    );
    assert_eq!(prefix.resolved_omitted_occurrence(&foreign_child), None);
    assert_eq!(prefix.resolved_omitted_occurrence(&second_child), None);

    // The first leaf row succeeds and the later carrier's row is charged,
    // but the phase allowance cannot admit its first child visit.
    let mut allowance = 2usize;
    assert!(matches!(
        prefix.omitted_occurrence(&second_child, &mut |work| {
            let next = allowance.checked_sub(work).ok_or(WORK)?;
            charge(&mut remaining, work)?;
            allowance = next;
            Ok(())
        }),
        Err(PublishedValueError::Limit(
            "receipt original occurrence work"
        ))
    ));
    assert_eq!(allowance, 0);
    assert_eq!(remaining, 2);
    assert_eq!(
        prefix.resolved_omitted_occurrence(&first_child),
        Some(first_key)
    );
    assert_eq!(prefix.resolved_omitted_occurrence(&second_child), None);
    assert_eq!(
        prefix
            .omitted_occurrence(&first_child, &mut |_| unreachable!())
            .unwrap(),
        first_key
    );

    // Only the uncommitted carrier is retried. Its row and child consume
    // the remaining global work exactly.
    let key = prefix
        .omitted_occurrence(&second_child, &mut |work| charge(&mut remaining, work))
        .unwrap();
    assert_eq!(key, late.value().unpack_frozen().unwrap().occurrence_key());
    assert_eq!(remaining, 0);
    assert_eq!(prefix.resolved_omitted_occurrence(&second_child), Some(key));

    let mut resolver = SealedOccurrenceResolver::new(8, 1024, 16 << 10).unwrap();
    assert_eq!(resolver.existing_resolved_ordinal(&first_child), None);
    let first_ordinal = resolver.identify(&first_child).unwrap().unwrap();
    let work = resolver.remaining_work();
    let ordinals = resolver.ordinal_checkpoint();
    assert_eq!(resolver.existing_resolved_ordinal(&first_child), Some(first_ordinal));
    assert_eq!(resolver.existing_resolved_ordinal(&second_child), None);
    assert_eq!(resolver.existing_resolved_ordinal(&foreign_child), None);
    assert_eq!(resolver.remaining_work(), work);
    assert_eq!(resolver.ordinal_checkpoint(), ordinals);
    resolver.discard_ordinals_after(0);
    assert_eq!(resolver.existing_resolved_ordinal(&first_child), None);

    drop(resolver);
    drop(prefix);

    // A refused frame can warm a thin descriptor for an already committed
    // frozen alias. Ordinal rollback leaves that later hit-only lookup ready.
    {
        let anchor = arena.value(first_anchored).unwrap();
        let mut resolver = SealedOccurrenceResolver::new(8, 1024, 16 << 10).unwrap();
        let alias = resolver.identify(&anchor).unwrap().unwrap();
        let checkpoint = resolver.ordinal_checkpoint();
        let work = resolver.remaining_work();
        assert_eq!(resolver.existing_resolved_ordinal(&first_child), None);
        assert_eq!(resolver.identify(&first_child).unwrap(), Some(alias));
        resolver.discard_ordinals_after(checkpoint);
        assert_eq!(resolver.ordinal_checkpoint(), checkpoint);
        assert!(resolver.remaining_work() < work);
        assert_eq!(resolver.existing_resolved_ordinal(&first_child), Some(alias));
        assert_eq!(resolver.existing_resolved_ordinal(&foreign_child), None);
    }

    // The terminal fixture borrows a genuinely decoded prefix. Its work
    // allowance and ordinal rollback are separate from the earlier replay.
    let mut resolver = SealedOccurrenceResolver::new(1, 1024, 16 << 10).unwrap();
    resolver.allow_late_ordinal_suffix(1).unwrap();
    let first_carrier = arena.value(PublishedNodeId::new(0).unwrap()).unwrap();
    let second_carrier = arena.value(PublishedNodeId::new(2).unwrap()).unwrap();
    assert_eq!(resolver.identify(&first_child).unwrap().unwrap().ordinal(), 0);
    assert_eq!(resolver.identify(&first_carrier).unwrap().unwrap().ordinal(), 1);
    let primary = [resolver.resolved_frozen_key_with_work(&second_carrier, &mut |_| Ok(())).unwrap().unwrap()];
    let bytes = resolver.prepared_frozen_prefix_index_bytes().unwrap();
    let (prepared, prefix) = resolver.prepare_indexed_frozen_primary(&primary, &mut 2048, bytes).unwrap();
    let prefix = prefix.unwrap();
    resolver.extend_final_ordinals(12, 0, 0).unwrap();
    resolver.with_prepared_frozen_ordinal_trial(prepared, &primary, &mut 64, |_| Ok::<_, ()>(()))
        .unwrap().unwrap();
    let before = resolver.terminal_frontier();
    let work = resolver.remaining_work();
    assert!(resolver.resolved_frozen_key_with_work(&second_child, &mut |_| Ok(())).unwrap().is_none());
    let aliases = resolver.inherited_frozen_aliases_from_prefix(&prefix).unwrap();
    let (resolved, ordinal, hint) = aliases
        .resolved_key_ordinal_and_arena_hint(&second_child, |_| Ok(())).unwrap();
    assert_eq!((resolved, ordinal), (None, None));
    let hint = hint.unwrap();
    let replay_refused = resolver.with_indexed_frozen_ordinal_stream(&prefix, |trial| {
        let mut lookup = 128;
        let _ = trial.replay_existing_omitted_key_with_work(&first_child, &mut lookup, || {})?;
        let mut lookup_only = 128 - lookup;
        let mut entered = false;
        let result = trial.replay_existing_omitted_key_with_work(&second_child, &mut lookup_only,
            || entered = true);
        assert!(entered);
        assert_eq!(lookup_only, 0);
        result
    }, |_| -> Result<(), PublishedValueError> { panic!("unproved slot cannot publish") });
    assert_eq!(replay_refused, Ok(Err(WORK)));
    assert_eq!(resolver.terminal_frontier(), before);
    let refusal = resolver.with_indexed_frozen_ordinal_stream(&prefix, |trial| {
        let mut terminal_work = 128;
        assert_eq!(trial.replay_existing_omitted_key_with_work(&foreign_child, &mut terminal_work,
            || panic!("foreign arena has no retained cursor")), Ok(None));
        for (value, row) in [(&foreign_child, hint), (&second_child, hint ^ 1)] {
            let mut exact = 1;
            assert_eq!(trial.replay_omitted_key_from_arena_hint(value, row, &mut exact,
                || panic!("foreign arena or row cannot reach the cursor")), Ok(None));
            assert_eq!(exact, 0);
        }
        let first = trial.replay_omitted_key_from_arena_hint(&first_child, hint, &mut terminal_work,
            || {}).unwrap().unwrap();
        assert_ne!(first, key);
        assert_eq!(trial.admit_verified_key(first, &mut terminal_work).unwrap().ordinal(), 0);
        let mut entered = false;
        let late = trial.replay_omitted_key_from_arena_hint(&second_child, hint, &mut terminal_work,
            || entered = true).unwrap().unwrap();
        assert!(entered);
        assert_eq!(late, key);
        let ordinal = trial.admit_verified_key(late, &mut terminal_work).unwrap();
        assert_eq!(ordinal.ordinal(), 3);
        assert_eq!(trial.admit_verified_key(late, &mut terminal_work).unwrap(), ordinal);
        Ok(())
    }, |()| Err::<(), _>("later wire refusal"));
    assert_eq!(refusal, Ok(Err("later wire refusal")));
    assert_eq!(resolver.terminal_frontier(), before);
    assert_eq!(resolver.remaining_work(), work);
    assert_eq!(resolver.existing_resolved_ordinal(&second_child), None);
    resolver.with_indexed_frozen_ordinal_stream(&prefix, |trial| {
        let mut terminal_work = 128;
        let late = trial.replay_existing_omitted_key_with_work(&second_child, &mut terminal_work,
            || {}).unwrap().unwrap();
        assert_eq!(trial.admit_verified_key(late, &mut terminal_work).unwrap().ordinal(), 3);
        Ok::<_, ()>(())
    }, Ok).unwrap().unwrap();
    assert_eq!(resolver.existing_resolved_ordinal(&second_child).unwrap().ordinal(), 3);
    assert_eq!(resolver.remaining_work(), work);
}

#[cfg(test)]
#[test]
fn receipt_original_prefix_packs_only_to_rescue_legacy_initialization() {
    use std::sync::Arc;

    use starlark::environment::Module;
    use starlark::values::tuple::AllocTuple;

    const OMITTED: usize = 12;
    const WORK: PublishedValueError =
        PublishedValueError::Limit("receipt original occurrence work");
    const BYTES: PublishedValueError =
        PublishedValueError::Limit("receipt original occurrence bytes");
    let module = Module::new();
    let early = OwnedFrozenValue::alloc("first original");
    let first = module.heap().alloc(AllocTuple([early.owned_value(module.frozen_heap())]));
    let later = module.heap().alloc(AllocTuple(["later original"; OMITTED - 1]));
    module.set_extra_value(module.heap().alloc(AllocTuple([first, later])));
    let roots = module.freeze().unwrap().owned_extra_value().unwrap();

    let mut graph = PublishedValueArenaBuilder::new();
    let ids: [_; OMITTED + 2] = std::array::from_fn(|_| graph.reserve().unwrap());
    for (parent, children) in [(ids[0], &ids[1..2]), (ids[2], &ids[3..])] {
        let edges = children.iter().copied().map(PublishedEdge::Local).collect::<Vec<_>>();
        let edges = graph.compact_edges(&edges).unwrap();
        graph.set_node(parent, PublishedNode::Tuple(edges)).unwrap();
    }
    let mut blocks = Vec::new();
    for (id, text) in std::iter::once((ids[1], "first original"))
        .chain(ids[3..].iter().map(|&id| (id, "later original")))
    {
        let leaf = graph.string_leaf(text).unwrap();
        graph.set_node(id, leaf).unwrap();
        RootBlock::omit_sparse(&mut blocks, id.index());
    }
    for id in ids {
        graph.set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap()).unwrap();
    }
    let layout = RootLayout {
        omitted: OMITTED,
        blocks: blocks.into_boxed_slice(),
        sparse: true,
    };
    let originals = super::StarlarkPublishedOriginals::with_layout(roots, layout, Arc::new([])).unwrap();
    let arena = graph.seal(Arc::new(originals)).unwrap();
    let original = arena.value(ids[1]).unwrap();
    let admit = |available: [usize; 2]| {
        let mut balance = available;
        let mut quote = None;
        let prefix = arena.originals().occurrence_prefix_for_closed_witness(
            &arena,
            available,
            &mut |work, bytes| {
                assert!(quote.replace([work, bytes]).is_none());
                if bytes > balance[1] {
                    return Err(BYTES);
                }
                balance[0] = balance[0].checked_sub(work).ok_or(WORK)?;
                balance[1] -= bytes;
                Ok(())
            },
        );
        (prefix, quote.unwrap(), balance[0])
    };
    let expected = early.value().unpack_frozen().unwrap().occurrence_key();
    let resolve = |prefix: &mut dyn PublishedOccurrencePrefix, work: &mut usize| {
        prefix.omitted_occurrence(&original, &mut |requested| {
            *work = work.checked_sub(requested).ok_or(WORK)?;
            Ok(())
        })
    };

    let legacy_bytes =
        OMITTED * size_of::<Option<FrozenValue>>() + size_of::<ReceiptOccurrencePrefix>();
    let (words, backing) = PackedReceiptSlots::quote(OMITTED).unwrap();
    let packed_bytes = backing + size_of::<ReceiptOccurrencePrefix<PackedReceiptSlots>>();
    assert_eq!(words, 3);
    assert!(packed_bytes > legacy_bytes);

    // A shared receipt refuses the dense quote, preserving work for a later row.
    let mut shared = SealedOccurrenceResolver::new(1, words + 4, 16 << 10).unwrap();
    assert!(matches!(shared.identify(&original), Err(WORK)));
    assert_eq!(shared.remaining_work(), words + 3);
    assert_eq!(shared.ordinal_checkpoint(), 0);
    assert!(shared.identify(&arena.value(ids[0]).unwrap()).unwrap().is_some());
    assert_eq!(shared.ordinal_checkpoint(), 1);

    // Both representations fit. Preserve the legacy quote and exact row work.
    let (legacy, quote, mut work) = admit([OMITTED + 2, packed_bytes]);
    assert_eq!(quote, [OMITTED, legacy_bytes]);
    assert_eq!(resolve(legacy.unwrap().unwrap().as_mut(), &mut work), Ok(expected));
    assert_eq!(work, 0);
    #[cfg(feature = "native-probe-observer")]
    {
        let (legacy, quote, mut work) = admit([OMITTED + 1, legacy_bytes]);
        assert_eq!(quote, [OMITTED, legacy_bytes]);
        let mut legacy = legacy.unwrap().unwrap();
        assert_eq!(resolve(legacy.as_mut(), &mut work), Err(WORK));
        assert_eq!(work, 0);
        assert_eq!(
            legacy.refused_replay_progress(&original),
            Some(OriginalReplayProgress {
                next_row: 0,
                requested_row: 1,
                materialized: None,
                codec: None,
            }),
        );
        assert_eq!(legacy.resolved_omitted_occurrence(&original), None);
    }
    let (one_short, quote, _) = admit([OMITTED + 2, legacy_bytes - 1]);
    assert_eq!(quote, [OMITTED, legacy_bytes]);
    assert!(matches!(one_short, Err(BYTES)));

    // Legacy initialization alone cannot fit, but the first packed carrier can.
    let (packed, quote, mut work) = admit([words + 3, packed_bytes]);
    assert_eq!(quote, [words, packed_bytes]);
    assert_eq!(resolve(packed.unwrap().unwrap().as_mut(), &mut work), Ok(expected));
    assert_eq!(work, 0);
    let (packed, quote, mut work) = admit([words + 2, packed_bytes]);
    assert_eq!(quote, [words, packed_bytes]);
    let mut packed = packed.unwrap().unwrap();
    assert_eq!(resolve(packed.as_mut(), &mut work), Err(WORK));
    assert_eq!(packed.resolved_omitted_occurrence(&original), None);
    #[cfg(feature = "native-probe-observer")]
    assert_eq!(
        packed.refused_replay_progress(&original),
        Some(OriginalReplayProgress {
            next_row: 0,
            requested_row: 1,
            materialized: Some(0),
            codec: None,
        }),
    );
    let (neither, quote, _) = admit([words + 3, packed_bytes - 1]);
    assert_eq!(quote, [OMITTED, legacy_bytes]);
    assert!(matches!(neither, Err(WORK)));
}

/// Temporary evidence for one logical original slot. Each omitted original has
/// one earlier row whose frozen value exposes that exact child occurrence.
#[derive(Clone, Copy)]
pub(crate) struct RootWitness {
    row: u16,
    carrier: Option<NonZeroU16>,
}

impl RootWitness {
    pub(crate) fn new(row: PublishedNodeId) -> Self {
        const { assert!(NODE_LIMIT <= 1 << u16::BITS) };
        Self {
            row: row.index() as u16,
            carrier: None,
        }
    }

    pub(crate) fn omit(
        &mut self,
        row: PublishedNodeId,
        carrier: PublishedNodeId,
    ) -> Result<(), String> {
        if usize::from(self.row) != row.index()
            || carrier.index() >= row.index()
            || self.carrier.is_some()
        {
            return Err("invalid original root carrier".into());
        }
        self.carrier = NonZeroU16::new(carrier.index() as u16 + 1);
        Ok(())
    }
}

pub(crate) struct RegionOriginals<'v> {
    pub(crate) anchors: Vec<Value<'v>>,
    pub(crate) layout: RootLayout,
    pub(crate) slots: Vec<(PublishedNodeId, PublishedRootSlot)>,
}

/// The regional frozen tuples share the original module heap. The native
/// binding for each tuple receives only its own ordered arena imports.
pub(crate) struct RegionalOriginalsDraft {
    emitted: EmittedPublishedValueRegions,
    layouts: Box<[Option<RootLayout>]>,
    slots: Box<[RegionRootSlots]>,
}

impl RegionalOriginalsDraft {
    pub(crate) fn prepare<'v>(
        module: &'v starlark::environment::Module,
        mut emitted: EmittedPublishedValueRegions,
        roots: Vec<Value<'v>>,
        witnesses: Vec<RootWitness>,
    ) -> Result<Self, String> {
        use starlark::values::tuple::AllocTuple;

        let placement = emitted.layout().clone();
        let regions = place_region_originals(roots, witnesses, &placement, |work, bytes| {
            emitted
                .charge_originals(work, bytes)
                .map_err(|error| error.to_string())
        })?;
        let count = regions.len();
        let anchors = regions
            .iter()
            .map(|region| region.anchors.len())
            .sum::<usize>();
        emitted
            .charge_originals(
                count,
                (anchors + count) * size_of::<Value<'v>>()
                    + count
                        * (size_of::<Option<RootLayout>>()
                            + size_of::<RegionRootSlots>()
                            + 3 * size_of::<usize>()),
            )
            .map_err(|error| error.to_string())?;
        let mut layouts = Vec::with_capacity(count);
        let mut slots = Vec::with_capacity(count);
        let mut tuples = Vec::with_capacity(count);
        for region in IntoIterator::into_iter(regions) {
            slots.push(RegionRootSlots {
                slots: region.slots,
                root_count: region.layout.root_count(region.anchors.len()),
                retained_root_records: region.layout.retained_records(region.anchors.len()),
            });
            layouts.push(Some(region.layout));
            tuples.push(module.heap().alloc(AllocTuple(region.anchors)));
        }
        module.set_extra_value(module.heap().alloc(AllocTuple(tuples)));
        Ok(Self {
            emitted,
            layouts: layouts.into_boxed_slice(),
            slots: slots.into_boxed_slice(),
        })
    }

    pub(crate) fn bind(
        mut self,
        tuples: OwnedFrozenValue,
    ) -> Result<BoundPublishedValueRegions, PublishedValueError> {
        let tuple = TupleRef::from_value(tuples.value())
            .ok_or(PublishedValueError::Invalid("regional frozen root tuples"))?;
        if tuple.len() != self.layouts.len()
            || tuple.iter().any(|value| value.unpack_frozen().is_none())
        {
            return Err(PublishedValueError::Invalid("regional frozen root tuples"));
        }
        self.emitted.bind(self.slots, |index, imports| {
            let roots = tuples.map(|outer| {
                TupleRef::from_value(outer.to_value())
                    .expect("checked regional frozen tuples")
                    .content()[index]
                    .unpack_frozen()
                    .expect("checked regional frozen tuple")
            });
            let layout = self.layouts[index]
                .take()
                .ok_or(PublishedValueError::Invalid(
                    "duplicate regional root layout",
                ))?;
            super::StarlarkPublishedOriginals::with_layout(roots, layout, imports)
                .map(|originals| {
                    std::sync::Arc::new(originals) as std::sync::Arc<dyn PublishedOriginalBinding>
                })
                .map_err(|_| PublishedValueError::Invalid("regional frozen originals"))
        })
    }
}

/// Rebase exact originals while all pre-freeze occurrences are still owned by
/// the live module. Locations come from the checked native region placement.
pub(crate) fn place_region_originals<'v>(
    roots: Vec<Value<'v>>,
    witnesses: Vec<RootWitness>,
    regions: &PublishedValueRegions,
    mut charge: impl FnMut(usize, usize) -> Result<(), String>,
) -> Result<Box<[RegionOriginals<'v>]>, String> {
    if roots.len() != witnesses.len() {
        return Err("invalid original root witness count".into());
    }
    let region_count = regions.regions().len();
    let node_count: usize = regions.regions().map(|(_, rows)| rows).sum();
    let cells =
        node_count * (size_of::<Value<'v>>() + size_of::<(PublishedNodeId, PublishedRootSlot)>());
    let block_bound = node_count.div_ceil(BLOCK_SIZE) + region_count;
    charge(
        3 * region_count,
        cells
            + block_bound * size_of::<RootBlock>()
            + region_count * (size_of::<Vec<RootBlock>>() + 2 * size_of::<RegionOriginals<'v>>()),
    )?;
    let mut groups: Vec<_> = regions
        .regions()
        .map(|(_, rows)| {
            (
                RegionOriginals {
                    anchors: Vec::with_capacity(rows),
                    layout: RootLayout::default(),
                    slots: Vec::with_capacity(rows),
                },
                Vec::with_capacity(rows.div_ceil(BLOCK_SIZE)),
            )
        })
        .collect();
    // Each original encounter was charged by the producer. Select anchors
    // during placement so the tuple never needs a second compaction pass.
    for (value, witness) in roots.into_iter().zip(witnesses) {
        let row = PublishedNodeId::new(usize::from(witness.row)).map_err(|e| e.to_string())?;
        let (group, local) = regions
            .location(row)
            .ok_or("missing original row placement")?;
        let (dest, blocks) = groups
            .get_mut(group)
            .ok_or("missing original root region")?;
        if dest
            .slots
            .last()
            .is_some_and(|(prior, _)| prior.index() >= local.index())
        {
            return Err("invalid original root order in region".into());
        }
        let slot = PublishedRootSlot::new(dest.slots.len()).map_err(|e| e.to_string())?;
        dest.slots.push((local, slot));
        if let Some(carrier) = witness.carrier {
            let carrier =
                PublishedNodeId::new(usize::from(carrier.get() - 1)).map_err(|e| e.to_string())?;
            let (parent_region, parent) = regions
                .location(carrier)
                .ok_or("missing original carrier placement")?;
            if parent_region == group {
                if parent.index() >= local.index() {
                    return Err("invalid original carrier order in region".into());
                }
                // Keep the actual empty list in the frozen tuple. Only its
                // post-freeze occurrence can prove a shared receipt ordinal.
                if ListRef::from_value(value).is_none_or(|list| !list.is_empty()) {
                    RootBlock::omit_sparse(blocks, slot.index());
                    continue;
                }
            }
        }
        dest.anchors.push(value);
    }
    groups
        .into_iter()
        .map(|(mut dest, mut blocks)| {
            let omitted = RootLayout::prefix_omissions(&mut blocks, &mut charge)?;
            charge(0, blocks.len() * size_of::<RootBlock>())?;
            dest.layout = RootLayout {
                omitted,
                blocks: blocks.into_boxed_slice(),
                sparse: true,
            };
            Ok(dest)
        })
        .collect()
}

#[derive(Debug)]
pub(crate) enum ReplayError {
    Invalid(String),
    Limit(ExecutionLimit),
}

impl From<String> for ReplayError {
    fn from(error: String) -> Self {
        Self::Invalid(error)
    }
}

impl From<ExecutionLimit> for ReplayError {
    fn from(error: ExecutionLimit) -> Self {
        Self::Limit(error)
    }
}

impl ReplayError {
    pub(super) fn message(self) -> String {
        match self {
            Self::Invalid(message) => message,
            Self::Limit(limit) => limit.to_string(),
        }
    }
}

/// One projection phase owns the decoded slots needed by its omitted roots.
/// Each arena key keeps the exact frozen tuple owner alive for all its values.
#[derive(Default)]
pub(crate) struct OriginalReplay {
    values: UnorderedMap<PublishedArenaIdentity, DecodedOriginals>,
    charged_bytes: usize,
    map_credit: usize,
}

struct DecodedOriginals<S = Box<[Option<FrozenValue>]>> {
    slots: S,
    // None guards against returning slots from a partially decoded row.
    next_row: Option<usize>,
}

impl DecodedOriginals {
    fn extend(
        &mut self,
        arena: &PublishedValueArena,
        binding: &super::StarlarkPublishedOriginals,
        mut rows: Range<usize>,
        charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<(), ReplayError> {
        let end = rows.end;
        self.next_row = None;
        decode_rows::<false, false, false>(
            arena, binding, &mut rows, &mut self.slots, &mut |work, bytes, _| charge(work, bytes),
        )?;
        self.next_row = Some(end);
        Ok(())
    }

    fn slot(&self, slot: usize) -> Result<FrozenValue, ReplayError> {
        self.slots[slot].ok_or_else(|| "publication root lacks an owning edge".to_owned().into())
    }
}

impl OriginalReplay {
    pub(crate) fn reserve_scratch(
        &mut self,
        bytes: usize,
        charge: impl FnOnce() -> Result<(), ReplayError>,
    ) -> Result<(), ReplayError> {
        let next = self
            .charged_bytes
            .checked_add(bytes)
            .filter(|total| *total <= BYTE_LIMIT)
            .ok_or_else(|| "combined original root replay byte limit".to_owned())?;
        charge()?;
        self.charged_bytes = next;
        Ok(())
    }

    pub(crate) fn owned_root(
        &mut self,
        original: &PublishedValueRef,
        mut charge: impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<OwnedFrozenValue, ReplayError> {
        let arena = original.arena();
        let binding = arena
            .originals()
            .as_any()
            .downcast_ref::<super::StarlarkPublishedOriginals>()
            .ok_or_else(|| "publication has no trusted original Starlark binding".to_owned())?;
        let slot = original
            .original_slot()
            .ok_or_else(|| "publication node has no original materializable root".to_owned())?
            .index();
        let rank = match binding.layout.position(slot) {
            RootPosition::Anchor(index) => return Ok(binding.owned_anchor(index)),
            RootPosition::Omitted(rank) => rank,
        };

        // Regional placement establishes increasing slot order. Check all
        // earlier carriers before trusting even an already filled slot.
        let end = if binding.layout.sparse {
            original.node_id().index() + 1
        } else {
            arena.local_nodes().len()
        };
        let key = arena.identity();
        let value = if let Some(values) = self.values.get_mut(&key) {
            let start = values
                .next_row
                .ok_or_else(|| "original carrier replay failed".to_owned())?;
            if start < end {
                charge(end - start, 0)?;
                values.extend(arena, binding, start..end, &mut charge)?;
            }
            values.slot(rank)?
        } else {
            let map_credit = super::project::budget::map_peak::<
                PublishedArenaIdentity,
                DecodedOriginals,
            >(self.values.len() + 1)?;
            // Anchors already live in the checked frozen tuple. Only omitted
            // positions need replay storage, in omitted-slot rank order.
            let omitted = binding.layout.omitted;
            let bytes = omitted * size_of::<Option<FrozenValue>>() + (map_credit - self.map_credit);
            self.reserve_scratch(bytes, || charge(omitted + end, bytes))?;
            self.map_credit = map_credit;
            let mut values = DecodedOriginals {
                slots: vec![None; omitted].into_boxed_slice(),
                next_row: None,
            };
            let value = values
                .extend(arena, binding, 0..end, &mut charge)
                .and_then(|()| values.slot(rank));
            self.values.insert(key, values);
            value?
        };
        Ok(binding.roots.map(|_| value))
    }
}

// One zeroed machine word initializes four omitted-rank entries. The
// separately reserved payload has length zero until a carrier proves a slot.
const RECEIPT_SLOT_GROUP: usize = size_of::<u64>() / size_of::<u16>();

struct PackedReceiptSlots {
    ranks: Box<[[u16; RECEIPT_SLOT_GROUP]]>,
    values: Vec<FrozenValue>,
}

impl PackedReceiptSlots {
    fn quote(count: usize) -> Option<(usize, usize)> {
        u16::try_from(count).ok()?;
        let words = count.div_ceil(RECEIPT_SLOT_GROUP);
        let bytes = words
            .checked_mul(size_of::<[u16; RECEIPT_SLOT_GROUP]>())?
            .checked_add(count.checked_mul(size_of::<FrozenValue>())?)?;
        Some((words, bytes))
    }

    fn try_new(count: usize) -> Option<Self> {
        let (words, _) = Self::quote(count)?;
        let ranks = try_reserve_slots(words, [0; RECEIPT_SLOT_GROUP])?;
        let mut values = Vec::new();
        values.try_reserve_exact(count).ok()?;
        if values.capacity() != count {
            return None;
        }
        Some(Self {
            ranks: ranks.into_boxed_slice(),
            values,
        })
    }
}

fn try_reserve_slots<T: Copy>(count: usize, initial: T) -> Option<Vec<T>> {
    let mut rows = Vec::new();
    rows.try_reserve_exact(count).ok()?;
    if rows.capacity() != count {
        return None;
    }
    rows.resize(count, initial);
    Some(rows)
}

trait ReplaySlots {
    fn occurrence(&self, rank: usize) -> Option<FrozenValue>;
    fn store(&mut self, rank: usize, value: FrozenValue) -> Result<(), &'static str>;
    fn extra_child_work(&self) -> usize {
        0
    }

    #[cfg(feature = "native-probe-observer")]
    fn materialized_for_probe(&self) -> Option<usize> {
        None
    }
}

impl ReplaySlots for Box<[Option<FrozenValue>]> {
    fn occurrence(&self, rank: usize) -> Option<FrozenValue> {
        self.get(rank).copied().flatten()
    }

    fn store(&mut self, rank: usize, value: FrozenValue) -> Result<(), &'static str> {
        *self.get_mut(rank).ok_or("publication original root rank")? = Some(value);
        Ok(())
    }
}

impl ReplaySlots for PackedReceiptSlots {
    fn occurrence(&self, rank: usize) -> Option<FrozenValue> {
        let index = self.ranks.get(rank / RECEIPT_SLOT_GROUP)?[rank % RECEIPT_SLOT_GROUP];
        self.values.get(usize::from(index.checked_sub(1)?)).copied()
    }

    fn store(&mut self, rank: usize, value: FrozenValue) -> Result<(), &'static str> {
        const INVALID: &str = "publication original root rank";
        if rank >= self.values.capacity() {
            return Err(INVALID);
        }
        let index = &mut self.ranks[rank / RECEIPT_SLOT_GROUP][rank % RECEIPT_SLOT_GROUP];
        if let Some(index) = index.checked_sub(1) {
            *self.values.get_mut(usize::from(index)).ok_or(INVALID)? = value;
        } else {
            if self.values.len() == self.values.capacity() {
                return Err(INVALID);
            }
            let next = u16::try_from(self.values.len() + 1).map_err(|_| INVALID)?;
            self.values.push(value);
            *index = next;
        }
        Ok(())
    }

    fn extra_child_work(&self) -> usize {
        1
    }

    #[cfg(feature = "native-probe-observer")]
    fn materialized_for_probe(&self) -> Option<usize> {
        Some(self.values.len())
    }
}

/// The arena guard outlives every FrozenValue retained by this cursor.
pub(super) struct ReceiptOccurrencePrefix<
    S = Box<[Option<FrozenValue>]>,
    const EXACT_ORDERED: bool = false,
> {
    decoded: DecodedOriginals<S>,
    refusal: Option<PublishedValueError>,
    arena: PublishedArenaIdentity,
}

impl ReceiptOccurrencePrefix {
    pub(super) fn admit(
        arena: &PublishedValueArena,
        binding: &super::StarlarkPublishedOriginals,
        closed_witness_allowance: Option<[usize; 2]>,
        admit: &mut dyn FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<Box<dyn PublishedOccurrencePrefix>>, PublishedValueError> {
        let guarded = arena
            .originals()
            .as_any()
            .downcast_ref::<super::StarlarkPublishedOriginals>()
            .is_some_and(|guarded| std::ptr::eq(guarded, binding));
        if !guarded {
            return Err(PublishedValueError::Invalid(
                "receipt original occurrence arena",
            ));
        }
        let omitted = binding.layout.omitted;
        if !binding.layout.sparse || omitted == 0 {
            return Ok(None);
        }
        const BYTES: PublishedValueError =
            PublishedValueError::Limit("receipt original occurrence bytes");
        // Only the isolated closed witness can rescue a dense work refusal.
        // A shared receipt keeps the old quote and its later rows' allowance.
        if let Some(available) = closed_witness_allowance
            && omitted > available[0]
            && let Some((initialized, storage)) = PackedReceiptSlots::quote(omitted)
            && let Some(bytes) =
                storage.checked_add(size_of::<ReceiptOccurrencePrefix<PackedReceiptSlots>>())
            && initialized <= available[0]
            && bytes <= available[1]
        {
            admit(initialized, bytes)?;
            let slots = PackedReceiptSlots::try_new(omitted).ok_or(BYTES)?;
            return Ok(Some(Box::new(ReceiptOccurrencePrefix::<_, true>::new(
                slots,
                arena.identity(),
            ))));
        }
        let bytes = omitted
            .checked_mul(size_of::<Option<FrozenValue>>())
            .and_then(|slots| slots.checked_add(size_of::<Self>()))
            .ok_or(BYTES)?;
        admit(omitted, bytes)?;
        let slots = vec![None; omitted].into_boxed_slice();
        let identity = arena.identity();
        let prefix: Box<dyn PublishedOccurrencePrefix> = if closed_witness_allowance.is_some() {
            Box::new(ReceiptOccurrencePrefix::<_, true>::new(slots, identity))
        } else {
            Box::new(Self::new(slots, identity))
        };
        Ok(Some(prefix))
    }
}

impl<S, const EXACT_ORDERED: bool> ReceiptOccurrencePrefix<S, EXACT_ORDERED> {
    fn new(slots: S, arena: PublishedArenaIdentity) -> Self {
        Self {
            decoded: DecodedOriginals {
                slots,
                next_row: Some(0),
            },
            refusal: None,
            arena,
        }
    }

    fn resolved_omitted_value(&self, value: &PublishedValueRef) -> Option<FrozenValue>
    where
        S: ReplaySlots,
    {
        let arena = value.arena();
        // Knowing a candidate cell is insufficient until all its earlier
        // carriers have been visited, just as for omitted_occurrence.
        if self.arena != arena.identity()
            || self.refusal.is_some()
            || self.decoded.next_row? < value.node_id().index()
        {
            return None;
        }
        let binding = arena.originals().as_any().downcast_ref::<super::StarlarkPublishedOriginals>()?;
        let RootPosition::Omitted(rank) = binding.layout.position(value.original_slot()?.index()) else {
            return None;
        };
        self.decoded.slots.occurrence(rank)
    }
}

impl<S: ReplaySlots + Send + Sync, const EXACT_ORDERED: bool> PublishedOccurrencePrefix
    for ReceiptOccurrencePrefix<S, EXACT_ORDERED>
{
    #[cfg(feature = "native-probe-observer")]
    fn refused_replay_progress(&self, value: &PublishedValueRef) -> Option<OriginalReplayProgress> {
        let next_row = self.decoded.next_row?;
        let requested_row = value.node_id().index();
        if self.arena != value.arena().identity() || next_row >= requested_row {
            return None;
        }
        Some(OriginalReplayProgress {
            next_row,
            requested_row,
            materialized: self.decoded.slots.materialized_for_probe(),
            codec: None,
        })
    }

    fn resolved_omitted_occurrence(
        &self,
        value: &PublishedValueRef,
    ) -> Option<std::num::NonZeroUsize> {
        self.resolved_omitted_value(value)
            .map(FrozenValue::occurrence_key)
    }

    fn resolved_target_matches(
        &self,
        value: &PublishedValueRef,
        matches: &mut dyn FnMut(&slug_build_api_v2::ConfiguredTargetValue) -> bool,
    ) -> bool {
        self.resolved_omitted_value(value)
            .and_then(|frozen| super::configured_target_view(frozen.to_value()))
            .is_some_and(|(target, _)| matches(target))
    }

    fn omitted_occurrence(
        &mut self,
        value: &PublishedValueRef,
        charge_work: &mut dyn FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<std::num::NonZeroUsize, PublishedValueError> {
        self.omitted_occurrence_with_codec(value, &mut |work, _| charge_work(work))
    }

    fn omitted_occurrence_with_codec(
        &mut self,
        value: &PublishedValueRef,
        charge_work: &mut dyn FnMut(usize, &'static str) -> Result<(), PublishedValueError>,
    ) -> Result<std::num::NonZeroUsize, PublishedValueError> {
        const INVALID: PublishedValueError =
            PublishedValueError::Invalid("original occurrence bindings");
        let arena = value.arena();
        if self.arena != arena.identity() {
            return Err(INVALID);
        }
        if let Some(refusal) = &self.refusal {
            return Err(refusal.clone());
        }
        let binding = arena
            .originals()
            .as_any()
            .downcast_ref::<super::StarlarkPublishedOriginals>()
            .ok_or(INVALID)?;
        let slot = value.original_slot().ok_or(INVALID)?.index();
        let RootPosition::Omitted(rank) = binding.layout.position(slot) else {
            return Err(INVALID);
        };
        // Every carrier for this original precedes its row. Leave that row's
        // outgoing edges for a later lookup that actually needs them.
        let end = value.node_id().index();
        let start = self.decoded.next_row.ok_or(INVALID)?;
        if start < end {
            let mut rows = start..end;
            let mut refusal = None;
            let decoded = decode_rows::<false, true, EXACT_ORDERED>(
                arena,
                binding,
                &mut rows,
                &mut self.decoded.slots,
                &mut |work, _, codec| {
                    charge_work(work, codec).map_err(|error| {
                        refusal = Some(error);
                        ReplayError::Limit(ExecutionLimit::Work)
                    })
                },
            );
            match (decoded, refusal) {
                (Ok(()), None) => self.decoded.next_row = Some(rows.start),
                (
                    Err(ReplayError::Limit(ExecutionLimit::Work)),
                    Some(error @ PublishedValueError::Limit(_)),
                ) => {
                    // No slot from the blocked row was changed. Keep the
                    // previous rows and all work paid for the attempted row.
                    self.decoded.next_row = Some(rows.start);
                    return Err(error);
                }
                (_, refusal) => {
                    let error = refusal.unwrap_or(INVALID);
                    self.refusal = Some(error.clone());
                    return Err(error);
                }
            }
        }
        self.decoded.slots
            .occurrence(rank)
            .map(FrozenValue::occurrence_key)
            .ok_or(INVALID)
    }
}

#[inline(never)]
pub(super) fn decode(
    arena: &PublishedValueArena,
    binding: &super::StarlarkPublishedOriginals,
    charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
) -> Result<Box<[Option<FrozenValue>]>, ReplayError> {
    let mut values = vec![None; binding.root_count].into_boxed_slice();
    decode_rows::<true, false, false>(
        arena,
        binding,
        &mut (0..arena.local_nodes().len()),
        &mut values,
        &mut |work, bytes, _| charge(work, bytes),
    )?;
    Ok(values)
}

fn decode_rows<const DENSE: bool, const RECEIPT: bool, const EXACT_ORDERED: bool>(
    arena: &PublishedValueArena,
    binding: &super::StarlarkPublishedOriginals,
    rows: &mut Range<usize>,
    values: &mut impl ReplaySlots,
    charge: &mut impl FnMut(usize, usize, &'static str) -> Result<(), ReplayError>,
) -> Result<(), ReplayError> {
    let anchors = TupleRef::from_value(binding.roots.value()).expect("checked frozen tuple");
    // Admit the additional packed index/payload write for every possible
    // child before entering this row's callbacks.
    let child_work = 1 + values.extra_child_work();
    for (id, row) in arena.local_nodes().skip(rows.start).take(rows.len()) {
        if RECEIPT {
            charge(1, 0, "prefix_replay_row")?;
        }
        let Some(slot) = arena.original_slot(id).map(PublishedRootSlot::index) else {
            if RECEIPT {
                rows.start = id.index() + 1;
            }
            continue;
        };
        let parent = match binding.layout.position(slot) {
            RootPosition::Anchor(index) => anchors.content()[index],
            RootPosition::Omitted(rank) => {
                let index = if DENSE { slot } else { rank };
                let value = values
                    .occurrence(index)
                    .ok_or_else(|| "publication root lacks an earlier owning edge".to_owned())?;
                FrozenValue::to_value(value)
            }
        };
        let frozen = parent
            .unpack_frozen()
            .ok_or_else(|| "publication root is not frozen".to_owned())?;
        if DENSE {
            values.store(slot, frozen).map_err(str::to_owned)?;
        }
        // Charges must precede child callbacks for the receipt to leave
        // this row pending without retaining any partial writes.
        let visiting = Cell::new(false);
        let codec = Cell::new(if child_work == 1 {
            "prefix_replay_dense_children"
        } else {
            "prefix_replay_packed_children"
        });
        let mut pay_row = |work, bytes| {
            if RECEIPT && visiting.get() {
                return Err("receipt replay charged after visiting a child"
                    .to_owned()
                    .into());
            }
            charge(work, bytes, codec.get())
        };
        visit_children_with_work::<EXACT_ORDERED, _>(
            arena,
            row,
            parent,
            child_work,
            &mut pay_row,
            |name_codec| codec.set(name_codec),
            |edge, child, _| {
                if RECEIPT {
                    visiting.set(true);
                }
                let PublishedEdge::Local(id) = edge else {
                    return Ok(());
                };
                let child_slot = arena.original_slot(id).map(PublishedRootSlot::index);
                if let Some(child_slot) = child_slot
                    && child_slot > slot
                    && let RootPosition::Omitted(rank) = binding.layout.position(child_slot)
                {
                    let index = if DENSE { child_slot } else { rank };
                    let child = child
                        .unpack_frozen()
                        .ok_or("publication child is not frozen")?;
                    if let Some(prior) = values.occurrence(index)
                        && !FrozenValue::to_value(prior).ptr_eq(child.to_value())
                    {
                        return Err("publication child occurrence changed during freeze".to_owned());
                    }
                    values.store(index, child)?;
                }
                Ok(())
            },
        )?;
        if RECEIPT {
            rows.start = id.index() + 1;
        }
    }
    Ok(())
}

pub(crate) fn visit_children<'v, Charge>(
    arena: &PublishedValueArena,
    row: &PublishedNode,
    parent: Value<'v>,
    charge: &mut Charge,
    visit: impl FnMut(PublishedEdge, Value<'v>, &mut Charge) -> Result<(), String>,
) -> Result<(), ReplayError>
where
    Charge: FnMut(usize, usize) -> Result<(), ReplayError>,
{
    visit_children_with_work::<false, _>(arena, row, parent, 1, charge, |_| {}, visit)
}

fn charge_children(
    count: usize,
    per_child: usize,
    charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
) -> Result<(), ReplayError> {
    charge(count.checked_mul(per_child).ok_or(ExecutionLimit::Work)?, 0)
}

fn visit_children_with_work<'v, const EXACT_ORDERED: bool, Charge>(
    arena: &PublishedValueArena,
    row: &PublishedNode,
    parent: Value<'v>,
    per_child: usize,
    charge: &mut Charge,
    provider_name_work: impl FnOnce(&'static str),
    mut visit: impl FnMut(PublishedEdge, Value<'v>, &mut Charge) -> Result<(), String>,
) -> Result<(), ReplayError>
where
    Charge: FnMut(usize, usize) -> Result<(), ReplayError>,
{
    let edges = |range| arena.edges(range).map_err(|e| e.to_string());
    match row {
        PublishedNode::List(range) | PublishedNode::Tuple(range) => {
            let children = if matches!(row, PublishedNode::List(_)) {
                ListRef::from_value(parent).map(ListRef::content)
            } else {
                TupleRef::from_value(parent).map(TupleRef::content)
            }
            .ok_or_else(|| "original sequence kind changed during freeze".to_owned())?;
            visit_ordered(
                edges(*range)?,
                children.len(),
                children.iter().copied(),
                per_child,
                charge,
                &mut visit,
            )?;
        }
        PublishedNode::Dictionary(range) => {
            let dict = DictRef::from_value(parent)
                .ok_or_else(|| "original dictionary kind changed during freeze".to_owned())?;
            let entries = dict.iter();
            visit_ordered(
                edges(*range)?,
                entries.len() * 2,
                entries.flat_map(|(key, value)| [key, value]),
                per_child,
                charge,
                &mut visit,
            )?;
        }
        PublishedNode::Set(range) => {
            let set = SetRef::unpack_value_opt(parent)
                .ok_or_else(|| "original set kind changed during freeze".to_owned())?;
            visit_ordered(
                edges(*range)?,
                set.len(),
                set.iter(),
                per_child,
                charge,
                &mut visit,
            )?;
        }
        PublishedNode::Struct { values, .. } => {
            let structure = StructRef::from_value(parent)
                .ok_or_else(|| "original struct kind changed during freeze".to_owned())?;
            let fields = structure.iter();
            visit_ordered(
                edges(*values)?,
                fields.len(),
                fields.map(|(_, value)| value),
                per_child,
                charge,
                &mut visit,
            )?;
        }
        PublishedNode::Provider(provider) => {
            let edges = edges(provider.values)?;
            charge_children(edges.len(), per_child, charge)?;
            if let Some(fields) =
                slug_loading_v2::provider::indexed_frozen_published_provider_fields(parent, provider)
                    .map_err(str::to_owned)?
            {
                for field in fields {
                    let (index, child) = field.map_err(str::to_owned)?;
                    let edge = edges
                        .get(index)
                        .ok_or_else(|| "original provider edge missing".to_owned())?;
                    visit(edge, child, charge)?;
                }
                return Ok(());
            }
            if EXACT_ORDERED
                && let Some(fields) =
                    slug_loading_v2::provider::ordered_frozen_toolchain_fields(parent, provider)
                        .map_err(str::to_owned)?
            {
                if fields.len() != edges.len() {
                    return Err("original ToolchainInfo edge count changed during freeze".to_owned().into());
                }
                for (edge, &child) in edges.iter().zip(fields) {
                    visit(edge, child.to_value(), charge)?;
                }
                return Ok(());
            }
            provider_name_work(if matches!(
                provider.identity,
                PublishedProviderIdentity::Builtin(PublishedBuiltinProviderId::ToolchainInfo)
            ) {
                "prefix_replay_toolchain_names"
            } else {
                "prefix_replay_provider_names"
            });
            let comparisons = 2 + provider.names.backing_len().max(1).ilog2() as usize;
            let work = provider
                .names
                .iter()
                .map(|name| 1 + name.len().div_ceil(256))
                .sum::<usize>();
            charge(work * comparisons, 0)?;
            super::visit_original_provider_fields(parent, &mut |name, child| {
                let index = provider
                    .names
                    .field_index(name)
                    .ok_or_else(|| "original provider field changed during freeze".to_owned())?;
                visit(
                    edges
                        .get(index)
                        .ok_or_else(|| "original provider edge missing".to_owned())?,
                    child,
                    charge,
                )
            })?;
        }
        PublishedNode::ConfiguredTarget { providers, .. } => {
            let (_, views) = super::configured_target_view(parent).ok_or_else(|| {
                "original configured target kind changed during freeze".to_owned()
            })?;
            if views.len() != providers.len() {
                return Err("original configured target length changed during freeze"
                    .to_owned()
                    .into());
            }
            charge_children(providers.len(), per_child, charge)?;
            for (provider, (_, child)) in providers.iter().zip(views.iter()) {
                visit(provider.view(), child.to_value(), charge)?;
            }
        }
        PublishedNode::FileTarget(target) => {
            let (_, views) = super::configured_target_view(parent)
                .ok_or_else(|| "original file target kind changed during freeze".to_owned())?;
            let (_, child) = views
                .iter()
                .next()
                .filter(|(identity, _)| views.len() == 1 && identity.is_builtin("DefaultInfo"))
                .ok_or_else(|| "original file target default changed during freeze".to_owned())?;
            if let Some(default) = target.default_view() {
                charge_children(1, per_child, charge)?;
                visit(default.view(), child.to_value(), charge)?;
            }
        }
        PublishedNode::Depset(depset) => {
            let children = FrozenDepsetChildren::new(arena, depset, parent)?;
            charge_children(children.len(), per_child, charge)?;
            for index in 0..children.len() {
                let (input, child) = children.get(index)?;
                visit(input.edge(), child, charge)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// The same ordered descriptor/payload view used during original replay.
pub(super) struct FrozenDepsetChildren<'arena, 'v> {
    inputs: PublishedDepsetInputs<'arena>,
    view: slug_loading_v2::provider::StarlarkDepsetView<'v>,
}

impl<'arena, 'v> FrozenDepsetChildren<'arena, 'v> {
    pub(super) fn new(
        arena: &'arena PublishedValueArena,
        depset: &'arena PublishedDepset,
        parent: Value<'v>,
    ) -> Result<Self, String> {
        let view = StarlarkDepset::borrow_from_value(parent)
            .ok_or_else(|| "original depset kind changed during freeze".to_owned())?;
        let inputs = arena.depset_inputs(depset).map_err(|e| e.to_string())?;
        if view.successor_count() != inputs.len()
            || view.order != depset.order
            || view.depth != depset.depth
            || !view.occurrence.shares_with(&depset.occurrence)
        {
            return Err("original depset metadata changed during freeze".to_owned());
        }
        Ok(Self { inputs, view })
    }

    pub(super) fn len(&self) -> usize {
        self.inputs.len()
    }

    pub(super) fn get(&self, index: usize) -> Result<(PublishedDepsetInput, Value<'v>), String> {
        let input = self
            .inputs
            .get(index)
            .expect("checked original depset successor offset");
        let child = match self.view.successor(index) {
            Some(Successor::Direct(value)) if !input.is_transitive() => value,
            Some(Successor::Transitive(value)) if input.is_transitive() => value,
            _ => return Err("original depset relation changed during freeze".to_owned()),
        };
        Ok((input, child))
    }
}

fn visit_ordered<'v, Charge>(
    edges: PublishedEdges<'_>,
    count: usize,
    children: impl Iterator<Item = Value<'v>>,
    per_child: usize,
    charge: &mut Charge,
    visit: &mut impl FnMut(PublishedEdge, Value<'v>, &mut Charge) -> Result<(), String>,
) -> Result<(), ReplayError>
where
    Charge: FnMut(usize, usize) -> Result<(), ReplayError>,
{
    // Freeze preserves the sequence order, including SmallMap entries and
    // SmallSet members. Capture emits edges in that same order.
    if count != edges.len() {
        return Err("original container membership changed during freeze"
            .to_owned()
            .into());
    }
    charge_children(count, per_child, charge)?;
    for (edge, child) in edges.iter().zip(children) {
        visit(edge, child, charge)?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn closed_replay_uses_exact_ordered_toolchain_fields() {
    use std::sync::Arc;

    use slug_loading_v2::provider::StarlarkToolchainInfo;
    use slug_loading_v2::provider::provider_instance_header;
    use starlark::environment::Module;
    use starlark::values::tuple::AllocTuple;

    const SHORT: PublishedValueError = PublishedValueError::Limit("original work");
    let module = Module::new();
    let left = OwnedFrozenValue::alloc("left original");
    let right = OwnedFrozenValue::alloc("right original");
    let provider = StarlarkToolchainInfo::alloc_value(
        module.heap(),
        [
            ("right".into(), right.owned_value(module.frozen_heap())),
            ("left".into(), left.owned_value(module.frozen_heap())),
        ],
    );
    module.set_extra_value(module.heap().alloc(AllocTuple([provider])));
    let roots = module.freeze().unwrap().owned_extra_value().unwrap();
    let provider = TupleRef::from_value(roots.value()).unwrap().content()[0];
    let shared_names = provider_instance_header(provider).unwrap().field_names.unwrap();
    assert_eq!(shared_names[0].as_str(), "left");
    assert_eq!(shared_names[1].as_str(), "right");
    let independent_names = Arc::from(shared_names.as_ref().to_vec());
    let arena = |names| {
        let mut builder = PublishedValueArenaBuilder::new();
        let ids: [_; 3] = std::array::from_fn(|_| builder.reserve().unwrap());
        let edges = builder.compact_edges(&[PublishedEdge::Local(ids[1]), PublishedEdge::Local(ids[2])]).unwrap();
        let provider = PublishedProvider {
            identity: PublishedProviderIdentity::Builtin(PublishedBuiltinProviderId::ToolchainInfo),
            names: PublishedProviderNames::from(names),
            values: edges,
            has_schema: false,
            files_to_run: None,
        };
        builder.set_node(ids[0], PublishedNode::Provider(provider)).unwrap();
        let mut blocks = Vec::new();
        for (id, text) in ids[1..].iter().zip(["left original", "right original"]) {
            let leaf = builder.string_leaf(text).unwrap();
            builder.set_node(*id, leaf).unwrap();
            RootBlock::omit_sparse(&mut blocks, id.index());
        }
        for id in ids {
            builder.set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap()).unwrap();
        }
        let layout = RootLayout { omitted: 2, blocks: blocks.into_boxed_slice(), sparse: true };
        let originals = super::StarlarkPublishedOriginals::with_layout(roots.clone(), layout, Arc::new([])).unwrap();
        let arena = builder.seal(Arc::new(originals)).unwrap();
        [arena.value(ids[1]).unwrap(), arena.value(ids[2]).unwrap()]
    };
    let exact = arena(shared_names.clone());
    let independent = arena(independent_names);
    let check = |values: &[PublishedValueRef; 2], closed, mut work| {
        let arena = values[0].arena();
        let mut admit = |initialized, _| {
            assert_eq!(initialized, 2);
            Ok(())
        };
        let header = arena.originals();
        let mut prefix = if closed {
            header.occurrence_prefix_for_closed_witness(arena, [64, 16 << 10], &mut admit)
        } else {
            header.occurrence_prefix(arena, &mut admit)
        }.unwrap().unwrap();
        let mut refused = None;
        let mut charge = |requested, codec| {
            let Some(left) = usize::checked_sub(work, requested) else {
                refused = Some((requested, codec));
                return Err(SHORT);
            };
            work = left;
            Ok(())
        };
        let result = prefix.omitted_occurrence_with_codec(&values[0], &mut charge);
        let second = if result.is_ok() {
            Some(prefix.omitted_occurrence_with_codec(&values[1], &mut charge).unwrap())
        } else {
            prefix.resolved_omitted_occurrence(&values[1])
        };
        assert_eq!(work, 0);
        (result, second, refused)
    };
    let left = left.value().unpack_frozen().unwrap().occurrence_key();
    let right = right.value().unpack_frozen().unwrap().occurrence_key();
    assert_eq!(check(&exact, true, 4), (Ok(left), Some(right), None));
    assert_eq!(
        check(&exact, true, 1),
        (Err(SHORT), None, Some((2, "prefix_replay_dense_children")))
    );
    for (values, closed) in [(&exact, false), (&independent, true)] {
        assert_eq!(
            check(values, closed, 3),
            (Err(SHORT), None, Some((12, "prefix_replay_toolchain_names")))
        );
        assert_eq!(check(values, closed, 16), (Ok(left), Some(right), None));
    }
}
