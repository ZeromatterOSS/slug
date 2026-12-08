//! Route exact File occurrences through guards already held by a region.
use std::cmp::Reverse;
use std::hash::Hash;
use std::mem::size_of;
use std::num::NonZeroU32;

use fxhash::FxHashMap;

use super::*;

const ALLOWANCE: &str = "regional File cover allowance";

#[derive(Default)]
pub(in crate::published_value) struct Routes(FxHashMap<(usize, PublishedEdge), PublishedEdge>);

impl Routes {
    pub(super) fn resolve(&self, consumer: usize, edge: PublishedEdge) -> PublishedEdge {
        if self.0.is_empty() {
            return edge;
        }
        self.0.get(&(consumer, edge)).copied().unwrap_or(edge)
    }
}

pub(in crate::published_value) struct Inputs<'a> {
    pub layout: &'a PublishedValueRegions,
    pub rows: &'a [Option<PublishedNode>],
    pub slots: &'a [Option<PublishedRootSlot>],
    pub imports: &'a [PublishedValueArena],
    pub frozen_occurrence: &'a dyn Fn(PublishedRootSlot) -> Option<NonZeroUsize>,
}

struct Scratch {
    work: usize,
    bytes: usize,
}

impl Scratch {
    fn charge(&mut self, work: usize, bytes: usize) -> Result<(), PublishedValueError> {
        if work > self.work || bytes > self.bytes {
            return Err(PublishedValueError::Limit(ALLOWANCE));
        }
        self.work -= work;
        self.bytes -= bytes;
        Ok(())
    }

    fn push<T>(&mut self, vec: &mut Vec<T>, value: T) -> Result<(), PublishedValueError> {
        if vec.len() == vec.capacity() {
            let capacity = (2 * vec.capacity()).max(4);
            self.charge(0, capacity * size_of::<T>())?;
            vec.reserve_exact(capacity - vec.len());
        }
        vec.push(value);
        Ok(())
    }

    fn reserve<K, V>(
        &mut self,
        map: &mut FxHashMap<K, V>,
        additional: usize,
    ) -> Result<(), PublishedValueError>
    where
        K: Eq + Hash,
    {
        let needed = map.len() + additional;
        if map.capacity() < needed {
            let buckets = (needed * 4).next_power_of_two();
            self.charge(0, buckets * (size_of::<(K, V)>() + 1))?;
            map.reserve(additional);
        }
        Ok(())
    }

    fn records<T: Clone>(&mut self, count: usize, value: T) -> Result<Vec<T>, PublishedValueError> {
        self.charge(0, count * size_of::<T>())?;
        Ok(vec![value; count])
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    RequiredPrior(PublishedImportId),
    RequiredPeer(PublishedNodeId),
    Candidate(PublishedEdge, NonZeroUsize),
}

/// Frozen original witnesses borrowed from captured arenas.
pub trait PublishedFileCoverIndex {
    fn has_prior(&self, import: PublishedImportId) -> bool;
    fn has_peers(&self) -> bool;
    fn occurrence(&self, edge: PublishedEdge) -> Option<NonZeroUsize>;
    /// Visits the possible replacement witnesses. An unregistered coordinate
    /// or the source itself can occupy a visit without supplying a replacement.
    fn visit_alternates(
        &self,
        source: PublishedEdge,
        occurrence: NonZeroUsize,
        visit: &mut dyn FnMut(Option<PublishedEdge>) -> Result<bool, PublishedValueError>,
    ) -> Result<(), PublishedValueError>;
}

/// An ordinary reference keeps its guard even when it has no witness.
pub(in crate::published_value) struct Observations<'a> {
    index: &'a dyn PublishedFileCoverIndex,
    frozen_occurrence: &'a dyn Fn(PublishedRootSlot) -> Option<NonZeroUsize>,
    has_peers: bool,
    has_demand: bool,
    peer_files: Vec<u32>,
    local_witnesses: LocalFileWitnesses,
    placement_work: usize,
    uses: Vec<(PublishedNodeId, Use)>,
    use_limit: usize,
    byte_limit: usize,
    scratch: Scratch,
    complete: bool,
}

impl<'a> Observations<'a> {
    pub(in crate::published_value) fn new(
        index: &'a dyn PublishedFileCoverIndex,
        frozen_occurrence: &'a dyn Fn(PublishedRootSlot) -> Option<NonZeroUsize>,
        work_left: usize,
        bytes: usize,
    ) -> Self {
        Self {
            index,
            frozen_occurrence,
            has_peers: index.has_peers(),
            has_demand: false,
            peer_files: Vec::new(),
            local_witnesses: LocalFileWitnesses::default(),
            placement_work: 0,
            uses: Vec::new(),
            use_limit: work_left / 2,
            byte_limit: bytes,
            scratch: Scratch { work: 0, bytes },
            complete: true,
        }
    }

    pub(super) fn edge(
        &mut self,
        rows: &[Option<PublishedNode>],
        slots: &[Option<PublishedRootSlot>],
        from: PublishedNodeId,
        edge: PublishedEdge,
    ) {
        if !self.complete {
            return;
        }
        let required = match edge {
            PublishedEdge::Imported { arena, .. } if self.index.has_prior(arena) => {
                Use::RequiredPrior(arena)
            }
            PublishedEdge::Local(node)
                if self.has_peers
                    && matches!(
                        rows.get(node.index()),
                        Some(Some(PublishedNode::SourceArtifact(_)))
                    ) =>
            {
                Use::RequiredPeer(node)
            }
            _ => return,
        };
        let occurrence = match required {
            Use::RequiredPrior(_) => self.index.occurrence(edge),
            Use::RequiredPeer(node) => slots
                .get(node.index())
                .copied()
                .flatten()
                .and_then(self.frozen_occurrence),
            Use::Candidate(..) => unreachable!("classified reference"),
        };
        let reference = occurrence.map_or(required, |key| Use::Candidate(edge, key));
        self.has_demand |= matches!(reference, Use::Candidate(..));
        if self.uses.last() != Some(&(from, reference)) {
            // Placement can only lower the planner's allowance. Every
            // observation must fit its first pass before any guard can move.
            self.complete = self.uses.len() < self.use_limit
                && self.scratch.push(&mut self.uses, (from, reference)).is_ok();
        }
    }

    pub(in crate::published_value) fn begin_placement(
        &mut self,
        count: usize,
        files: usize,
        work_left: usize,
    ) {
        if self.complete && self.has_peers && self.has_demand {
            match self.scratch.records(count, 0) {
                Ok(counts) => self.peer_files = counts,
                Err(_) => self.complete = false,
            }
            // Build witnesses in the original-slot walk when the full scan
            // leaves enough work for the planner's first pass.
            if self.complete
                && files != 0
                && files + self.uses.len() <= work_left / 2
                && let Ok(witnesses) = LocalFileWitnesses::new(files, &mut self.scratch)
            {
                self.local_witnesses = witnesses;
                self.placement_work = files;
            }
        }
    }

    pub(in crate::published_value) fn place_file(
        &mut self,
        node: PublishedNodeId,
        slot: Option<PublishedRootSlot>,
        region: usize,
    ) {
        if let Some(count) = self.peer_files.get_mut(region) {
            *count += 1;
        }
        if self.placement_work != 0
            && let Some(occurrence) = slot.and_then(self.frozen_occurrence)
        {
            self.local_witnesses.insert(occurrence, node);
        }
    }

    pub(in crate::published_value) fn placement_work(&self) -> usize {
        self.placement_work
    }

    pub(in crate::published_value) fn allocated_bytes(&self) -> usize {
        self.byte_limit - self.scratch.bytes
    }
}

#[derive(Default)]
struct LocalFileWitnesses {
    heads: FxHashMap<NonZeroUsize, NonZeroU32>,
    links: Vec<(PublishedNodeId, Option<NonZeroU32>)>,
}

impl LocalFileWitnesses {
    fn new(files: usize, scratch: &mut Scratch) -> Result<Self, PublishedValueError> {
        let buckets = (4 * files).next_power_of_two();
        scratch.charge(
            0,
            buckets * (size_of::<(NonZeroUsize, NonZeroU32)>() + 1)
                + files * size_of::<(PublishedNodeId, Option<NonZeroU32>)>(),
        )?;
        Ok(Self {
            heads: FxHashMap::with_capacity_and_hasher(files, Default::default()),
            links: Vec::with_capacity(files),
        })
    }

    fn insert(&mut self, occurrence: NonZeroUsize, node: PublishedNodeId) {
        let index = NonZeroU32::new((self.links.len() + 1) as u32).expect("bounded File rows");
        let previous = self.heads.insert(occurrence, index);
        self.links.push((node, previous));
    }

    fn peers(&self, occurrence: NonZeroUsize) -> impl Iterator<Item = PublishedEdge> + '_ {
        let mut next = self.heads.get(&occurrence).copied();
        std::iter::from_fn(move || {
            let (node, previous) = self.links[next?.get() as usize - 1];
            next = previous;
            Some(PublishedEdge::Local(node))
        })
    }
}

fn edge_order(edge: PublishedEdge) -> (u32, u32) {
    match edge {
        PublishedEdge::Local(node) => (0, node.0),
        PublishedEdge::Imported { arena, node } => (arena.0 + 1, node.0),
    }
}

fn consumer_edge(consumer: usize, edge: PublishedEdge) -> u64 {
    // Each node occupies 16 bits and the imported lane has one local sentinel.
    const NODE_BITS: u32 = u16::BITS;
    let (arena, node) = edge_order(edge);
    ((consumer as u64) << (2 * NODE_BITS + 1)) | (u64::from(arena) << NODE_BITS) | u64::from(node)
}

pub(in crate::published_value) fn plan(
    inputs: Inputs<'_>,
    observations: Observations<'_>,
    work_left: &mut usize,
    bytes_left: &mut usize,
) -> Result<Routes, PublishedValueError> {
    let work = ((*work_left + observations.placement_work) / 2)
        .saturating_sub(observations.placement_work);
    if !observations.complete
        || !observations.has_demand
        || !(2..=work).contains(&observations.uses.len())
    {
        return Ok(Routes::default());
    }
    let bytes = *bytes_left / 2;
    let mut scratch = Scratch { work, bytes };
    let result = inputs.plan(&observations, &mut scratch);
    *work_left -= work - scratch.work;
    *bytes_left -= bytes - scratch.bytes;
    match result {
        Err(PublishedValueError::Limit(ALLOWANCE)) => Ok(Routes::default()),
        result => result,
    }
}

impl Inputs<'_> {
    fn region(&self, node: PublishedNodeId) -> usize {
        (self.layout.0.locations[node.index()] >> u16::BITS) as usize
    }

    fn owner(&self, edge: PublishedEdge) -> Option<usize> {
        match edge {
            PublishedEdge::Local(node) => self.layout.location(node).map(|(group, _)| group),
            PublishedEdge::Imported { arena, .. } if arena.index() < self.imports.len() => {
                Some(self.layout.0.regions.len() + arena.index())
            }
            PublishedEdge::Imported { .. } => None,
        }
    }

    fn plan(
        &self,
        observed: &Observations<'_>,
        scratch: &mut Scratch,
    ) -> Result<Routes, PublishedValueError> {
        let mut routes = Routes::default();
        let region_count = self.layout.0.regions.len();
        scratch.charge(0, region_count * size_of::<Vec<Guard>>())?;
        let mut consumers: Vec<Vec<Guard>> = (0..region_count).map(|_| Vec::new()).collect();
        let mut guard_coordinates: FxHashMap<(u32, u32), usize> = FxHashMap::default();
        let mut seen: FxHashMap<u64, ()> = FxHashMap::default();
        for &(from, reference) in &observed.uses {
            scratch.charge(1, 0)?;
            let consumer = self.region(from);
            let (owner, candidate) = match reference {
                Use::RequiredPrior(arena) => (region_count + arena.index(), None),
                Use::RequiredPeer(node) => (self.region(node), None),
                Use::Candidate(edge, occurrence) => {
                    let owner = self.owner(edge).expect("checked regional reference");
                    (owner, Some((edge, occurrence)))
                }
            };
            if owner == consumer
                || (owner < region_count
                    && observed.peer_files.get(owner).copied()
                        != Some(self.layout.0.regions[owner].len))
            {
                continue;
            }
            let guards = &mut consumers[consumer];
            let coordinate = (consumer as u32, owner as u32);
            let index = if let Some(&index) = guard_coordinates.get(&coordinate) {
                index
            } else {
                let index = guards.len();
                let retains_closure = owner.checked_sub(region_count).is_some_and(|index| {
                    let arena = &self.imports[index];
                    !(arena.imports().is_empty()
                        && arena.owners().is_empty()
                        && arena.sources().is_empty())
                });
                scratch.reserve(&mut guard_coordinates, 1)?;
                scratch.push(
                    guards,
                    Guard {
                        owner,
                        demands: Vec::new(),
                        retained: retains_closure,
                        removed: false,
                    },
                )?;
                guard_coordinates.insert(coordinate, index);
                index
            };
            let guard = &mut guards[index];
            if guard.retained {
                continue;
            }
            if let Some((edge, occurrence)) = candidate {
                let key = consumer_edge(consumer, edge);
                if !seen.contains_key(&key) {
                    scratch.reserve(&mut seen, 1)?;
                    scratch.push(&mut guard.demands, (edge, occurrence))?;
                    seen.insert(key, ());
                }
            } else {
                guard.retained = true;
                guard.demands.clear();
            }
        }
        for (consumer, guards) in consumers.iter_mut().enumerate() {
            match self.cover(consumer, guards, observed, &mut routes, scratch) {
                Err(PublishedValueError::Limit(ALLOWANCE)) => break,
                outcome => outcome?,
            }
        }
        Ok(routes)
    }

    fn cover(
        &self,
        consumer: usize,
        guards: &mut [Guard],
        observed: &Observations<'_>,
        routes: &mut Routes,
        scratch: &mut Scratch,
    ) -> Result<(), PublishedValueError> {
        if guards.len() < 2 || guards.iter().all(|guard| guard.retained) {
            return Ok(());
        }
        // The guard table is small relative to its use coordinates. A required
        // reference pins the guard as it is recorded and drops its proof work.
        scratch.charge(guards.len(), 0)?;
        guards.sort_unstable_by_key(|guard| guard.owner);

        let region_count = self.layout.0.regions.len();
        let size = |owner: usize| {
            if owner < region_count {
                self.layout.0.regions[owner].len as usize
            } else {
                self.imports[owner - region_count].local_nodes().len()
            }
        };
        let mut order = scratch.records(guards.len(), 0usize)?;
        for (index, item) in order.iter_mut().enumerate() {
            *item = index;
        }
        order.sort_unstable_by_key(|&index| (Reverse(size(guards[index].owner)), index));

        let mut selected = Vec::new();
        for index in order {
            if guards[index].retained {
                continue;
            }
            selected.clear();
            for &(edge, occurrence) in &guards[index].demands {
                let Some((target, guard)) =
                    self.alternate(edge, occurrence, index, guards, observed, scratch)?
                else {
                    break;
                };
                scratch.push(&mut selected, (edge, target, guard))?;
            }
            if selected.len() != guards[index].demands.len() {
                guards[index].retained = true;
                continue;
            }
            scratch.reserve(&mut routes.0, selected.len())?;
            // A destination stays held for the rest of this region, including
            // when every direct reference to a later source can also move.
            for &(edge, target, guard) in &selected {
                guards[guard].retained = true;
                routes.0.insert((consumer, edge), target);
            }
            guards[index].removed = true;
        }
        Ok(())
    }

    fn alternate(
        &self,
        edge: PublishedEdge,
        occurrence: NonZeroUsize,
        source: usize,
        guards: &[Guard],
        observed: &Observations<'_>,
        scratch: &mut Scratch,
    ) -> Result<Option<(PublishedEdge, usize)>, PublishedValueError> {
        let mut backing = None;
        let mut alternate = None;
        let mut visit = |candidate: Option<PublishedEdge>| {
            scratch.charge(1, 0)?;
            let Some((candidate, owner)) =
                candidate.and_then(|edge| self.owner(edge).map(|owner| (edge, owner)))
            else {
                return Ok(true);
            };
            let Ok(target) = guards.binary_search_by_key(&owner, |guard| guard.owner) else {
                return Ok(true);
            };
            if target == source || guards[target].removed {
                return Ok(true);
            }
            let Some(backing) = *backing.get_or_insert_with(|| self.backing(edge, occurrence))
            else {
                return Ok(false);
            };
            if self.backing(candidate, occurrence) == Some(backing) {
                let rank = (!guards[target].retained, edge_order(candidate));
                if alternate.is_none_or(|(prior, _, _)| rank < prior) {
                    alternate = Some((rank, candidate, target));
                }
            }
            Ok(true)
        };
        for candidate in observed.local_witnesses.peers(occurrence) {
            if candidate != edge && !visit(Some(candidate))? {
                return Ok(None);
            }
        }
        observed
            .index
            .visit_alternates(edge, occurrence, &mut visit)?;
        Ok(alternate.map(|(_, edge, guard)| (edge, guard)))
    }

    fn backing(&self, edge: PublishedEdge, occurrence: NonZeroUsize) -> Option<usize> {
        match edge {
            PublishedEdge::Local(node) => {
                let actual = self
                    .slots
                    .get(node.index())
                    .copied()
                    .flatten()
                    .and_then(self.frozen_occurrence)?;
                if actual != occurrence {
                    return None;
                }
                draft_file(self.rows, self.rows.get(node.index())?.as_ref()?)
            }
            PublishedEdge::Imported { arena, node } => {
                let arena = self.imports.get(arena.index())?;
                let PublishedNode::SourceArtifact(record) = arena.node(node).ok()? else {
                    return None;
                };
                if arena
                    .originals()
                    .anchored_occurrence(arena.original_slot(node)?)?
                    != occurrence
                {
                    return None;
                }
                arena
                    .source_artifact(record)
                    .ok()?
                    .source_artifact_backing()
                    .map(|(key, _)| key)
            }
        }
    }
}

struct Guard {
    owner: usize,
    demands: Vec<(PublishedEdge, NonZeroUsize)>,
    retained: bool,
    removed: bool,
}

fn draft_file(rows: &[Option<PublishedNode>], row: &PublishedNode) -> Option<usize> {
    let PublishedNode::SourceArtifact(PublishedSourceArtifact(storage)) = row else {
        return None;
    };
    let storage = match storage {
        SourceArtifactStorage::Local(anchor) => {
            let PublishedNode::SourceArtifact(PublishedSourceArtifact(storage)) =
                rows.get(anchor.index())?.as_ref()?
            else {
                return None;
            };
            storage
        }
        storage => storage,
    };
    let SourceArtifactStorage::Anchor { value, .. } = storage else {
        return None;
    };
    value.source_artifact_backing().map(|(backing, _)| backing)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestCover([(NonZeroUsize, PublishedEdge); 2]);

    impl PublishedFileCoverIndex for TestCover {
        fn has_prior(&self, import: PublishedImportId) -> bool {
            self.0.iter().any(|&(_, edge)| matches!(edge, PublishedEdge::Imported { arena, .. } if arena == import))
        }

        fn has_peers(&self) -> bool {
            self.0
                .iter()
                .any(|&(_, edge)| matches!(edge, PublishedEdge::Local(_)))
        }

        fn occurrence(&self, edge: PublishedEdge) -> Option<NonZeroUsize> {
            self.0
                .iter()
                .find_map(|&(key, candidate)| (edge == candidate).then_some(key))
        }

        fn visit_alternates(
            &self,
            _source: PublishedEdge,
            occurrence: NonZeroUsize,
            visit: &mut dyn FnMut(Option<PublishedEdge>) -> Result<bool, PublishedValueError>,
        ) -> Result<(), PublishedValueError> {
            for &(key, edge) in &self.0 {
                if key == occurrence && !visit(Some(edge))? {
                    break;
                }
            }
            Ok(())
        }
    }

    #[derive(Debug)]
    struct Originals {
        witnesses: Vec<NonZeroUsize>,
        imports: Arc<[PublishedValueArena]>,
    }

    impl PublishedOriginalBinding for Originals {
        fn as_any(&self) -> &dyn Any {
            self
        }

        fn root_count(&self) -> usize {
            self.witnesses.len()
        }

        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &self.imports
        }

        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            self.witnesses.get(slot.index()).copied()
        }
    }

    fn file(
        draft: &mut PublishedValueArenaBuilder,
        value: &crate::AnalysisValue,
        slot: usize,
    ) -> PublishedNodeId {
        let node = draft.reserve().unwrap();
        draft.set_source_artifact(node, value).unwrap();
        draft
            .set_original_slot(node, PublishedRootSlot::new(slot).unwrap())
            .unwrap();
        node
    }

    fn shard(files: &[(&crate::AnalysisValue, usize)]) -> PublishedValueArena {
        let mut draft = PublishedValueArenaBuilder::new();
        for (slot, (value, _)) in files.iter().enumerate() {
            file(&mut draft, value, slot);
        }
        draft
            .seal(Arc::new(Originals {
                witnesses: files
                    .iter()
                    .map(|(_, witness)| NonZeroUsize::new(*witness).unwrap())
                    .collect(),
                imports: Arc::from([]),
            }))
            .unwrap()
    }

    #[test]
    fn file_cover_declines_when_the_complete_observation_pass_cannot_fit() {
        let edge = PublishedEdge::Imported {
            arena: PublishedImportId(0),
            node: PublishedNodeId(0),
        };
        let witness = NonZeroUsize::new(1).unwrap();
        let cover = TestCover([(witness, edge); 2]);
        let mut capped = Observations::new(&cover, &|_| None, 4, BYTE_LIMIT);
        for from in [0, 0, 1] {
            capped.edge(&[], &[], PublishedNodeId(from), edge);
        }
        assert!(capped.complete);
        assert_eq!(capped.uses.len(), 2);
        capped.edge(&[], &[], PublishedNodeId(2), edge);
        assert!(!capped.complete);
        assert_eq!(capped.uses.len(), 2);

        // Three uses fit the original allowance. Placement leaves room for
        // two. Decline before inspecting any guarded origin or spending work.
        let layout = PublishedValueRegions::assign(&[1; 3], 1, &mut |_, _| Ok(())).unwrap();
        let mut observations = Observations::new(&cover, &|_| None, 6, BYTE_LIMIT);
        for from in 0..3 {
            observations.edge(&[], &[], PublishedNodeId(from), edge);
        }
        assert!(observations.complete);
        let mut work = 4;
        let mut bytes = BYTE_LIMIT;
        let routes = plan(
            Inputs {
                layout: &layout,
                rows: &[],
                slots: &[],
                imports: &[],
                frozen_occurrence: &|_| None,
            },
            observations,
            &mut work,
            &mut bytes,
        )
        .unwrap();
        assert!(routes.0.is_empty());
        assert_eq!((work, bytes), (4, BYTE_LIMIT));
    }

    #[test]
    fn local_witnesses_include_files_outside_the_direct_reference_inventory() {
        let source = |path| {
            crate::AnalysisValue::artifact(crate::AnalysisArtifact::Source(
                slug_identity_v2::CanonicalLabel::parse(path).unwrap(),
            ))
        };
        let a = source("@@//pkg:a");
        let b = source("@@//pkg:b");
        let extra = source("@@//pkg:extra");
        let prior = [shard(&[(&a, 1), (&b, 2), (&extra, 3)])];
        let prior_a = PublishedEdge::Imported {
            arena: PublishedImportId(0),
            node: PublishedNodeId(0),
        };
        let mut draft = PublishedValueArenaBuilder::new();
        let local_a = file(&mut draft, &a, 0);
        let local_b = file(&mut draft, &b, 1);
        let consumer = draft.reserve().unwrap();
        let rows = [
            Some(draft.node(local_a).unwrap().clone()),
            Some(draft.node(local_b).unwrap().clone()),
            None,
        ];
        let slots = [Some(PublishedRootSlot(0)), Some(PublishedRootSlot(1)), None];
        let frozen = |slot: PublishedRootSlot| NonZeroUsize::new(slot.index() + 1);
        let index = TestCover([
            (NonZeroUsize::new(1).unwrap(), prior_a),
            (NonZeroUsize::new(2).unwrap(), PublishedEdge::Local(local_b)),
        ]);
        let layout = PublishedValueRegions::assign(&[1, 1, 2], 2, &mut |_, _| Ok(())).unwrap();
        let peer = layout.location(local_a).unwrap().0;
        let user = layout.location(consumer).unwrap().0;
        let evaluate = |placement_budget| {
            let mut observed = Observations::new(&index, &frozen, 256, BYTE_LIMIT);
            for edge in [prior_a, PublishedEdge::Local(local_b)] {
                observed.edge(&rows, &slots, consumer, edge);
            }
            observed.begin_placement(2, 2, placement_budget);
            for node in [local_a, local_b] {
                observed.place_file(node, slots[node.index()], peer);
            }
            let placement_work = observed.placement_work();
            let mut work = placement_budget - placement_work;
            let mut bytes = BYTE_LIMIT;
            let routes = plan(
                Inputs {
                    layout: &layout,
                    rows: &rows,
                    slots: &slots,
                    imports: &prior,
                    frozen_occurrence: &frozen,
                },
                observed,
                &mut work,
                &mut bytes,
            )
            .unwrap();
            (routes.resolve(user, prior_a), placement_work)
        };
        assert_eq!(evaluate(256), (PublishedEdge::Local(local_a), 2));
        assert_eq!(evaluate(7), (prior_a, 0));
    }

    #[test]
    fn regional_cover_reuses_only_the_same_frozen_file_and_backing() {
        use slug_identity_v2::CanonicalLabel;

        use crate::AnalysisArtifact;
        use crate::AnalysisValue;

        let source = || {
            AnalysisValue::artifact(AnalysisArtifact::Source(
                CanonicalLabel::parse("@@//pkg:a").unwrap(),
            ))
        };
        let a = source();
        let other_backing = source();
        let b = AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse("@@//pkg:b").unwrap(),
        ));
        let primary = shard(&[(&a, 1), (&b, 2)]);

        for (secondary, witness, peer, expected_imports) in [
            (&a, 1, false, 1),
            (&a, 1, true, 1),
            (&a, 3, false, 2),
            (&other_backing, 1, false, 2),
        ] {
            let mut draft = PublishedValueArenaBuilder::new();
            let primary_id = draft.import(primary.clone()).unwrap();
            let first = if peer {
                PublishedEdge::Local(file(&mut draft, secondary, 0))
            } else {
                PublishedEdge::Imported {
                    arena: draft.import(shard(&[(secondary, witness)])).unwrap(),
                    node: PublishedNodeId(0),
                }
            };
            let second = PublishedEdge::Imported {
                arena: primary_id,
                node: PublishedNodeId(1),
            };
            let list = draft.reserve().unwrap();
            let range = draft.compact_edges(&[first, second]).unwrap();
            draft.set_node(list, PublishedNode::List(range)).unwrap();
            draft
                .set_original_slot(list, PublishedRootSlot::new(usize::from(peer)).unwrap())
                .unwrap();
            let emitted = draft
                .emit_regions_with_file_cover(
                    1 + usize::from(peer),
                    &[&[list]],
                    &TestCover([
                        (
                            NonZeroUsize::new(1).unwrap(),
                            PublishedEdge::Imported {
                                arena: primary_id,
                                node: PublishedNodeId(0),
                            },
                        ),
                        (NonZeroUsize::new(1).unwrap(), first),
                    ]),
                    &|slot| {
                        (peer && slot.index() == 0).then(|| NonZeroUsize::new(witness).unwrap())
                    },
                )
                .unwrap();
            let source_group =
                peer.then(|| emitted.layout().location(PublishedNodeId(0)).unwrap().0);
            let slots: Box<[_]> = emitted
                .layout()
                .regions()
                .map(|(_, rows)| RegionRootSlots {
                    slots: (0..rows)
                        .map(|index| {
                            (
                                PublishedNodeId(index as u32),
                                PublishedRootSlot(index as u32),
                            )
                        })
                        .collect(),
                    root_count: rows,
                    retained_root_records: rows,
                })
                .collect();
            let bound = emitted
                .bind(slots, |group, imports| {
                    Ok(Arc::new(Originals {
                        witnesses: vec![
                            NonZeroUsize::new(if source_group == Some(group) {
                                witness
                            } else {
                                10
                            })
                            .unwrap(),
                        ],
                        imports,
                    }))
                })
                .unwrap();
            let result = bound.value(list).unwrap();
            assert_eq!(result.arena().imports().len(), expected_imports);
            let PublishedNode::List(range) = result.node() else {
                panic!("expected list")
            };
            let links = result.arena().edges(*range).unwrap();
            let actual = result.arena().resolve(links.get(0).unwrap()).unwrap();
            assert_eq!(
                actual
                    .arena()
                    .originals()
                    .anchored_occurrence(actual.original_slot().unwrap())
                    .unwrap()
                    .get(),
                witness
            );
            let PublishedNode::SourceArtifact(record) = actual.node() else {
                panic!("expected File")
            };
            assert_eq!(
                actual
                    .arena()
                    .source_artifact(record)
                    .unwrap()
                    .source_artifact_backing()
                    .unwrap()
                    .0,
                secondary.source_artifact_backing().unwrap().0,
            );
            let actual = result.arena().resolve(links.get(1).unwrap()).unwrap();
            assert_eq!(actual.arena().identity(), primary.identity());
        }
    }
}
