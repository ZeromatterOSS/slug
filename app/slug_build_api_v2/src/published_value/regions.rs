//! Reachability of validated rows with their indivisible local backings.
use std::collections::VecDeque;
use std::mem::size_of;

use fxhash::FxHashMap;

use super::capture_regions::CapturedRegions;
use super::capture_regions::RowDemand;
use super::edge_backing::EdgeView;
use super::*;

#[path = "region_edges.rs"]
pub(super) mod edges;
#[path = "region_file_cover.rs"]
pub(super) mod file_cover;

const _: () = assert!(NODE_LIMIT <= 1 << u16::BITS);

#[derive(Debug, PartialEq, Eq, Allocative)]
struct Region {
    consumers: u64,
    len: u32,
}

#[derive(Debug, PartialEq, Eq, Allocative)]
struct RegionLayout {
    regions: Box<[Region]>,
    locations: Box<[u32]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Allocative)]
pub struct PublishedValueRegions(Arc<RegionLayout>);

impl PublishedValueRegions {
    pub fn regions(&self) -> impl ExactSizeIterator<Item = (u64, usize)> + '_ {
        self.0
            .regions
            .iter()
            .map(|region| (region.consumers, region.len as usize))
    }

    pub fn location(&self, node: PublishedNodeId) -> Option<(usize, PublishedNodeId)> {
        let location = *self.0.locations.get(node.index())?;
        Some((
            (location >> u16::BITS) as usize,
            PublishedNodeId(location & u16::MAX as u32),
        ))
    }

    pub(super) fn assign(
        masks: &[u64],
        group_count: usize,
        charge: &mut impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<Self, PublishedValueError> {
        charge(masks.len(), 0)?;
        let mut placement = Placement::new(masks.len(), group_count, charge)?;
        for &mask in masks {
            placement.push(mask)?;
        }
        placement.finish(charge)
    }
}

// Reference assignment for the standalone reachability check.
struct Placement {
    allowed: u64,
    indices: FxHashMap<u64, u16>,
    regions: Vec<Region>,
    locations: Vec<u32>,
}

impl Placement {
    fn new(
        rows: usize,
        group_count: usize,
        charge: &mut impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<Self, PublishedValueError> {
        let regions = rows.min(1usize.checked_shl(group_count as u32).unwrap_or(usize::MAX));
        // Account for the presized table and both region arrays if freeze shrinks
        // the spare capacity. Locations have exact planned length.
        let per_region = 2 * size_of::<Region>() + 4 * (size_of::<(u64, u16)>() + 1);
        charge(
            0,
            rows * size_of::<u32>()
                + regions * per_region
                + size_of::<Self>()
                + size_of::<RegionLayout>()
                + 2 * size_of::<usize>(),
        )?;
        Ok(Self {
            allowed: 1u64
                .checked_shl(group_count as u32)
                .map_or(u64::MAX, |limit| limit - 1),
            indices: FxHashMap::with_capacity_and_hasher(regions, Default::default()),
            regions: Vec::with_capacity(regions),
            locations: Vec::with_capacity(rows),
        })
    }

    fn push(&mut self, mask: u64) -> Result<(), PublishedValueError> {
        if mask & !self.allowed != 0 {
            return Err(PublishedValueError::Invalid("retention group coverage"));
        }
        let index = *self.indices.entry(mask).or_insert_with(|| {
            let index = self.regions.len() as u16;
            self.regions.push(Region {
                consumers: mask,
                len: 0,
            });
            index
        });
        let region = &mut self.regions[usize::from(index)];
        self.locations
            .push((u32::from(index) << u16::BITS) | region.len);
        region.len += 1;
        Ok(())
    }

    fn finish(
        self,
        charge: &mut impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<PublishedValueRegions, PublishedValueError> {
        charge(self.regions.len(), 0)?;
        Ok(PublishedValueRegions(Arc::new(RegionLayout {
            regions: self.regions.into_boxed_slice(),
            locations: self.locations.into_boxed_slice(),
        })))
    }
}

#[derive(Debug, Allocative)]
pub(super) struct RegionStorage {
    layout: PublishedValueRegions,
    pub(super) buffers: Box<[Box<[PublishedNode]>]>,
}

impl RegionStorage {
    pub(super) fn len(&self) -> usize {
        self.layout.0.locations.len()
    }

    pub(super) fn get(&self, index: usize) -> Option<&PublishedNode> {
        let location = *self.layout.0.locations.get(index)?;
        let group = (location >> u16::BITS) as usize;
        let ordinal = (location & u16::MAX as u32) as usize;
        self.buffers[group].get(ordinal)
    }
}

#[derive(Default)]
struct RegionSize {
    count: u32,
    index: Option<u16>,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct RegionKey {
    consumers: u64,
    source_block: u32,
}

fn region_key(mask: u64, source_files: u64, component: usize) -> RegionKey {
    // Keep each source component intact while bounding the range of leaf
    // anchors a later consumer can borrow from one arena.
    const SOURCE_BLOCK_ROWS: usize = 256;
    let source_block = if mask & source_files != 0 {
        (component / SOURCE_BLOCK_ROWS + 1) as u32
    } else {
        0
    };
    RegionKey {
        consumers: mask,
        source_block,
    }
}

fn count_region(
    sizes: &mut FxHashMap<RegionKey, RegionSize>,
    key: RegionKey,
    charge: &mut impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
) -> Result<(), PublishedValueError> {
    if sizes.len() == sizes.capacity() && !sizes.contains_key(&key) {
        // Reclassifications can leave tombstones in the presized table.
        // Reserve before insertion if the advertised capacity is exhausted.
        let buckets = ((sizes.len() + 1) * 4).next_power_of_two();
        charge(0, buckets * (size_of::<(RegionKey, RegionSize)>() + 1))?;
        sizes.reserve(1);
    }
    sizes.entry(key).or_default().count += 1;
    Ok(())
}

pub(super) struct SizedRegions {
    masks: Vec<RowDemand>,
    sizes: FxHashMap<RegionKey, RegionSize>,
    source_files: u64,
    linked: Vec<LinkedRow>,
    offsets: projection::ProjectionOffsets,
}

impl SizedRegions {
    pub(super) fn begin_placement(
        self,
        mut charge: impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<RegionPlacement, PublishedValueError> {
        let rows = self.masks.len();
        let regions = self.sizes.len();
        charge(regions, region_layout_bytes(rows, regions))?;
        Ok(RegionPlacement {
            sized: self,
            regions: Vec::with_capacity(regions),
            locations: Vec::with_capacity(rows),
        })
    }
}

pub(super) struct RegionPlacement {
    sized: SizedRegions,
    regions: Vec<Region>,
    locations: Vec<u32>,
}

impl RegionPlacement {
    pub(super) fn len(&self) -> usize {
        self.sized.sizes.len()
    }

    /// Called in reservation order by the existing original-slot walk.
    pub(super) fn assign(&mut self, index: usize) -> Result<usize, PublishedValueError> {
        let mask = self.sized.masks[index].sent;
        let component = self.sized.linked[index].leader as usize;
        let key = region_key(mask, self.sized.source_files, component);
        let size = self
            .sized
            .sizes
            .get_mut(&key)
            .ok_or(PublishedValueError::Invalid("retention region size"))?;
        let group = *size.index.get_or_insert_with(|| {
            let index = self.regions.len() as u16;
            self.regions.push(Region {
                consumers: mask,
                len: 0,
            });
            index
        });
        let region = &mut self.regions[usize::from(group)];
        if region.len >= size.count {
            return Err(PublishedValueError::Invalid("retention region size"));
        }
        self.locations
            .push((u32::from(group) << u16::BITS) | region.len);
        region.len += 1;
        Ok(usize::from(group))
    }

    pub(super) fn finish(
        self,
    ) -> Result<(PublishedValueRegions, projection::ProjectionOffsets), PublishedValueError> {
        if self.locations.len() != self.sized.masks.len()
            || self.regions.len() != self.sized.sizes.len()
        {
            return Err(PublishedValueError::Invalid("retention region coverage"));
        }
        // Each bucket reached its size because the complete row count has
        // been assigned and no bucket could exceed its established count.
        Ok((
            PublishedValueRegions(Arc::new(RegionLayout {
                regions: self.regions.into_boxed_slice(),
                locations: self.locations.into_boxed_slice(),
            })),
            self.sized.offsets,
        ))
    }
}

fn region_layout_bytes(rows: usize, groups: usize) -> usize {
    rows * size_of::<u32>()
        + groups * (size_of::<Region>() + size_of::<Box<[PublishedNode]>>())
        + size_of::<RegionStorage>()
        + size_of::<RegionLayout>()
        + 2 * size_of::<usize>()
}

impl PublishedValueRegions {
    pub(super) fn layout_shape(&self) -> PublicationShape {
        let rows = self.0.locations.len();
        let regions = self.0.regions.len();
        PublicationShape {
            bytes: region_layout_bytes(rows, regions),
            visits: rows + 2 * regions,
            ..PublicationShape::default()
        }
    }

    pub(super) fn emit_verified(
        &self,
        rows: Vec<Option<PublishedNode>>,
        offsets: projection::ProjectionOffsets,
        source: edges::RegionSources<'_>,
        shadow_bytes: usize,
        mut charge: impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<(ArenaRows, RegionRebaseReport), PublishedValueError> {
        // The independent verifier keeps an aggregate copy only for this
        // diagnostic route. Its work has a separate limit and its allocations
        // still compete with the emitter under the same live byte cap.
        let mut proof_work_left = NODE_LIMIT - rows.len();
        let shadow_arrays = self.0.regions.len()
            * (size_of::<Vec<PublishedNode>>() + size_of::<Box<[PublishedNode]>>());
        charge(0, shadow_bytes + shadow_arrays)?;
        let mut shadow: Vec<_> = self
            .0
            .regions
            .iter()
            .map(|region| Vec::with_capacity(region.len as usize))
            .collect();
        let mut report = RegionRebaseReport::default();
        let rebased = edges::emit(
            self,
            rows,
            offsets,
            source,
            &file_cover::Routes::default(),
            None,
            |work, bytes| {
                charge(work, bytes)?;
                report.work += work;
                report.scratch_bytes += bytes;
                Ok(())
            },
            |group, row| {
                shadow[group].push(row.clone());
                Ok(())
            },
        )?;
        let original = ArenaRows::Partitioned(Box::new(RegionStorage {
            layout: self.clone(),
            buffers: shadow.into_iter().map(Vec::into_boxed_slice).collect(),
        }));
        (
            report.references,
            report.sibling_imports,
            report.prior_imports,
        ) = edges::verify(&original, self, source, &rebased, |work, bytes| {
            proof_work_left = proof_work_left
                .checked_sub(work)
                .ok_or(PublishedValueError::Limit("region reference proof work"))?;
            charge(0, bytes)
        })?;
        Ok((original, report))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RegionRebaseReport {
    pub work: usize,
    pub scratch_bytes: usize,
    pub references: usize,
    pub sibling_imports: usize,
    pub prior_imports: usize,
}

#[derive(Debug)]
pub(super) struct LinkedRow {
    pub(super) leader: u32,
    pub(super) next: u32,
    pub(super) members: u32,
}

impl LinkedRow {
    pub(super) fn single(row: u32) -> Self {
        Self {
            leader: row,
            next: row,
            members: 1,
        }
    }
}

pub(super) fn visit_local_ties(
    row: &PublishedNode,
    mut link: impl FnMut(PublishedNodeId) -> Result<(), PublishedValueError>,
) -> Result<(), PublishedValueError> {
    match row {
        PublishedNode::SourceArtifact(PublishedSourceArtifact(SourceArtifactStorage::Local(
            anchor,
        ))) => link(*anchor)?,
        PublishedNode::FileTarget(target) => {
            if let Some(default) = target.default_view() {
                link(default.0)?;
            }
        }
        PublishedNode::ConfiguredTarget { providers, .. } => {
            for provider in providers.iter() {
                if let PublishedTargetProvider::FileDefault(default) = provider {
                    link(default.0)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn leader(
    rows: &[LinkedRow],
    mut index: u32,
    charge: &mut impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
) -> Result<u32, PublishedValueError> {
    loop {
        charge(1, 0)?;
        let parent = rows[index as usize].leader;
        if index == parent {
            return Ok(index);
        }
        index = parent;
    }
}

fn join(
    rows: &mut [LinkedRow],
    left: u32,
    right: u32,
    charge: &mut impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
) -> Result<(), PublishedValueError> {
    let mut left = leader(rows, left, charge)? as usize;
    let mut right = leader(rows, right, charge)? as usize;
    if left == right {
        return Ok(());
    }
    if rows[left].members < rows[right].members {
        std::mem::swap(&mut left, &mut right);
    }
    rows[right].leader = left as u32;
    rows[left].members += rows[right].members;
    let next = rows[left].next;
    rows[left].next = rows[right].next;
    rows[right].next = next;
    Ok(())
}

fn link_local_rows<'a>(
    rows: impl ExactSizeIterator<Item = Result<&'a PublishedNode, PublishedValueError>>,
    packed_alias: impl Fn(usize) -> Option<PublishedNodeId>,
    charge: &mut impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
) -> Result<Vec<LinkedRow>, PublishedValueError> {
    let len = rows.len();
    let mut linked = (0..len as u32).map(LinkedRow::single).collect::<Vec<_>>();
    for (index, row) in rows.enumerate() {
        charge(1, 0)?;
        let row = row?;
        if let PublishedNode::ConfiguredTarget { providers, .. } = row {
            charge(providers.len(), 0)?;
        }
        let mut link = |id: PublishedNodeId| join(&mut linked, index as u32, id.0, charge);
        if let Some(anchor) = packed_alias(index) {
            link(anchor)?;
        } else {
            visit_local_ties(row, link)?;
        }
    }
    // Each component has a ring of its member rows. Later work can inspect a
    // whole changed component without recreating its membership.
    for index in 0..len as u32 {
        let root = leader(&linked, index, charge)?;
        linked[index as usize].leader = root;
    }
    Ok(linked)
}

fn propagate(
    masks: &mut [u64],
    queued: &mut [u64],
    row: u32,
    incoming: u64,
    pending: &mut VecDeque<u32>,
) {
    if merge_mask(&mut masks[row as usize], incoming) {
        enqueue(queued, row, pending);
    }
}

fn merge_mask(mask: &mut u64, incoming: u64) -> bool {
    let prior = *mask;
    *mask |= incoming;
    prior != *mask
}

fn enqueue(queued: &mut [u64], row: u32, pending: &mut VecDeque<u32>) {
    let bits = &mut queued[row as usize / u64::BITS as usize];
    let bit = 1u64 << (row % u64::BITS);
    if *bits & bit == 0 {
        *bits |= bit;
        pending.push_back(row);
    }
}

pub(super) struct RegionRequest<'a> {
    pub(super) groups: &'a [&'a [PublishedNodeId]],
    pub(super) isolate_file_targets: bool,
    pub(super) charge: &'a mut dyn FnMut(usize, usize) -> Result<(), PublishedValueError>,
    pub(super) result: Option<(PublishedValueRegions, RegionRebaseReport)>,
}

impl PublishedValueArenaStorage {
    pub(super) fn visit_storage_edges(
        &self,
        node: PublishedNodeId,
        mut visit: impl FnMut(PublishedEdge) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        if let Some(anchor) = self.rows.packed_source_alias(node.index()) {
            return visit(PublishedEdge::Local(anchor));
        }
        visit_storage_edges(
            &self.rows[node.index()],
            &self.edges,
            &self.depset_inputs,
            visit,
        )
    }

    pub(super) fn retention_masks(
        &self,
        root_groups: &[&[PublishedNodeId]],
        mut charge: impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<Box<[u64]>, PublishedValueError> {
        if root_groups.len() > u64::BITS as usize {
            return Err(PublishedValueError::Limit("retention root groups"));
        }
        let len = self.rows.len();
        let queue_words = len.div_ceil(u64::BITS as usize);
        charge(
            len,
            len * (size_of::<LinkedRow>() + size_of::<u64>() + size_of::<u32>())
                + queue_words * size_of::<u64>()
                + 4 * size_of::<Vec<u32>>(),
        )?;
        let linked = link_local_rows(
            self.rows.iter().map(Ok),
            |index| self.rows.packed_source_alias(index),
            &mut charge,
        )?;
        let mut masks = vec![0; len].into_boxed_slice();
        let mut queued = vec![0; queue_words];
        let mut pending = VecDeque::with_capacity(len);
        for (group, roots) in root_groups.iter().enumerate() {
            charge(1, 0)?;
            let bit = 1u64 << group;
            for root in *roots {
                charge(1, 0)?;
                let root = linked
                    .get(root.index())
                    .ok_or(PublishedValueError::Invalid("retention root"))?;
                propagate(&mut masks, &mut queued, root.leader, bit, &mut pending);
            }
        }
        // Give the incoming branches an opportunity to combine their group
        // bits before inspecting a shared subtree. A later new bit reschedules
        // the component; unchanged masks never requeue it.
        while let Some(root) = pending.pop_front() {
            queued[root as usize / u64::BITS as usize] &= !(1u64 << (root % u64::BITS));
            let incoming = masks[root as usize];
            let mut row = root;
            loop {
                charge(1, 0)?;
                self.visit_storage_edges(PublishedNodeId(row), |edge| {
                    charge(1, 0)?;
                    if let PublishedEdge::Local(child) = edge {
                        let child = linked[child.index()].leader;
                        propagate(&mut masks, &mut queued, child, incoming, &mut pending);
                    }
                    Ok(())
                })?;
                row = linked[row as usize].next;
                if row == root {
                    break;
                }
            }
        }
        charge(len, 0)?;
        for (index, row) in linked.iter().enumerate() {
            masks[index] = masks[row.leader as usize];
        }
        Ok(masks)
    }
}

fn visit_storage_edges(
    row: &PublishedNode,
    edges: &ArenaEdges,
    depset_inputs: &[u64],
    mut visit: impl FnMut(PublishedEdge) -> Result<(), PublishedValueError>,
) -> Result<(), PublishedValueError> {
    if let PublishedNode::SourceArtifact(PublishedSourceArtifact(SourceArtifactStorage::Local(
        anchor,
    ))) = row
    {
        visit(PublishedEdge::Local(*anchor))?;
    }
    projection::visit_resolved_edges(
        row,
        false,
        |range| {
            edges
                .resolve(range)
                .ok_or(PublishedValueError::Invalid("edge range"))
        },
        |depset| depset.successors.resolve(depset_inputs),
        visit,
    )
}

pub(super) struct RegionDraft<'a> {
    pub(super) rows: &'a [Option<PublishedNode>],
    pub(super) slots: &'a [Option<PublishedRootSlot>],
    pub(super) edges: &'a [PublishedEdge],
    pub(super) depset_inputs: &'a [u64],
    pub(super) imports: &'a [PublishedValueArena],
}

impl RegionDraft<'_> {
    fn callable_edges(
        &self,
        row: PublishedNodeId,
        visit: impl FnMut(PublishedEdge) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        let data = self.rows[row.index()]
            .as_ref()
            .ok_or(PublishedValueError::Invalid("incomplete row"))?;
        if projection::is_symbolic(data) {
            projection::visit_edges(
                data,
                EdgeView::Stored(self.edges),
                self.depset_inputs,
                false,
                visit,
            )?;
        }
        Ok(())
    }

    pub(super) fn validate_and_collect_demands(
        &self,
        layout: projection::ProjectionLayout,
        root_groups: &[&[PublishedNodeId]],
        isolate_file_targets: bool,
        captured: Option<CapturedRegions>,
        mut file_coverage: Option<&mut file_cover::Observations<'_>>,
        mut charge: impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<((usize, usize), SizedRegions), PublishedValueError> {
        if root_groups.len() > u64::BITS as usize {
            return Err(PublishedValueError::Limit("retention root groups"));
        }
        let len = self.rows.len();
        let queue_words = len.div_ceil(u64::BITS as usize);
        let file_targets = if isolate_file_targets {
            1u64.checked_shl(root_groups.len() as u32).unwrap_or(0)
        } else {
            0
        };
        let source_files = file_targets << 1;
        let base_groups = root_groups.len() as u32 + u32::from(file_targets != 0);
        let groups = base_groups + u32::from(source_files != 0);
        let max_regions = len.min(1usize.checked_shl(base_groups).unwrap_or(usize::MAX));
        let allowed = 1u64.checked_shl(groups).map_or(u64::MAX, |limit| limit - 1);
        // The in-degrees, heights and ready queue replace the ordinary
        // validator's DFS frames and colors under the existing depth forecast.
        charge(
            0,
            len * size_of::<u32>()
                + 2 * queue_words * size_of::<u64>()
                + 3 * size_of::<Vec<u32>>()
                + 4 * max_regions * (size_of::<(RegionKey, RegionSize)>() + 1)
                + size_of::<FxHashMap<RegionKey, RegionSize>>(),
        )?;
        let mut sizes = FxHashMap::<RegionKey, RegionSize>::with_capacity_and_hasher(
            max_regions,
            Default::default(),
        );
        let (linked, mut masks) = if let Some(captured) = captured {
            captured.into_parts()
        } else {
            charge(
                len,
                len * (size_of::<LinkedRow>() + size_of::<RowDemand>()) + 2 * size_of::<Vec<u32>>(),
            )?;
            let checked = self.rows.iter().map(|row| {
                row.as_ref()
                    .ok_or(PublishedValueError::Invalid("incomplete row"))
            });
            (
                link_local_rows(checked, |_| None, &mut charge)?,
                vec![RowDemand::default(); len],
            )
        };
        let leader = |node: PublishedNodeId| linked[node.index()].leader as usize;
        for (group, roots) in root_groups.iter().enumerate() {
            charge(roots.len() + 1, 0)?;
            for root in *roots {
                if root.index() >= len {
                    return Err(PublishedValueError::Invalid("retention root"));
                }
                masks[leader(*root)].consumers |= 1u64 << group;
            }
        }
        let mut incoming = vec![0; len];
        let adjacency = if let Some(coverage) = &mut file_coverage {
            projection::observed_adjacency(
                layout,
                self.rows,
                EdgeView::Stored(self.edges),
                self.depset_inputs,
                self.imports,
                &mut incoming,
                |row, edge| coverage.edge(self.rows, self.slots, row, edge),
            )?
        } else {
            projection::checked_adjacency(
                layout,
                self.rows,
                EdgeView::Stored(self.edges),
                self.depset_inputs,
                self.imports,
                &mut incoming,
            )?
        };
        let mut started = vec![0u64; queue_words];
        let mut queued = vec![0; queue_words];
        let mut pending = VecDeque::with_capacity(len);
        let heights = projection::validate_ordered(
            self.rows,
            &adjacency,
            self.imports,
            incoming,
            |row, child| {
                let component = leader(row);
                let mask = if child.is_none() {
                    // A native source target and its checked views can be
                    // borrowed together without importing its enclosing value.
                    masks[component].consumers |= match self.rows[row.index()] {
                        Some(PublishedNode::FileTarget(_)) => file_targets,
                        Some(PublishedNode::SourceArtifact(_)) => source_files,
                        _ => 0,
                    };
                    // A component with any emitted member needs a fixup if
                    // a later ordinary or symbolic edge grows its mask.
                    started[component / u64::BITS as usize] |=
                        1u64 << (component % u64::BITS as usize);
                    let mask = masks[component].consumers;
                    if mask & !allowed != 0 {
                        return Err(PublishedValueError::Invalid("retention group coverage"));
                    }
                    masks[row.index()].sent = mask;
                    count_region(
                        &mut sizes,
                        region_key(mask, source_files, component),
                        &mut charge,
                    )?;
                    mask
                } else {
                    masks[row.index()].sent
                };
                let mut relay = |child| {
                    let target = leader(child);
                    if merge_mask(&mut masks[target].consumers, mask) {
                        let word = started[target / u64::BITS as usize];
                        if word & (1u64 << (target % u64::BITS as usize)) != 0 {
                            enqueue(&mut queued, target as u32, &mut pending);
                        }
                    }
                };
                if let Some(child) = child {
                    relay(child);
                } else if mask != 0 || file_coverage.is_some() {
                    self.callable_edges(row, |edge| {
                        charge(1, 0)?;
                        if let Some(coverage) = &mut file_coverage {
                            coverage.edge(self.rows, self.slots, row, edge);
                        }
                        if mask != 0
                            && let PublishedEdge::Local(child) = edge
                        {
                            relay(child);
                        }
                        Ok(())
                    })?;
                }
                Ok(())
            },
        )?;

        drop(started);
        while let Some(root) = pending.pop_front() {
            queued[root as usize / u64::BITS as usize] &= !(1u64 << (root % u64::BITS));
            let mask = masks[root as usize].consumers;
            let mut member = root;
            loop {
                charge(1, 0)?;
                let sent = &mut masks[member as usize].sent;
                let delta = mask & !*sent;
                let row = PublishedNodeId(member);
                if delta != 0 {
                    let from = sizes
                        .get_mut(&region_key(*sent, source_files, root as usize))
                        .ok_or(PublishedValueError::Invalid("retention region size"))?;
                    from.count -= 1;
                    if from.count == 0 {
                        sizes.remove(&region_key(*sent, source_files, root as usize));
                    }
                    *sent |= delta;
                    count_region(
                        &mut sizes,
                        region_key(*sent, source_files, root as usize),
                        &mut charge,
                    )?;
                    let mut propagate_delta = |edge| {
                        charge(1, 0)?;
                        if let PublishedEdge::Local(child) = edge {
                            let target = leader(child);
                            if merge_mask(&mut masks[target].consumers, delta) {
                                enqueue(&mut queued, target as u32, &mut pending);
                            }
                        }
                        Ok(())
                    };
                    for input in adjacency.inputs(row) {
                        propagate_delta(input.edge())?;
                    }
                    self.callable_edges(row, propagate_delta)?;
                }
                member = linked[member as usize].next;
                if member == root {
                    break;
                }
            }
        }
        Ok((
            heights,
            SizedRegions {
                masks,
                sizes,
                source_files,
                linked,
                offsets: adjacency.into_offsets(),
            },
        ))
    }
}
