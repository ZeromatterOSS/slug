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
use slug_build_api_v2::published_value::ArenaFileRows;
use slug_build_api_v2::published_value::PublishedArenaIdentity;
use slug_build_api_v2::published_value::PublishedBuiltinProviderId;
use slug_build_api_v2::published_value::PublishedDepset;
use slug_build_api_v2::published_value::PublishedEdge;
use slug_build_api_v2::published_value::PublishedFileCoverIndex;
use slug_build_api_v2::published_value::PublishedImportId;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedNodeId;
use slug_build_api_v2::published_value::PublishedOccurrencePrefix;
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
    file_aliases: CapturedFileAliases,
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

#[derive(Clone, Copy)]
pub(crate) struct CapturedSourceImport {
    slot: NonZeroU32,
    import: PublishedImportId,
}

impl CapturedSourceImport {
    pub(crate) fn edge(self, value: CapturedValue) -> Result<PublishedEdge, PublishedValueError> {
        if value.arena != self.slot {
            return Err(PublishedValueError::Invalid(
                "captured source shard binding",
            ));
        }
        Ok(PublishedEdge::Imported {
            arena: self.import,
            node: value.node,
        })
    }
}

#[derive(Default)]
struct CapturedFileAliases {
    heads: UnorderedMap<NonZeroUsize, FileAliasHead>,
    links: Vec<FileAlias>,
    row_links: Vec<Option<NonZeroU32>>,
    bytes: usize,
}

#[derive(Clone, Copy)]
struct FileAliasHead {
    first: CapturedValue,
    last: NonZeroU32,
}

struct FileAlias {
    occurrence: NonZeroUsize,
    value: CapturedValue,
    next: Option<NonZeroU32>,
}

impl CapturedFileAliases {
    fn record(
        &mut self,
        occurrence: NonZeroUsize,
        first: CapturedValue,
        new: CapturedValue,
        arenas: &mut CapturedArenas,
        charge: &mut impl FnMut(usize, usize) -> Result<(), ReplayError>,
    ) -> Result<(), ReplayError> {
        if self.link_at(new, arenas).is_some() {
            return Ok(());
        }
        let head = self.heads.get(&occurrence).copied();
        let first = head.map_or(first, |head| head.first);
        if new == first {
            return Ok(());
        }
        let primary_rows = if head.is_none() {
            if self.link_at(first, arenas).is_some() {
                return Err("File coordinate has a different witness group"
                    .to_owned()
                    .into());
            }
            Self::row_index_growth(arenas, first)?
        } else {
            0
        };
        let alternate_rows = if primary_rows > 0 && new.arena == first.arena {
            0
        } else {
            Self::row_index_growth(arenas, new)?
        };
        let indexed_rows = self.row_links.len() + primary_rows + alternate_rows;
        if indexed_rows > slug_build_api_v2::published_value::NODE_LIMIT {
            return Err("File witness coordinates exceed the publication limit"
                .to_owned()
                .into());
        }
        let keys = self.heads.len() + usize::from(head.is_none());
        let links = self.links.len() + 1;
        let bytes = project::budget::vec_peak::<Option<NonZeroU32>>(indexed_rows)?
            + project::budget::map_peak::<NonZeroUsize, FileAliasHead>(keys)?
            + project::budget::vec_peak::<FileAlias>(links)?;
        let grow = indexed_rows > self.row_links.capacity();
        charge(1 + usize::from(grow), bytes - self.bytes)?;
        if grow {
            self.row_links.reserve(indexed_rows - self.row_links.len());
        }
        let last = u32::try_from(links)
            .ok()
            .and_then(NonZeroU32::new)
            .ok_or_else(|| "File alias index".to_owned())?;
        self.links.push(FileAlias {
            occurrence,
            value: new,
            next: head.map(|head| head.last),
        });
        self.index_link(new, last, arenas);
        if head.is_none() {
            // The direct slot borrows this link's exact occurrence. The
            // primary itself is only stored in the owning group.
            self.index_link(first, last, arenas);
        }
        self.heads.insert(occurrence, FileAliasHead { first, last });
        self.bytes = bytes;
        Ok(())
    }

    fn row_index_growth(
        arenas: &CapturedArenas,
        value: CapturedValue,
    ) -> Result<usize, ReplayError> {
        let arena = arenas.get(value.arena);
        let rows = arena.guard.local_nodes().len();
        if !arena.source_shard || value.node.index() >= rows {
            return Err("invalid guarded File coordinate".to_owned().into());
        }
        Ok(if arena.file_alias_rows.is_none() {
            rows
        } else {
            0
        })
    }

    fn index_link(&mut self, value: CapturedValue, link: NonZeroU32, arenas: &mut CapturedArenas) {
        let arena = arenas.get_mut(value.arena);
        let count = arena.guard.local_nodes().len();
        let offset = *arena.file_alias_rows.get_or_insert_with(|| {
            let start = self.row_links.len();
            self.row_links.resize(start + count, None);
            NonZeroU32::new((start + 1) as u32).expect("checked File witness pool")
        });
        let slot = offset.get() as usize - 1 + value.node.index();
        debug_assert!(self.row_links[slot].is_none());
        self.row_links[slot] = Some(link);
    }

    fn link_at(&self, value: CapturedValue, arenas: &CapturedArenas) -> Option<NonZeroU32> {
        let arena = arenas.get(value.arena);
        let start = arena.file_alias_rows?.get() as usize - 1;
        let rows = self
            .row_links
            .get(start..start + arena.guard.local_nodes().len())?;
        rows.get(value.node.index()).copied().flatten()
    }

    fn link(&self, index: NonZeroU32) -> &FileAlias {
        &self.links[index.get() as usize - 1]
    }
}

pub(crate) struct RegisteredFileCover<'a> {
    captures: &'a CaptureOrigins,
    by_import: Vec<Option<NonZeroU32>>,
    has_peers: bool,
}

impl RegisteredFileCover<'_> {
    fn coordinate(&self, edge: PublishedEdge) -> Option<CapturedValue> {
        let PublishedEdge::Imported { arena, node } = edge else {
            return None;
        };
        Some(CapturedValue {
            arena: self.by_import.get(arena.index()).copied().flatten()?,
            node,
        })
    }

    fn resolve(&self, value: CapturedValue) -> Option<PublishedEdge> {
        self.captures
            .arenas
            .get(value.arena)
            .import
            .filter(|id| self.by_import.get(id.index()) == Some(&Some(value.arena)))
            .map(|arena| PublishedEdge::Imported {
                arena,
                node: value.node,
            })
    }
}

impl PublishedFileCoverIndex for RegisteredFileCover<'_> {
    fn has_prior(&self, import: PublishedImportId) -> bool {
        self.by_import
            .get(import.index())
            .is_some_and(Option::is_some)
    }

    fn has_peers(&self) -> bool {
        self.has_peers
    }

    fn occurrence(&self, edge: PublishedEdge) -> Option<NonZeroUsize> {
        let aliases = &self.captures.file_aliases;
        let value = self.coordinate(edge)?;
        if let Some(index) = aliases.link_at(value, &self.captures.arenas) {
            return Some(aliases.link(index).occurrence);
        }
        if self.has_peers {
            let arena = &self.captures.arenas.get(value.arena).guard;
            return arena
                .originals()
                .anchored_occurrence(arena.original_slot(value.node)?);
        }
        None
    }

    fn visit_alternates(
        &self,
        source: PublishedEdge,
        occurrence: NonZeroUsize,
        visit: &mut dyn FnMut(Option<PublishedEdge>) -> Result<bool, PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        let aliases = &self.captures.file_aliases;
        let Some(head) = aliases.heads.get(&occurrence) else {
            if let Some(value) = self.captures.values.get(&occurrence).copied().flatten()
                && self.captures.arenas.get(value.arena).source_shard
                && let Some(alternate) = self.resolve(value)
                && alternate != source
            {
                visit(Some(alternate))?;
            }
            return Ok(());
        };
        let first = head.first;
        let last = aliases.link(head.last);
        if last.next.is_none()
            && let Some(source) = self.coordinate(source)
        {
            // A pair has exactly one other coordinate. Resolve only that
            // coordinate, even when its arena is outside this publication.
            let alternate = if source == first {
                Some(last.value)
            } else if source == last.value {
                Some(first)
            } else {
                None
            };
            if let Some(alternate) = alternate {
                visit(self.resolve(alternate))?;
                return Ok(());
            }
        }
        let mut current = Some(head.last);
        while let Some(index) = current {
            let link = aliases.link(index);
            if !visit(self.resolve(link.value))? {
                return Ok(());
            }
            current = link.next;
        }
        visit(self.resolve(first))?;
        Ok(())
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
    file_alias_rows: Option<NonZeroU32>,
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
            file_alias_rows: None,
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
        let file_rows = arena.file_rows();
        let source_binding = if file_rows == ArenaFileRows::SourceArtifactsOnly
            && arena.imports().is_empty()
            && arena.owners().is_empty()
            && arena.sources().is_empty()
        {
            arena
                .originals()
                .as_any()
                .downcast_ref::<StarlarkPublishedOriginals>()
        } else {
            None
        };
        let has_file_targets = file_rows == ArenaFileRows::FileTargets;
        let visits = if source_binding.is_some() || has_file_targets {
            rows + 1
        } else {
            1
        };
        replay.reserve_scratch(bytes, || charge(visits, bytes))?;
        self.file_target_scan_rows = total;
        let slot = slot.unwrap_or_else(|| self.arenas.insert(key, arena, next));
        if let Some(binding) = source_binding {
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
        } else if has_file_targets {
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
                    && (self_contained_depset(depset)
                        || depset.element_type == AnalysisValueType::Struct)
                {
                    let frozen = value
                        .unpack_frozen()
                        .ok_or("original depset field is mutable")?;
                    let view = slug_loading_v2::provider::StarlarkDepset::borrow_from_value(value)
                        .ok_or("original depset field changed kind")?;
                    let inputs = origin
                        .arena()
                        .depset_inputs(depset)
                        .map_err(|e| e.to_string())?;
                    if view.order != depset.order
                        || view.depth != depset.depth
                        || !view.occurrence.shares_with(&depset.occurrence)
                        || view.successor_count() != inputs.len()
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
                if let Some(arena) = slot
                    && arena != prior.arena
                    && self.arenas.get(arena).source_shard
                    && self.arenas.get(prior.arena).source_shard
                {
                    self.file_aliases.record(
                        key,
                        prior,
                        CapturedValue {
                            arena,
                            node: original.node_id(),
                        },
                        &mut self.arenas,
                        charge,
                    )?;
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

    pub(crate) fn registered_file_cover(
        &mut self,
        graph: &mut PublishedValueArenaBuilder,
    ) -> Result<Option<RegisteredFileCover<'_>>, String> {
        let has_peers = self.source_shards && graph.has_local_source_artifacts();
        if (!has_peers && self.file_aliases.heads.is_empty()) || graph.imports().is_empty() {
            return Ok(None);
        }
        let count = graph.imports().len();
        let bytes = project::budget::vec_peak::<Option<NonZeroU32>>(count)?;
        graph
            .producer_scratch()
            .charge_bytes(bytes)
            .map_err(|e| e.to_string())?;
        let mut by_import = Vec::with_capacity(count);
        let mut registered = 0;
        for index in 0..count {
            graph
                .producer_scratch()
                .charge_visit()
                .map_err(|e| e.to_string())?;
            let key = graph.imports()[index].identity();
            let slot = self.arenas.slots.get(&key).copied().filter(|&slot| {
                let arena = self.arenas.get(slot);
                arena.file_alias_rows.is_some() || (has_peers && arena.source_shard)
            });
            if let Some(slot) = slot {
                self.arenas.get_mut(slot).import =
                    Some(PublishedImportId::new(index).map_err(|e| e.to_string())?);
                registered += 1;
            }
            by_import.push(slot);
        }
        if registered == 0 || (registered == 1 && !has_peers) {
            return Ok(None);
        }
        Ok(Some(RegisteredFileCover {
            captures: self,
            by_import,
            has_peers,
        }))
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
        Ok(PublishedEdge::Imported {
            arena: origin.admit_import(graph)?,
            node: value.node,
        })
    }

    pub(crate) fn import_source_shard(
        &mut self,
        slot: NonZeroU32,
        graph: &mut PublishedValueArenaBuilder,
    ) -> Result<CapturedSourceImport, PublishedValueError> {
        let origin = self.arenas.get_mut(slot);
        if !origin.source_shard {
            return Err(PublishedValueError::Invalid("captured source shard"));
        }
        Ok(CapturedSourceImport {
            slot,
            import: origin.admit_import(graph)?,
        })
    }

    pub(crate) fn scratch_bytes(&self) -> usize {
        self.bytes + self.arenas.bytes + self.file_aliases.bytes
    }
}

impl CapturedArena {
    fn admit_import(
        &mut self,
        graph: &mut PublishedValueArenaBuilder,
    ) -> Result<PublishedImportId, PublishedValueError> {
        // The caller has paid for the value encounter. Reuse the coordinate
        // only while this draft owns the exact arena registered there.
        if let Some(id) = self
            .import
            .filter(|id| graph.matches_import(*id, &self.guard))
        {
            return Ok(id);
        }
        let id = graph.import(self.guard.clone())?;
        self.import = Some(id);
        Ok(id)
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

    fn occurrence_prefix(
        &self,
        arena: &PublishedValueArena,
        admit: &mut dyn FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<Box<dyn PublishedOccurrencePrefix>>, PublishedValueError> {
        original_roots::ReceiptOccurrencePrefix::admit(arena, self, admit)
    }

    fn occurrence_decode_peak_bytes(&self) -> Option<usize> {
        // The dense replay cells can overlap the final identity cells during conversion.
        self.root_count.checked_mul(
            std::mem::size_of::<Option<FrozenValue>>()
                + std::mem::size_of::<Option<NonZeroUsize>>(),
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

/// Ordered File occurrences joined to their exact retained native storage.
pub struct ReceiptDirectFileOccurrences {
    pub work: usize,
    pub count: usize,
    pub descriptor_leaders: [u8; 8],
    frozen_keys: [NonZeroUsize; 9],
    native_leaders: [u8; 8],
}

impl ReceiptDirectFileOccurrences {
    /// Wrapper, then ordered raw File occurrences. The caller keeps the same
    /// provider and wrapper arenas alive and never serializes these keys.
    pub fn frozen_keys(&self) -> &[NonZeroUsize] {
        &self.frozen_keys[..=self.count]
    }

    pub fn native_leaders(&self) -> &[u8] {
        &self.native_leaders[..self.count]
    }

    pub const WORK_LIMIT: usize = 1024;
}

/// Join an authenticated frozen provider field to the exact ordered native
/// direct File row already admitted from that provider's projection.
pub fn verified_direct_file_occurrences(
    provider: &PublishedValueRef,
    field: &str,
    wrapper: &PublishedValueRef,
    projected: &slug_build_api_v2::AnalysisDepset,
) -> Result<Option<ReceiptDirectFileOccurrences>, PublishedValueError> {
    let mut work = ReceiptDirectFileOccurrences::WORK_LIMIT;
    verified_direct_file_occurrences_with_work(provider, field, wrapper, projected, &mut work)
}

/// Spend actual verifier work, including any partial proof on refusal, within
/// the original local ceiling and the caller's live allowance.
#[doc(hidden)]
pub fn verified_direct_file_occurrences_with_work(
    provider: &PublishedValueRef,
    field: &str,
    wrapper: &PublishedValueRef,
    projected: &slug_build_api_v2::AnalysisDepset,
    work: &mut usize,
) -> Result<Option<ReceiptDirectFileOccurrences>, PublishedValueError> {
    let offered = (*work).min(ReceiptDirectFileOccurrences::WORK_LIMIT);
    let mut remaining = offered;
    let result = verified_direct_file_occurrences_bounded(
        provider, field, wrapper, projected, offered, &mut remaining,
    );
    *work -= offered - remaining;
    result
}

fn verified_direct_file_occurrences_bounded(
    provider: &PublishedValueRef,
    field: &str,
    wrapper: &PublishedValueRef,
    projected: &slug_build_api_v2::AnalysisDepset,
    offered: usize,
    remaining: &mut usize,
) -> Result<Option<ReceiptDirectFileOccurrences>, PublishedValueError> {
    use original_roots::visit_children;
    use slug_build_api_v2::ActionOutputKind;
    use slug_build_api_v2::AnalysisArtifact;
    use slug_build_api_v2::AnalysisDepsetSuccessor;
    use slug_build_api_v2::AnalysisValue;
    use slug_loading_v2::subrule_invocation::AnalysisArtifactValue;
    use starlark::eval::ExecutionLimit;

    const INVALID: PublishedValueError =
        PublishedValueError::Invalid("direct File occurrence probe");
    const MAX: usize = 8;

    fn anchor(value: &PublishedValueRef) -> Option<OwnedFrozenValue> {
        let binding = value
            .arena()
            .originals()
            .as_any()
            .downcast_ref::<StarlarkPublishedOriginals>()?;
        let anchor = binding
            .layout
            .anchor_index(value.original_slot()?.index())?;
        Some(binding.owned_anchor(anchor))
    }

    fn map_replay(error: ReplayError) -> PublishedValueError {
        match error {
            ReplayError::Limit(_) => PublishedValueError::Limit("direct File occurrence probe"),
            ReplayError::Invalid(_) => INVALID,
        }
    }

    let PublishedNode::Provider(provider_row) = provider.node() else {
        return Err(INVALID);
    };
    let arena = provider.arena();
    let index = provider_row.names.field_index(field).ok_or(INVALID)?;
    let edge = arena
        .edges(provider_row.values)?
        .get(index)
        .ok_or(INVALID)?;
    if provider_row.names.len() > 32 || !arena.resolve(edge)?.same_original(wrapper) {
        return Err(INVALID);
    }
    let PublishedNode::Depset(set) = wrapper.node() else {
        return Err(INVALID);
    };
    let inputs = wrapper.arena().depset_inputs(set)?;
    let count = inputs.len();
    if set.element_type != AnalysisValueType::Artifact
        || count == 0
        || count > MAX
        || inputs.iter().any(|input| input.is_transitive())
    {
        return Err(PublishedValueError::Unsupported(
            "direct File occurrence shape",
        ));
    }
    if projected.element_type() != set.element_type
        || projected.order() != set.order
        || projected.depth() != set.depth
        || !projected.occurrence().shares_with(&set.occurrence)
        || projected.successors().len() != count
    {
        return Err(INVALID);
    }
    // Ordered native association and local File identity comparisons.
    *remaining = remaining.checked_sub(3 * count * count + 2 * count)
        .ok_or(PublishedValueError::Limit("direct File occurrence probe"))?;
    let mut projected = projected.successors();
    let mut charge = |work: usize, _bytes| {
        *remaining = remaining.checked_sub(work).ok_or(ExecutionLimit::Work)?;
        Ok(())
    };
    let Some(provider_anchor) = anchor(provider) else {
        return Ok(None);
    };
    let wrapper_anchor = anchor(wrapper);
    let mut raw = wrapper_anchor
        .as_ref()
        .map(|anchor| anchor.value().unpack_frozen().expect("owned frozen anchor"));
    {
        let mut found = false;
        visit_children(
            arena,
            provider.node(),
            provider_anchor.value(),
            &mut charge,
            |actual, value, _| {
                if actual == edge {
                    let value = value.unpack_frozen().ok_or("non-frozen provider child")?;
                    if raw.is_some_and(|raw| raw.occurrence_key() != value.occurrence_key()) {
                        return Err("conflicting frozen provider child".into());
                    }
                    raw = Some(value);
                    found = true;
                }
                Ok(())
            },
        )
        .map_err(map_replay)?;
        if !found {
            return Err(INVALID);
        }
    }
    let Some(raw) = raw else { return Ok(None) };

    let mut descriptors: [Option<PublishedValueRef>; MAX] = std::array::from_fn(|_| None);
    let mut frozen_keys = [raw.occurrence_key(); MAX + 1];
    let mut descriptor_leaders = [0; MAX];
    let mut native_leaders = [0; MAX];
    let mut native_members: [Option<&AnalysisValue>; MAX] = [None; MAX];
    let mut i = 0;
    visit_children(
        wrapper.arena(),
        wrapper.node(),
        raw.to_value(),
        &mut charge,
        |edge, value, _| {
            let descriptor = wrapper.arena().resolve(edge).map_err(|e| e.to_string())?;
            let file =
                AnalysisArtifactValue::from_starlark(value).ok_or("non-File depset child")?;
            let key = value
                .unpack_frozen()
                .ok_or("non-frozen File child")?
                .occurrence_key();
            let native = match descriptor.node() {
                PublishedNode::SourceArtifact(file) => descriptor
                    .arena()
                    .source_artifact(file)
                    .map_err(|e| e.to_string())?,
                PublishedNode::Native(atom)
                    if atom.value().value_type() == AnalysisValueType::Artifact =>
                {
                    atom.value()
                }
                _ => return Err("non-File descriptor child".into()),
            };
            let class = match file.artifact() {
                AnalysisArtifact::Source(_) => 0,
                AnalysisArtifact::Derived { output, .. } => match output.kind() {
                    ActionOutputKind::File => 1,
                    ActionOutputKind::Directory => 2,
                    _ => 3,
                },
                AnalysisArtifact::WorkspaceStatus(_) => 3,
            };
            {
                let Some(AnalysisDepsetSuccessor::Direct(member)) = projected.next() else {
                    return Err("projected File depset has a non-direct member".into());
                };
                if class > 1
                    || !native.shares_storage_with(file.analysis_value())
                    || !native.shares_storage_with(member)
                {
                    return Err("projected File has different frozen descriptor storage".into());
                }
                native_leaders[i] = native_members[..i]
                    .iter()
                    .position(|prior| prior.is_some_and(|prior| prior.shares_storage_with(member)))
                    .unwrap_or(i) as u8;
                native_members[i] = Some(member);
            }
            let original_slot = descriptor
                .original_slot()
                .ok_or("File descriptor lacks original slot")?;
            let anchored = descriptor
                .arena()
                .originals()
                .anchored_occurrence(original_slot);
            if anchored.is_some_and(|anchored| anchored != key) {
                return Err("conflicting frozen File child".into());
            }
            let descriptor_first = descriptors[..i]
                .iter()
                .position(|prior| {
                    prior
                        .as_ref()
                        .is_some_and(|prior| prior.same_original(&descriptor))
                })
                .unwrap_or(i);
            if descriptor_first != i && frozen_keys[1 + descriptor_first] != key {
                return Err("conflicting frozen File descriptor".into());
            }
            descriptor_leaders[i] = descriptor_first as u8;
            descriptors[i] = Some(descriptor);
            frozen_keys[1 + i] = key;
            i += 1;
            Ok(())
        },
    )
    .map_err(map_replay)?;
    if i != count {
        return Err(INVALID);
    }
    Ok(Some(ReceiptDirectFileOccurrences {
        work: offered - *remaining,
        count,
        descriptor_leaders,
        frozen_keys,
        native_leaders,
    }))
}

#[cfg(test)]
#[test]
fn verified_direct_file_occurrences_refuse_equal_replacement_storage() {
    use slug_build_api_v2::AnalysisArtifact;
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::ProviderIdentity;
    use slug_build_api_v2::published_value::PublishedDepsetInput;
    use slug_build_api_v2::published_value::PublishedProvider;
    use slug_identity_v2::CanonicalLabel;
    use slug_loading_v2::provider::alloc_starlark_depset;
    use slug_loading_v2::provider::alloc_starlark_user_provider;
    use slug_loading_v2::subrule_invocation::AnalysisArtifactValue;
    use starlark::environment::Module;
    use starlark::values::tuple::AllocTuple;

    let module = Module::new();
    let heap = module.frozen_heap();
    let id = ProviderId::new("@@//pkg:defs.bzl", "CrateInfo").unwrap();
    let artifact = AnalysisArtifact::Source(CanonicalLabel::parse("@@//pkg:compile_data").unwrap());
    let native = AnalysisValue::artifact(artifact.clone());
    let raw_file = heap.alloc(AnalysisArtifactValue::from_analysis_value(&native).unwrap());
    let projected =
        AnalysisDepset::new(DepsetOrder::Default, vec![native.clone()], vec![]).unwrap();
    let raw_set = alloc_starlark_depset(
        heap,
        projected.clone(),
        vec![StarlarkDepsetSuccessorGen::Direct(raw_file)],
    );
    let raw_owner =
        alloc_starlark_user_provider(heap, id.clone(), true, [("compile_data".into(), raw_set)]);
    module.set_extra_value(module.heap().alloc(AllocTuple([
        raw_owner.to_value(),
        raw_set.to_value(),
        raw_file.to_value(),
    ])));
    let frozen = module.freeze().unwrap();

    let mut draft = PublishedValueArenaBuilder::new();
    let provider = draft.reserve().unwrap();
    let set = draft.reserve().unwrap();
    let file = draft.reserve().unwrap();
    draft.set_source_artifact(file, &native).unwrap();
    draft
        .set_depset(
            set,
            projected.order(),
            AnalysisValueType::Artifact,
            projected.depth(),
            projected.occurrence(),
            &[PublishedDepsetInput::direct(PublishedEdge::Local(file))],
        )
        .unwrap();
    let values = draft.compact_edges(&[PublishedEdge::Local(set)]).unwrap();
    draft
        .set_node(
            provider,
            PublishedNode::Provider(PublishedProvider {
                identity: PublishedProviderIdentity::Dynamic(ProviderIdentity::user(id)),
                has_schema: true,
                names: ["compile_data".into()].into(),
                values,
                files_to_run: None,
            }),
        )
        .unwrap();
    for (slot, node) in [provider, set, file].into_iter().enumerate() {
        draft
            .set_original_slot(node, PublishedRootSlot::new(slot).unwrap())
            .unwrap();
    }
    let originals =
        StarlarkPublishedOriginals::new(frozen.owned_extra_value().unwrap(), Arc::new([])).unwrap();
    let arena = draft.seal(Arc::new(originals)).unwrap();
    let provider = arena.value(provider).unwrap();
    let set = arena.value(set).unwrap();
    let raw = verified_direct_file_occurrences(&provider, "compile_data", &set, &projected)
        .unwrap()
        .unwrap();
    assert_eq!((raw.count, raw.native_leaders()), (1, &[0][..]));
    assert_eq!(
        raw.frozen_keys(),
        &[raw_set.occurrence_key(), raw_file.occurrence_key()]
    );
    let mut exact = raw.work;
    let measured = verified_direct_file_occurrences_with_work(
        &provider, "compile_data", &set, &projected, &mut exact,
    ).unwrap().unwrap();
    assert_eq!(exact, 0);
    assert_eq!(measured.frozen_keys(), raw.frozen_keys());
    assert_eq!(measured.native_leaders(), raw.native_leaders());
    let mut one_short = raw.work - 1;
    assert!(matches!(
        verified_direct_file_occurrences_with_work(
            &provider, "compile_data", &set, &projected, &mut one_short,
        ),
        Err(PublishedValueError::Limit("direct File occurrence probe"))
    ));
    assert!(one_short < raw.work - 1);

    let replacement = AnalysisDepset::new_with_occurrence(
        projected.occurrence(),
        projected.order(),
        vec![AnalysisValue::artifact(artifact)],
        vec![],
    )
    .unwrap();
    assert_eq!(projected, replacement);
    assert!(
        verified_direct_file_occurrences(&provider, "compile_data", &set, &replacement).is_err()
    );
    assert!(verified_direct_file_occurrences(&provider, "other_field", &set, &projected).is_err());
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

/// Inspect the exact frozen dependency view for a retained configured graph row.
/// The caller owns the raw dependency coordinate and has already identified the
/// original occurrence. An omitted slot uses the existing paid prefix only.
#[doc(hidden)]
pub fn receipt_dependency_target_matches(
    original: &PublishedValueRef,
    resolver: &slug_build_api_v2::published_value::SealedOccurrenceResolver,
    selected: &crate::ConfiguredNodeResult,
) -> bool {
    use slug_build_api_v2::AnalysisTargetReprKind;

    let Some(binding) = original
        .arena()
        .originals()
        .as_any()
        .downcast_ref::<StarlarkPublishedOriginals>()
    else {
        return false;
    };
    let Some(slot) = original.original_slot() else {
        return false;
    };
    let repr = super::target_repr_kind(*selected.kind());
    let matches = |target: &slug_build_api_v2::ConfiguredTargetValue| {
        let identity = target.identity();
        if identity.repr_kind() != repr
            || identity.alias_label()
                != (repr == AnalysisTargetReprKind::Alias).then(|| selected.key().label())
            || !target
                .providers()
                .shares_exact_backing(selected.providers())
        {
            return false;
        }
        match (identity.configured(), selected.actual_configured_target()) {
            (Some(actual), Some(key)) => {
                key.configuration()
                    .slug_configuration()
                    .is_some_and(|configuration| {
                        std::ptr::eq(actual.label(), key.label())
                            && Arc::ptr_eq(
                                actual.configuration_backing(),
                                configuration.canonical_bytes_backing(),
                            )
                            && actual.toolchain_execution_platform().map(Arc::as_ptr)
                                == key.toolchain_execution_platform().map(Arc::as_ptr)
                    })
            }
            (None, None) => identity.label() == selected.actual_target().label(),
            _ => false,
        }
    };
    if let Some(anchor) = binding.layout.anchor_index(slot.index()) {
        return configured_target_view(binding.owned_anchor(anchor).value())
            .is_some_and(|(target, _)| matches(target));
    }
    resolver.resolved_target_matches(original, matches)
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

#[cfg(test)]
#[test]
fn captured_file_aliases_only_emit_registered_guards() {
    use slug_build_api_v2::AnalysisArtifact;
    use slug_identity_v2::CanonicalLabel;
    use slug_loading_v2::subrule_invocation::AnalysisArtifactValue;
    use starlark::environment::Module;
    use starlark::values::tuple::AllocTuple;

    let module = Module::new();
    let file = AnalysisArtifactValue::new(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//pkg:a").unwrap(),
    ));
    let native = file.analysis_value().clone();
    let file = module.heap().alloc_simple(file);
    module.set_extra_value(module.heap().alloc(AllocTuple([file])));
    let module = module.freeze().unwrap();
    let shards: [_; 3] = std::array::from_fn(|_| {
        let mut draft = PublishedValueArenaBuilder::new();
        let node = draft.reserve().unwrap();
        draft.set_source_artifact(node, &native).unwrap();
        draft
            .set_original_slot(node, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let originals =
            StarlarkPublishedOriginals::new(module.owned_extra_value().unwrap(), Arc::from([]))
                .unwrap();
        draft.seal(Arc::new(originals)).unwrap()
    });

    let mut captures = CaptureOrigins::default();
    let mut replay = original_roots::OriginalReplay::default();
    let mut draft = PublishedValueArenaBuilder::new();
    let node = PublishedNodeId::new(0).unwrap();
    let occurrence = shards[0]
        .originals()
        .anchored_occurrence(PublishedRootSlot::new(0).unwrap())
        .unwrap();
    captures
        .remember_file_targets(&shards[0], &mut replay, |_, _| Ok(()))
        .unwrap();
    {
        let mut singleton = PublishedValueArenaBuilder::new();
        let edge = PublishedEdge::Imported {
            arena: singleton.import(shards[0].clone()).unwrap(),
            node,
        };
        let local = singleton.reserve().unwrap();
        singleton.set_source_artifact(local, &native).unwrap();
        assert!(captures.file_aliases.heads.is_empty());
        let cover = captures
            .registered_file_cover(&mut singleton)
            .unwrap()
            .unwrap();
        assert_eq!(cover.occurrence(edge), Some(occurrence));
        let mut found = Vec::new();
        cover
            .visit_alternates(PublishedEdge::Local(local), occurrence, &mut |edge| {
                found.push(edge);
                Ok(true)
            })
            .unwrap();
        assert_eq!(found, [Some(edge)]);
    }
    captures
        .remember_file_targets(&shards[1], &mut replay, |_, _| Ok(()))
        .unwrap();
    {
        let mut pair = PublishedValueArenaBuilder::new();
        let first = PublishedEdge::Imported {
            arena: pair.import(shards[0].clone()).unwrap(),
            node,
        };
        let second = PublishedEdge::Imported {
            arena: pair.import(shards[1].clone()).unwrap(),
            node,
        };
        let cover = captures.registered_file_cover(&mut pair).unwrap().unwrap();
        for (source, alternate) in [(first, second), (second, first)] {
            let mut found = Vec::new();
            cover
                .visit_alternates(source, occurrence, &mut |edge| {
                    found.push(edge);
                    Ok(true)
                })
                .unwrap();
            assert_eq!(found, [Some(alternate)]);
        }
    }
    assert_eq!(shards[2].file_rows(), ArenaFileRows::SourceArtifactsOnly);
    captures
        .remember_file_targets(&shards[2], &mut replay, |_, _| Ok(()))
        .unwrap();
    let first = draft.import(shards[2].clone()).unwrap();
    let second = draft.import(shards[1].clone()).unwrap();
    let cover = captures.registered_file_cover(&mut draft).unwrap().unwrap();
    let first = PublishedEdge::Imported { arena: first, node };
    let second = PublishedEdge::Imported {
        arena: second,
        node,
    };
    assert_eq!(cover.occurrence(first), Some(occurrence));
    assert_eq!(cover.occurrence(second), Some(occurrence));
    let mut found = Vec::new();
    cover
        .visit_alternates(first, occurrence, &mut |edge| {
            found.push(edge);
            Ok(true)
        })
        .unwrap();
    assert_eq!(found, [Some(first), Some(second), None]);

    let anchor = draft.import(shards[0].clone()).unwrap();
    let cover = captures.registered_file_cover(&mut draft).unwrap().unwrap();
    let anchor_edge = PublishedEdge::Imported {
        arena: anchor,
        node,
    };
    assert_eq!(cover.occurrence(anchor_edge), Some(occurrence));
    let outside_shard = PublishedEdge::Imported {
        arena: anchor,
        node: PublishedNodeId::new(1).unwrap(),
    };
    assert_eq!(cover.occurrence(outside_shard), None);
    found.clear();
    cover
        .visit_alternates(first, occurrence, &mut |edge| {
            found.push(edge);
            Ok(true)
        })
        .unwrap();
    assert_eq!(found, [Some(first), Some(second), Some(anchor_edge)]);

    // A source-first mixed arena must not offer a complete source shard.
    // Unrelated rows do not cost a second scan, even with a valid binding.
    let scan_work = |cells| {
        let mut builder = PublishedValueArenaBuilder::new();
        let node = builder.reserve().unwrap();
        builder.set_source_artifact(node, &native).unwrap();
        builder
            .set_original_slot(node, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        for _ in 0..cells {
            let node = builder.reserve().unwrap();
            builder
                .set_node(node, PublishedNode::Cell { contents: None })
                .unwrap();
        }
        let originals =
            StarlarkPublishedOriginals::new(module.owned_extra_value().unwrap(), Arc::from([]))
                .unwrap();
        let arena = builder.seal(Arc::new(originals)).unwrap();
        assert_eq!(arena.file_rows(), ArenaFileRows::Other);
        let mut captures = CaptureOrigins::default();
        let mut work = 0;
        captures
            .remember_file_targets(
                &arena,
                &mut original_roots::OriginalReplay::default(),
                |visits, _| {
                    work += visits;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(captures.file_target_scan_rows, 1 + cells);
        assert!(!captures.has_source_shards());
        assert!(captures.values.is_empty());
        work
    };
    assert_eq!(scan_work(1), scan_work(64));
}
