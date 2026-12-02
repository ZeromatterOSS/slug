//! Keep a frozen anchor for each root that cannot be recovered from an earlier
//! root's exact children. Logical slots and executable roots stay stable.
use std::mem::size_of;

use slug_build_api_v2::published_value::*;
use slug_loading_v2::provider::StarlarkDepset;
use slug_loading_v2::provider::StarlarkDepsetSuccessorGen as Successor;
use starlark::eval::ExecutionLimit;
use starlark::values::FrozenValue;
use starlark::values::OwnedFrozenValue;
use starlark::values::Value;
use starlark::values::ValueLike;
use starlark::values::list::ListRef;
use starlark::values::tuple::TupleRef;
use starlark_map::unordered_map::UnorderedMap;

const BLOCK_SIZE: usize = u64::BITS as usize;

#[derive(Default)]
pub(crate) struct RootLayout {
    omitted: usize,
    blocks: Box<[RootBlock]>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RootBlock {
    omitted: u64,
    preceding: u32,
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
}

impl RootLayout {
    pub(crate) fn pack(
        mut blocks: Vec<RootBlock>,
        roots: &mut Vec<Value<'_>>,
        graph: &mut PublishedValueArenaBuilder,
    ) -> Result<Self, String> {
        let mut omitted = 0u32;
        for block in &mut blocks {
            graph.charge_visit().map_err(|e| e.to_string())?;
            block.preceding = omitted;
            omitted += block.omitted.count_ones();
        }
        let omitted = omitted as usize;
        let bytes = blocks.len() * size_of::<RootBlock>();
        if omitted <= blocks.len() || omitted * size_of::<Value<'_>>() <= bytes {
            return Ok(Self::default());
        }
        graph.charge_bytes(bytes).map_err(|e| e.to_string())?;
        let layout = Self {
            omitted,
            blocks: blocks.into_boxed_slice(),
        };
        // The original producer charge prepaid each logical value encounter.
        // Filter the draft before allocating the tuple on the Starlark heap.
        let mut slots = 0..roots.len();
        roots.retain(|_| layout.anchor_index(slots.next().unwrap()).is_some());
        Ok(layout)
    }

    pub(super) fn root_count(&self, anchors: usize) -> usize {
        anchors + self.omitted
    }

    pub(super) fn retained_records(&self, anchors: usize) -> usize {
        anchors + self.blocks.len()
    }

    pub(super) fn anchor_index(&self, slot: usize) -> Option<usize> {
        let Some(block) = self.blocks.get(slot / BLOCK_SIZE) else {
            return Some(slot - self.omitted);
        };
        let bit = 1u64 << (slot % BLOCK_SIZE);
        (block.omitted & bit == 0).then(|| {
            slot - block.preceding as usize - (block.omitted & (bit - 1)).count_ones() as usize
        })
    }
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
    values: UnorderedMap<PublishedArenaIdentity, Box<[Option<FrozenValue>]>>,
    charged_bytes: usize,
    map_credit: usize,
}

impl OriginalReplay {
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
        if let Some(anchor) = binding.layout.anchor_index(slot) {
            return Ok(binding.owned_anchor(anchor));
        }

        let key = arena.identity();
        let value = if let Some(values) = self.values.get(&key) {
            values[slot]
        } else {
            let map_credit = super::project::budget::map_peak::<
                PublishedArenaIdentity,
                Box<[Option<FrozenValue>]>,
            >(self.values.len() + 1)?;
            let bytes = binding.root_count * size_of::<Option<FrozenValue>>()
                + (map_credit - self.map_credit);
            let next = self.charged_bytes + bytes;
            if next > BYTE_LIMIT {
                return Err("combined original root replay byte limit".to_owned().into());
            }
            charge(arena.local_nodes().len() + binding.root_count, bytes)?;
            self.charged_bytes = next;
            self.map_credit = map_credit;
            let values = decode(arena, binding, &mut charge)?;
            let value = values[slot];
            self.values.insert(key, values);
            value
        };
        let value = value.ok_or_else(|| "publication root lacks an owning edge".to_owned())?;
        Ok(binding.roots.map(|_| value))
    }
}

#[inline(never)]
fn decode(
    arena: &PublishedValueArena,
    binding: &super::StarlarkPublishedOriginals,
    charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
) -> Result<Box<[Option<FrozenValue>]>, ReplayError> {
    let anchors = TupleRef::from_value(binding.roots.value()).expect("checked frozen tuple");
    let mut values = vec![None; binding.root_count].into_boxed_slice();
    for (id, row) in arena.local_nodes() {
        let Some(slot) = arena.original_slot(id).map(PublishedRootSlot::index) else {
            continue;
        };
        let parent = if let Some(index) = binding.layout.anchor_index(slot) {
            anchors.content()[index]
        } else if let Some(parent) = values[slot] {
            FrozenValue::to_value(parent)
        } else {
            return Err("publication root lacks an earlier owning edge"
                .to_owned()
                .into());
        };
        visit_children(arena, row, parent, charge, |edge, child| {
            let PublishedEdge::Local(id) = edge else {
                return Ok(());
            };
            let child_slot = arena.original_slot(id).map(PublishedRootSlot::index);
            if let Some(child_slot) = child_slot
                && child_slot > slot
                && binding.layout.anchor_index(child_slot).is_none()
            {
                let child = child
                    .unpack_frozen()
                    .ok_or("publication child is not frozen")?;
                if let Some(prior) = values[child_slot]
                    && !FrozenValue::to_value(prior).ptr_eq(child.to_value())
                {
                    return Err("publication child occurrence changed during freeze".to_owned());
                }
                values[child_slot] = Some(child);
            }
            Ok(())
        })?;
    }
    Ok(values)
}

fn visit_children<'v>(
    arena: &PublishedValueArena,
    row: &PublishedNode,
    parent: Value<'v>,
    charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
    mut visit: impl FnMut(PublishedEdge, Value<'v>) -> Result<(), String>,
) -> Result<(), ReplayError> {
    let edges = |range| arena.edges(range).map_err(|e| e.to_string());
    match row {
        PublishedNode::List(range) | PublishedNode::Tuple(range) => {
            let children = if matches!(row, PublishedNode::List(_)) {
                ListRef::from_value(parent).map(ListRef::content)
            } else {
                TupleRef::from_value(parent).map(TupleRef::content)
            }
            .ok_or_else(|| "original sequence kind changed during freeze".to_owned())?;
            let edges = edges(*range)?;
            if children.len() != edges.len() {
                return Err("original sequence length changed during freeze"
                    .to_owned()
                    .into());
            }
            charge(edges.len(), 0)?;
            for (edge, &child) in edges.iter().zip(children) {
                visit(edge, child)?;
            }
        }
        PublishedNode::Provider(provider) => {
            let edges = edges(provider.values)?;
            charge(edges.len(), 0)?;
            let comparisons = 2 + edges.len().max(1).ilog2() as usize;
            let work = provider
                .names
                .iter()
                .map(|name| 1 + name.len().div_ceil(256))
                .sum::<usize>();
            charge(work * comparisons, 0)?;
            super::visit_original_provider_fields(parent, &mut |name, child| {
                let index = provider
                    .names
                    .binary_search_by(|field| field.as_str().cmp(name))
                    .map_err(|_| "original provider field changed during freeze".to_owned())?;
                visit(
                    edges
                        .get(index)
                        .ok_or_else(|| "original provider edge missing".to_owned())?,
                    child,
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
            charge(providers.len(), 0)?;
            for (provider, (_, child)) in providers.iter().zip(views.iter()) {
                visit(provider.view(), child.to_value())?;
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
            charge(1, 0)?;
            visit(target.default_view().view(), child.to_value())?;
        }
        PublishedNode::Depset(depset) => {
            let view = StarlarkDepset::borrow_from_value(parent)
                .ok_or_else(|| "original depset kind changed during freeze".to_owned())?;
            let inputs = arena.depset_inputs(depset).map_err(|e| e.to_string())?;
            if view.successor_count() != inputs.len()
                || view.order != depset.order
                || view.depth != depset.depth
                || !view.occurrence.shares_with(&depset.occurrence)
            {
                return Err("original depset metadata changed during freeze"
                    .to_owned()
                    .into());
            }
            charge(inputs.len(), 0)?;
            for (index, input) in inputs.iter().enumerate() {
                let child = match view.successor(index) {
                    Some(Successor::Direct(value)) if !input.is_transitive() => value,
                    Some(Successor::Transitive(value)) if input.is_transitive() => value,
                    _ => {
                        return Err("original depset relation changed during freeze"
                            .to_owned()
                            .into());
                    }
                };
                visit(input.edge(), child)?;
            }
        }
        _ => {}
    }
    Ok(())
}
