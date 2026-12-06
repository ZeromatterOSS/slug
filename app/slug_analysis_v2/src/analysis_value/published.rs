//! Original frozen values owned by a sealed publication. Execution stays in the
//! destination's ordinary evaluator; this binding has no invocation interface.
pub(crate) mod original_roots;
pub(crate) mod project;

use std::any::Any;
use std::fmt;
use std::num::NonZeroU32;
use std::num::NonZeroUsize;
use std::sync::Arc;

use compact_str::CompactString;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::published_value::PublishedArenaIdentity;
use slug_build_api_v2::published_value::PublishedBuiltinProviderId;
use slug_build_api_v2::published_value::PublishedDepset;
use slug_build_api_v2::published_value::PublishedEdge;
use slug_build_api_v2::published_value::PublishedImportId;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedNodeId;
use slug_build_api_v2::published_value::PublishedOriginalBinding;
use slug_build_api_v2::published_value::PublishedProviderIdentity;
use slug_build_api_v2::published_value::PublishedRootSlot;
use slug_build_api_v2::published_value::PublishedValueArena;
use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_loading_v2::provider::StarlarkDepset;
use slug_loading_v2::provider::StarlarkDepsetSuccessorGen;
#[cfg(test)]
use starlark::values::FrozenHeap;
use starlark::values::FrozenValue;
use starlark::values::OwnedFrozenValue;
use starlark::values::ValueLike;
use starlark::values::tuple::TupleRef;
use starlark_map::unordered_map::UnorderedMap;

use self::original_roots::ReplayError;
use self::original_roots::RootLayout;

/// Exact frozen provider roots and depsets restored in this rule evaluation.
/// Arena slots keep the original arenas and frozen heaps alive.
#[derive(Default)]
pub(crate) struct CaptureOrigins {
    values: UnorderedMap<NonZeroUsize, Option<CapturedValue>>,
    bytes: usize,
    arenas: CapturedArenas,
    file_target_scan_rows: usize,
    source_shards: bool,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(crate) struct CapturedValue {
    arena: NonZeroU32,
    node: PublishedNodeId,
}

impl CapturedValue {
    pub(crate) fn arena_slot(self) -> NonZeroU32 {
        self.arena
    }
}

#[derive(Default)]
struct CapturedArenas {
    slots: UnorderedMap<PublishedArenaIdentity, NonZeroU32>,
    entries: Vec<CapturedArena>,
    bytes: usize,
}

struct CapturedArena {
    guard: PublishedValueArena,
    import: Option<PublishedImportId>,
    file_targets_scanned: bool,
    source_shard: bool,
}

impl CapturedArenas {
    fn get(&self, slot: NonZeroU32) -> &CapturedArena {
        &self.entries[slot.get() as usize - 1]
    }

    fn get_mut(&mut self, slot: NonZeroU32) -> &mut CapturedArena {
        &mut self.entries[slot.get() as usize - 1]
    }

    fn growth_bytes(&self) -> Result<usize, ReplayError> {
        let len = self.entries.len() + 1;
        project::budget::map_peak::<PublishedArenaIdentity, NonZeroU32>(len)?
            .checked_add(project::budget::vec_peak::<CapturedArena>(len)?)
            .ok_or_else(|| "capture arena forecast".to_owned().into())
    }

    fn insert(
        &mut self,
        key: PublishedArenaIdentity,
        arena: &PublishedValueArena,
        bytes: usize,
    ) -> NonZeroU32 {
        // Every slot has passed the projection storage forecast.
        let slot = NonZeroU32::new(u32::try_from(self.entries.len() + 1).unwrap()).unwrap();
        self.entries.push(CapturedArena {
            guard: arena.clone(),
            import: None,
            file_targets_scanned: false,
            source_shard: false,
        });
        self.slots.insert(key, slot);
        self.bytes = bytes;
        slot
    }

    fn capture(
        &mut self,
        original: &PublishedValueRef,
        slot: Option<NonZeroU32>,
        charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<CapturedValue, ReplayError> {
        let arena = if let Some(slot) = slot {
            debug_assert!(self.get(slot).guard.identity() == original.arena().identity());
            slot
        } else {
            charge(1, 0)?;
            let key = original.arena().identity();
            if let Some(&slot) = self.slots.get(&key) {
                slot
            } else {
                let bytes = self.growth_bytes()?;
                charge(0, bytes - self.bytes)?;
                self.insert(key, original.arena(), bytes)
            }
        };
        Ok(CapturedValue {
            arena,
            node: original.node_id(),
        })
    }
}

enum FileDepsetOrigin {
    Local(FrozenValue, PublishedNodeId),
    Imported(FrozenValue, PublishedValueRef),
}

fn push_file_origin(
    entries: &mut Vec<FileDepsetOrigin>,
    entry: FileDepsetOrigin,
    charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
) -> Result<(), ReplayError> {
    let capacity = entries.capacity();
    if entries.len() == capacity {
        let next = (2 * capacity).max(4);
        let bytes = project::budget::vec_peak::<FileDepsetOrigin>(next)?;
        let prior = if capacity == 0 {
            0
        } else {
            project::budget::vec_peak::<FileDepsetOrigin>(capacity)?
        };
        charge(0, bytes - prior)?;
        entries.reserve_exact(next - capacity);
    }
    entries.push(entry);
    Ok(())
}

impl CaptureOrigins {
    pub(crate) fn remember_file_targets(
        &mut self,
        arena: &PublishedValueArena,
        replay: &mut original_roots::OriginalReplay,
        mut charge: impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<(), ReplayError> {
        if self
            .arenas
            .slots
            .get(&arena.identity())
            .is_some_and(|slot| self.arenas.get(*slot).file_targets_scanned)
        {
            return Ok(());
        }
        let depth = arena.shape().depth + 1;
        let bytes = depth * std::mem::size_of::<std::slice::Iter<'_, PublishedValueArena>>();
        replay.reserve_scratch(bytes, || charge(1, bytes))?;
        let mut pending = Vec::with_capacity(depth);
        pending.push(std::slice::from_ref(arena).iter());
        while let Some(siblings) = pending.last_mut() {
            let Some(arena) = siblings.next() else {
                pending.pop();
                continue;
            };
            charge(1, 0)?;
            if self.scan_file_target_arena(arena, replay, &mut charge)?
                && !arena.imports().is_empty()
            {
                if pending.len() == depth {
                    return Err("file target import depth".to_owned().into());
                }
                pending.push(arena.imports().iter());
            }
        }
        Ok(())
    }

    fn scan_file_target_arena(
        &mut self,
        arena: &PublishedValueArena,
        replay: &mut original_roots::OriginalReplay,
        mut charge: impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<bool, ReplayError> {
        let key = arena.identity();
        let slot = self.arenas.slots.get(&key).copied();
        if slot.is_some_and(|slot| self.arenas.get(slot).file_targets_scanned) {
            return Ok(false);
        }
        let rows = arena.local_nodes().len();
        let Some(total) = self
            .file_target_scan_rows
            .checked_add(rows)
            .filter(|total| *total <= slug_build_api_v2::published_value::NODE_LIMIT)
        else {
            return Ok(false);
        };
        let next = if slot.is_some() {
            self.arenas.bytes
        } else {
            self.arenas.growth_bytes()?
        };
        let bytes = next - self.arenas.bytes;
        replay.reserve_scratch(bytes, || charge(rows + 1, bytes))?;
        self.file_target_scan_rows = total;
        let slot = slot.unwrap_or_else(|| self.arenas.insert(key, arena, next));
        if arena.imports().is_empty()
            && arena.owners().is_empty()
            && arena.sources().is_empty()
            && arena
                .local_nodes()
                .next()
                .is_some_and(|(_, row)| matches!(row, PublishedNode::SourceArtifact(_)))
        {
            charge(rows, 0)?;
            if arena
                .local_nodes()
                .all(|(_, row)| matches!(row, PublishedNode::SourceArtifact(_)))
                && let Some(binding) = arena
                    .originals()
                    .as_any()
                    .downcast_ref::<StarlarkPublishedOriginals>()
            {
                self.arenas.get_mut(slot).source_shard = true;
                self.source_shards = true;
                for (id, _) in arena.local_nodes() {
                    let Some(occurrence) = arena
                        .original_slot(id)
                        .and_then(|root| binding.anchored_occurrence(root))
                    else {
                        continue;
                    };
                    let origin = arena.value(id).map_err(|error| error.to_string())?;
                    self.record_occurrence(
                        occurrence,
                        Some(&origin),
                        Some(slot),
                        &mut |work, bytes| replay.reserve_scratch(bytes, || charge(work, bytes)),
                    )?;
                }
                self.arenas.get_mut(slot).file_targets_scanned = true;
                return Ok(true);
            }
        }
        for (id, node) in arena.local_nodes() {
            if !matches!(node, PublishedNode::FileTarget(_)) {
                continue;
            }
            let origin = arena.value(id).map_err(|error| error.to_string())?;
            let owned = replay.owned_root(&origin, &mut charge)?;
            let value = owned
                .value()
                .unpack_frozen()
                .ok_or_else(|| "mutable file target origin".to_owned())?;
            self.record_in(value, Some(&origin), Some(slot), &mut |work, bytes| {
                replay.reserve_scratch(bytes, || charge(work, bytes))
            })?;
        }
        self.arenas.get_mut(slot).file_targets_scanned = true;
        Ok(true)
    }

    pub(crate) fn remember(
        &mut self,
        value: FrozenValue,
        original: &PublishedValueRef,
        mut charge: impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<(), ReplayError> {
        match original.node() {
            PublishedNode::Depset(depset) if self_contained_depset(depset) => {
                return self.record(value, Some(original), &mut charge);
            }
            PublishedNode::Provider(_) => self.record(value, Some(original), &mut charge)?,
            _ => return Ok(()),
        }
        let mut admission_error = None;
        let fields = original_roots::visit_children(
            original.arena(),
            original.node(),
            value.to_value(),
            &mut charge,
            |edge, value, charge| {
                let origin = original.arena().resolve(edge).map_err(|e| e.to_string())?;
                if let PublishedNode::Depset(depset) = origin.node()
                    && self_contained_depset(depset)
                {
                    let frozen = value
                        .unpack_frozen()
                        .ok_or("original depset field is mutable")?;
                    let view = slug_loading_v2::provider::StarlarkDepset::borrow_from_value(value)
                        .ok_or("original depset field changed kind")?;
                    if view.order != depset.order
                        || view.depth != depset.depth
                        || !view.occurrence.shares_with(&depset.occurrence)
                    {
                        return Err("original depset field changed occurrence".into());
                    }
                    self.record_depset_field(frozen, &origin, depset, charge)
                        .map_err(|error| {
                            admission_error = Some(error);
                            "original depset origin exceeds replay budget".to_owned()
                        })?;
                }
                Ok(())
            },
        );
        admission_error.map_or(fields, Err)
    }

    fn record_depset_field(
        &mut self,
        value: FrozenValue,
        origin: &PublishedValueRef,
        depset: &PublishedDepset,
        charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<(), ReplayError> {
        let arena = origin.arena();
        let inputs = arena
            .depset_inputs(depset)
            .map_err(|error| error.to_string())?;
        if depset.element_type != AnalysisValueType::Artifact
            || arena.local_nodes().len() <= 2 * (inputs.len() + 1)
        {
            return self.record(value, Some(origin), charge);
        }
        charge(1, 0)?;
        if matches!(self.values.get(&value.occurrence_key()), Some(None)) {
            return Ok(());
        }
        // The original replay already counted the arena bodies seen by this
        // consumer. Rebuild deeper local inputs when that footprint leaves
        // less than a comparable arena's worth of room for its new rows.
        let rebuild_local_inputs = self
            .file_target_scan_rows
            .saturating_add(2 * arena.local_nodes().len())
            > slug_build_api_v2::published_value::NODE_LIMIT;
        let Some(entries) =
            Self::plan_file_depset_field(value, origin, rebuild_local_inputs, charge)?
        else {
            return self.record(value, Some(origin), charge);
        };
        for entry in entries {
            match entry {
                FileDepsetOrigin::Local(value, _) => self.record(value, None, charge)?,
                FileDepsetOrigin::Imported(value, origin) => {
                    self.record(value, Some(&origin), charge)?;
                }
            }
        }
        Ok(())
    }

    fn plan_file_depset_field(
        value: FrozenValue,
        origin: &PublishedValueRef,
        rebuild_local_inputs: bool,
        charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<Option<Vec<FileDepsetOrigin>>, ReplayError> {
        let arena = origin.arena();
        // Rebuild only the local portion. Stop the forecast before checking
        // as many descriptors as borrowing the existing arena would retain.
        let mut remaining = (arena.local_nodes().len() - 1) / 2;
        let mut entries = Vec::new();
        let words = if rebuild_local_inputs {
            arena.local_nodes().len().div_ceil(u64::BITS as usize)
        } else {
            0
        };
        charge(0, words * std::mem::size_of::<u64>())?;
        let mut seen = vec![0u64; words];
        let mut position = 0;
        let root = origin.node_id();
        push_file_origin(&mut entries, FileDepsetOrigin::Local(value, root), charge)?;
        if rebuild_local_inputs {
            seen[root.index() / 64] |= 1 << (root.index() % 64);
        }
        while let Some(entry) = entries.get(position) {
            position += 1;
            let FileDepsetOrigin::Local(value, node) = *entry else {
                continue;
            };
            let PublishedNode::Depset(depset) = arena.node(node).map_err(|e| e.to_string())? else {
                return Ok(None);
            };
            let inputs = arena.depset_inputs(depset).map_err(|e| e.to_string())?;
            let work = inputs.len() + 1;
            if work > remaining {
                return Ok(None);
            }
            remaining -= work;
            charge(work, 0)?;
            let view = StarlarkDepset::borrow_from_value(value.to_value())
                .ok_or_else(|| "original File depset changed kind".to_owned())?;
            if view.order != depset.order
                || view.depth != depset.depth
                || !view.occurrence.shares_with(&depset.occurrence)
                || view.successor_count() != inputs.len()
            {
                return Err("original File depset changed occurrence".to_owned().into());
            }
            for (index, input) in inputs.iter().enumerate() {
                let child = match (input.is_transitive(), view.successor(index)) {
                    (false, Some(StarlarkDepsetSuccessorGen::Direct(_))) => continue,
                    (true, Some(StarlarkDepsetSuccessorGen::Transitive(child))) => child,
                    _ => return Err("original File depset relation changed".to_owned().into()),
                };
                let frozen = child
                    .unpack_frozen()
                    .ok_or_else(|| "original File depset input is mutable".to_owned())?;
                let child_origin = arena.resolve(input.edge()).map_err(|e| e.to_string())?;
                let PublishedNode::Depset(child_depset) = child_origin.node() else {
                    return Ok(None);
                };
                let entry = match input.edge() {
                    PublishedEdge::Local(_) if !rebuild_local_inputs => return Ok(None),
                    PublishedEdge::Local(id) => {
                        let word = &mut seen[id.index() / 64];
                        let bit = 1 << (id.index() % 64);
                        if *word & bit != 0 {
                            continue;
                        }
                        *word |= bit;
                        FileDepsetOrigin::Local(frozen, id)
                    }
                    PublishedEdge::Imported { .. } => {
                        let view = StarlarkDepset::borrow_from_value(child)
                            .ok_or_else(|| "original File depset input changed kind".to_owned())?;
                        if view.order != child_depset.order
                            || view.depth != child_depset.depth
                            || !view.occurrence.shares_with(&child_depset.occurrence)
                        {
                            return Err("original File depset input changed occurrence"
                                .to_owned()
                                .into());
                        }
                        FileDepsetOrigin::Imported(frozen, child_origin)
                    }
                };
                push_file_origin(&mut entries, entry, charge)?;
            }
        }
        Ok(Some(entries))
    }

    fn record(
        &mut self,
        value: FrozenValue,
        original: Option<&PublishedValueRef>,
        charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<(), ReplayError> {
        self.record_in(value, original, None, charge)
    }

    fn record_in(
        &mut self,
        value: FrozenValue,
        original: Option<&PublishedValueRef>,
        slot: Option<NonZeroU32>,
        charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<(), ReplayError> {
        self.record_occurrence(value.occurrence_key(), original, slot, charge)
    }

    fn record_occurrence(
        &mut self,
        key: NonZeroUsize,
        original: Option<&PublishedValueRef>,
        slot: Option<NonZeroU32>,
        charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<(), ReplayError> {
        charge(1, 0)?;
        if let Some(previous) = self.values.get_mut(&key) {
            let Some(original) = original else {
                *previous = None;
                return Ok(());
            };
            if let Some(prior) = *previous {
                let guard = &self.arenas.get(prior.arena).guard;
                if prior.node == original.node_id()
                    && guard.identity() == original.arena().identity()
                {
                    return Ok(());
                }
                if matches!(
                    (
                        guard.node(prior.node).expect("guarded captured node"),
                        original.node()
                    ),
                    (PublishedNode::FileTarget(_), PublishedNode::FileTarget(_))
                        | (
                            PublishedNode::SourceArtifact(_),
                            PublishedNode::SourceArtifact(_)
                        )
                ) {
                    // Each binding owns this exact original. Prefer the
                    // smaller closure, including the number of rows to borrow.
                    if original.arena().shape().visits < guard.shape().visits {
                        *previous = Some(self.arenas.capture(original, slot, charge)?);
                    }
                } else {
                    *previous = None;
                }
            }
        } else if self.values.len() < slug_build_api_v2::published_value::NODE_LIMIT {
            let bytes = project::budget::map_peak::<NonZeroUsize, Option<CapturedValue>>(
                self.values.len() + 1,
            )?;
            let original = original
                .map(|original| self.arenas.capture(original, slot, charge))
                .transpose()?;
            charge(0, bytes - self.bytes)?;
            self.bytes = bytes;
            self.values.insert(key, original);
        }
        Ok(())
    }

    pub(crate) fn get(&self, value: starlark::values::Value<'_>) -> Option<CapturedValue> {
        let frozen = value.unpack_frozen()?;
        self.values.get(&frozen.occurrence_key()).copied().flatten()
    }

    pub(crate) fn has_source_shards(&self) -> bool {
        self.source_shards
    }

    pub(crate) fn source_in_shard(
        &self,
        value: starlark::values::Value<'_>,
    ) -> Option<CapturedValue> {
        let captured = self.get(value)?;
        self.arenas
            .get(captured.arena)
            .source_shard
            .then_some(captured)
    }

    pub(crate) fn source_shard_rows(&self, slot: NonZeroU32) -> usize {
        let arena = self.arenas.get(slot);
        debug_assert!(arena.source_shard);
        arena.guard.local_nodes().len()
    }

    pub(crate) fn node(&self, value: CapturedValue) -> &PublishedNode {
        self.arenas
            .get(value.arena)
            .guard
            .node(value.node)
            .expect("guarded captured node")
    }

    pub(crate) fn import_edge(
        &mut self,
        value: CapturedValue,
        graph: &mut PublishedValueArenaBuilder,
    ) -> Result<PublishedEdge, PublishedValueError> {
        let origin = self.arenas.get_mut(value.arena);
        // The caller has paid for the value encounter. Reuse the coordinate
        // only while this draft owns the exact arena registered there.
        let arena = if let Some(id) = origin
            .import
            .filter(|id| graph.matches_import(*id, &origin.guard))
        {
            id
        } else {
            let id = graph.import(origin.guard.clone())?;
            origin.import = Some(id);
            id
        };
        Ok(PublishedEdge::Imported {
            arena,
            node: value.node,
        })
    }

    pub(crate) fn scratch_bytes(&self) -> usize {
        self.bytes + self.arenas.bytes
    }
}

fn self_contained_depset(depset: &PublishedDepset) -> bool {
    matches!(
        depset.element_type,
        AnalysisValueType::Empty
            | AnalysisValueType::None
            | AnalysisValueType::Boolean
            | AnalysisValueType::Integer
            | AnalysisValueType::Float
            | AnalysisValueType::String
            | AnalysisValueType::Label
            | AnalysisValueType::Artifact
            | AnalysisValueType::ArtifactRoot
    )
}

pub(crate) struct StarlarkPublishedOriginals {
    roots: OwnedFrozenValue,
    root_count: usize,
    anchor_count: usize,
    layout: RootLayout,
    imports: Arc<[PublishedValueArena]>,
}

impl fmt::Debug for StarlarkPublishedOriginals {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StarlarkPublishedOriginals")
            .field("root_count", &self.root_count)
            .field("anchor_count", &self.anchor_count)
            .field("imports", &self.imports.len())
            .finish_non_exhaustive()
    }
}

impl StarlarkPublishedOriginals {
    #[cfg(test)]
    pub(crate) fn new(
        roots: OwnedFrozenValue,
        imports: Arc<[PublishedValueArena]>,
    ) -> Result<Self, String> {
        Self::with_layout(roots, RootLayout::default(), imports)
    }

    pub(crate) fn with_layout(
        roots: OwnedFrozenValue,
        layout: RootLayout,
        imports: Arc<[PublishedValueArena]>,
    ) -> Result<Self, String> {
        let tuple = TupleRef::from_value(roots.value())
            .ok_or("publication original roots must be a frozen tuple")?;
        let anchor_count = tuple.len();
        let root_count = layout.root_count(anchor_count);
        if root_count > slug_build_api_v2::callable_graph::CALLABLE_GRAPH_NODE_LIMIT {
            return Err("publication original root count limit".into());
        }
        if tuple.iter().any(|value| value.unpack_frozen().is_none()) {
            return Err("publication original tuple contains a mutable root".into());
        }
        Ok(Self {
            roots,
            root_count,
            anchor_count,
            layout,
            imports,
        })
    }

    pub(crate) fn owned_root(&self, index: usize) -> Result<OwnedFrozenValue, String> {
        if index >= self.root_count {
            return Err("publication original root slot is out of bounds".into());
        }
        let anchor = self
            .layout
            .anchor_index(index)
            .ok_or("publication executable has no anchor")?;
        Ok(self.owned_anchor(anchor))
    }

    fn owned_anchor(&self, anchor: usize) -> OwnedFrozenValue {
        self.roots.map(|tuple| {
            TupleRef::from_value(tuple.to_value())
                .expect("validated frozen tuple")
                .content()[anchor]
                .unpack_frozen()
                .expect("validated frozen root")
        })
    }
}

impl PublishedOriginalBinding for StarlarkPublishedOriginals {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn root_count(&self) -> usize {
        self.root_count
    }
    fn retained_root_records(&self) -> usize {
        self.layout.retained_records(self.anchor_count)
    }
    fn imported_arenas(&self) -> &[PublishedValueArena] {
        &self.imports
    }

    fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
        let anchor = self.layout.anchor_index(slot.index())?;
        let tuple = TupleRef::from_value(self.roots.value())?;
        Some(
            tuple
                .content()
                .get(anchor)?
                .unpack_frozen()?
                .occurrence_key(),
        )
    }

    fn decode_occurrences(
        &self,
        arena: &PublishedValueArena,
        charge_work: &mut dyn FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<Box<[Option<NonZeroUsize>]>>, PublishedValueError> {
        let mut refusal = None;
        let values = original_roots::decode(arena, self, &mut |work, _| {
            charge_work(work).map_err(|error| {
                refusal = Some(error);
                "original occurrence comparison work limit"
                    .to_owned()
                    .into()
            })
        });
        let values = values.map_err(|_| {
            refusal.unwrap_or(PublishedValueError::Invalid("original occurrence bindings"))
        })?;
        Ok(Some(
            values
                .into_vec()
                .into_iter()
                .map(|value| value.map(FrozenValue::occurrence_key))
                .collect(),
        ))
    }
}

#[cfg(test)]
pub(crate) fn materialize_original(
    original: &PublishedValueRef,
    heap: &FrozenHeap,
) -> Result<FrozenValue, String> {
    original_roots::OriginalReplay::default()
        .owned_root(original, |_, _| Ok(()))
        .map_err(original_roots::ReplayError::message)?
        .owned_value(heap)
        .unpack_frozen()
        .ok_or_else(|| "original publication root is not frozen".into())
}

/// Borrow complete physical views before descriptor traversal allocates rows.
pub(crate) fn configured_target_view<'v>(
    value: starlark::values::Value<'v>,
) -> Option<(
    &'v slug_build_api_v2::ConfiguredTargetValue,
    &'v starlark_map::small_map::SmallMap<slug_build_api_v2::ProviderIdentity, FrozenValue>,
)> {
    let value = super::AnalysisConfiguredTargetValue::from_value(value)?;
    Some((&value.retained, &value.providers))
}

pub(crate) fn runfiles_value(
    value: starlark::values::Value<'_>,
) -> Option<(
    &slug_build_api_v2::RetainedRunfiles,
    &slug_build_api_v2::RunfilesOccurrence,
)> {
    let value = super::StarlarkRunfiles::from_value(value)?;
    Some((value.value.retained(), value.value.occurrence()))
}

const FILES_TO_RUN_FIELDS: [&str; 3] = ["executable", "runfiles_manifest", "repo_mapping_manifest"];

pub(crate) fn provider_header(
    value: starlark::values::Value<'_>,
) -> Option<(
    PublishedProviderIdentity,
    usize,
    Option<&slug_build_api_v2::FilesToRunProvider>,
    Option<&Arc<[CompactString]>>,
)> {
    if super::EmptyInstrumentedFiles::from_value(value).is_some() {
        let id = PublishedBuiltinProviderId::InstrumentedFilesInfo;
        return Some((
            PublishedProviderIdentity::Builtin(id),
            2,
            None,
            id.fixed_names(),
        ));
    }
    if let Some(value) = super::BuiltinProviderView::from_value(value) {
        return Some((
            value.identity.clone(),
            value.fields.iter().len(),
            None,
            value.identity.fixed_names(),
        ));
    }
    if let Some(value) = super::StarlarkFilesToRunProvider::from_value(value) {
        let id = PublishedBuiltinProviderId::FilesToRunProvider;
        return Some((
            PublishedProviderIdentity::Builtin(id),
            3,
            Some(&value.retained),
            id.fixed_names(),
        ));
    }
    None
}
pub(crate) fn visit_provider_fields<'v>(
    value: starlark::values::Value<'v>,
    visitor: &mut dyn FnMut(&'v str, starlark::values::Value<'v>) -> Result<(), String>,
) -> Result<bool, String> {
    if let Some(value) = super::EmptyInstrumentedFiles::from_value(value) {
        value.visit_fields(visitor)?;
        return Ok(true);
    }
    if let Some(value) = super::BuiltinProviderView::from_value(value) {
        for (name, value) in value.fields.iter() {
            visitor(name, value.to_value())?;
        }
        return Ok(true);
    }
    if let Some(value) = super::StarlarkFilesToRunProvider::from_value(value) {
        let values = [
            value.executable,
            value.runfiles_manifest,
            value.repo_mapping_manifest,
        ];
        for (name, value) in FILES_TO_RUN_FIELDS.into_iter().zip(values) {
            visitor(name, value.to_value())?;
        }
        return Ok(true);
    }
    Ok(false)
}

/// The producer and original replay borrow exactly the same physical fields.
pub(crate) fn visit_original_provider_fields<'v>(
    value: starlark::values::Value<'v>,
    visitor: &mut dyn FnMut(&'v str, starlark::values::Value<'v>) -> Result<(), String>,
) -> Result<(), String> {
    if slug_loading_v2::provider::visit_starlark_provider_fields(value, visitor)?
        || visit_provider_fields(value, visitor)?
    {
        return Ok(());
    }
    Err("provider header has no matching borrowed field visitor".into())
}

#[cfg(test)]
mod runfiles_tests;
