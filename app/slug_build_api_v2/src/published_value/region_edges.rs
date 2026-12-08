//! Relocate checked rows and their ordered references into separate arenas.
use std::mem::size_of;
use std::mem::size_of_val;

use super::depset_backing::SuccessorSummary;
use super::edge_backing::EdgeBackingOrdinals;
use super::edge_backing::EdgeView;
use super::edge_backing::PackedEdgeWords;
use super::edge_backing::RegionalEdgeWriter;
use super::file_cover::Routes;
use super::*;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(in crate::published_value) enum RegionImport {
    Prior(PublishedImportId),
    Region(u16),
}

pub(in crate::published_value) struct RebasedRegion {
    pub(in crate::published_value) rows: Vec<Option<PublishedNode>>,
    pub(in crate::published_value) edges: RebasedEdges,
    pub(in crate::published_value) depset_inputs: Vec<u64>,
    pub(in crate::published_value) imports: Box<[RegionImport]>,
    pub(in crate::published_value) has_regional_users: bool,
}

/// Final prior-import users, recorded once when their rebased coordinates are
/// assigned. A mask describes the routed imports, including any File cover.
pub(in crate::published_value) struct PriorImportUses {
    pub(in crate::published_value) masks: Vec<u64>,
    pub(in crate::published_value) repeated_consumers: u64,
    pub(in crate::published_value) repeated: RepeatedPriorImports,
    pub(in crate::published_value) declarations: usize,
}

pub(in crate::published_value) struct RepeatedPriorImports {
    words: Vec<u64>,
    len: usize,
}

impl RepeatedPriorImports {
    pub(in crate::published_value) fn word_count(roots: usize) -> usize {
        roots.div_ceil(u64::BITS as usize)
    }

    pub(in crate::published_value) fn new(roots: usize) -> Self {
        Self {
            words: vec![0; Self::word_count(roots)],
            len: 0,
        }
    }

    fn record(&mut self, id: PublishedImportId) {
        let word_bits = u64::BITS as usize;
        let word = &mut self.words[id.index() / word_bits];
        let bit = 1 << (id.index() % word_bits);
        debug_assert_eq!(*word & bit, 0);
        *word |= bit;
        self.len += 1;
    }

    pub(in crate::published_value) fn len(&self) -> usize {
        self.len
    }

    pub(in crate::published_value) fn scan_work(&self) -> usize {
        self.words.len() + self.len
    }

    pub(in crate::published_value) fn ordinals(&self) -> impl Iterator<Item = usize> + '_ {
        self.words.iter().enumerate().flat_map(|(word, &bits)| {
            let mut bits = bits;
            std::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let lane = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                Some(word * u64::BITS as usize + lane)
            })
        })
    }
}

pub(in crate::published_value) struct RebasedEdges {
    pub(in crate::published_value) packed: PackedEdgeWords,
    pub(in crate::published_value) ordinals: EdgeBackingOrdinals,
}

impl RebasedEdges {
    pub(in crate::published_value) fn view(&self) -> EdgeView<'_> {
        EdgeView::Packed(&self.packed)
    }
}

pub(super) type Charge<'a> = &'a mut dyn FnMut(usize, usize) -> Result<(), PublishedValueError>;

#[derive(Clone, Copy)]
pub(in crate::published_value) struct RegionSources<'a> {
    pub(in crate::published_value) edges: &'a [PublishedEdge],
    pub(in crate::published_value) depset_inputs: &'a [u64],
    pub(in crate::published_value) import_count: usize,
    pub(in crate::published_value) import_rows: usize,
}

pub(in crate::published_value) fn emit(
    layout: &PublishedValueRegions,
    rows: Vec<Option<PublishedNode>>,
    offsets: projection::ProjectionOffsets,
    source: RegionSources<'_>,
    file_routes: &Routes,
    mut prior_uses: Option<&mut PriorImportUses>,
    mut charge: impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    mut observe: impl FnMut(usize, &PublishedNode) -> Result<(), PublishedValueError>,
) -> Result<Box<[RebasedRegion]>, PublishedValueError> {
    if rows.len() != layout.0.locations.len() || offsets.len() != rows.len() {
        return Err(PublishedValueError::Invalid("region buffer count"));
    }
    let count = layout.0.regions.len();
    let regions_per_word = u64::BITS as usize;
    let user_words = count.div_ceil(regions_per_word);
    charge(
        2 * count + user_words,
        rows.len() * size_of::<Option<PublishedNode>>()
            + count * (size_of::<RegionOutput>() + size_of::<RebasedRegion>())
            + user_words * size_of::<u64>(),
    )?;
    let node_count = layout
        .0
        .regions
        .iter()
        .map(|region| region.len as usize)
        .max()
        .unwrap_or(0)
        .max(source.import_rows);
    // A destination can reference a prior arena or a strict sibling dependency.
    let import_count = (source.import_count + count.saturating_sub(1)).min(NODE_LIMIT);
    let mut buffers: Vec<_> = layout
        .0
        .regions
        .iter()
        .map(|region| RegionOutput {
            rows: Vec::with_capacity(region.len as usize),
            lookup: FxHashMap::default(),
            edges: RegionalEdgeWriter::new(node_count, import_count),
            depsets: Vec::new(),
            depset_bit_len: 0,
            imports: Vec::new(),
        })
        .collect();
    let mut successors = Vec::new();
    let mut regional_users = vec![0; user_words];
    for (index, (row, &location)) in rows.into_iter().zip(&layout.0.locations).enumerate() {
        let mut row = row.ok_or(PublishedValueError::Invalid("incomplete row"))?;
        let group = (location >> u16::BITS) as usize;
        let output = &mut buffers[group];
        let ordinal = (location & u16::MAX as u32) as usize;
        if output.rows.len() != ordinal || ordinal >= layout.0.regions[group].len as usize {
            return Err(PublishedValueError::Invalid("region row ordinal"));
        }
        observe(group, &row)?;
        let prechecked = offsets.references(index);
        let pending =
            if projection::is_symbolic(&row) || matches!(row, PublishedNode::SourceArtifact(_)) {
                if prechecked != 0 {
                    return Err(PublishedValueError::Invalid("rebased containment count"));
                }
                None
            } else {
                Some(prechecked)
            };
        let mut context = Rebase {
            group,
            layout,
            source,
            file_routes,
            charge: &mut charge,
            successors: &mut successors,
            output,
            regional_users: &mut regional_users,
            prior_uses: prior_uses.as_deref_mut(),
            pending,
        };
        context.row(&mut row)?;
        if context.pending.is_some_and(|count| count != 0) {
            return Err(PublishedValueError::Invalid("rebased containment count"));
        }
        output.rows.push(Some(row));
    }
    buffers
        .into_iter()
        .enumerate()
        .map(|(index, output)| {
            let word = regional_users[index / regions_per_word];
            let imported = word & (1 << (index % regions_per_word)) != 0;
            output.finish(imported, &mut charge)
        })
        .collect()
}

struct RegionOutput {
    rows: Vec<Option<PublishedNode>>,
    lookup: FxHashMap<RegionImport, PublishedImportId>,
    edges: RegionalEdgeWriter,
    depsets: Vec<u64>,
    depset_bit_len: usize,
    imports: Vec<RegionImport>,
}

impl RegionOutput {
    fn finish(
        self,
        has_regional_users: bool,
        charge: Charge<'_>,
    ) -> Result<RebasedRegion, PublishedValueError> {
        let (packed, ordinals) = self.edges.finish();
        Ok(RebasedRegion {
            rows: self.rows,
            edges: RebasedEdges { packed, ordinals },
            depset_inputs: self.depsets,
            imports: finish_buffer(self.imports, charge)?,
            has_regional_users,
        })
    }
}

fn finish_buffer<T>(values: Vec<T>, charge: Charge<'_>) -> Result<Box<[T]>, PublishedValueError> {
    if values.len() < values.capacity() {
        charge(0, size_of_val(values.as_slice()))?;
    }
    Ok(values.into_boxed_slice())
}

struct Rebase<'a> {
    group: usize,
    layout: &'a PublishedValueRegions,
    source: RegionSources<'a>,
    file_routes: &'a Routes,
    charge: Charge<'a>,
    successors: &'a mut Vec<PublishedDepsetInput>,
    output: &'a mut RegionOutput,
    regional_users: &'a mut [u64],
    prior_uses: Option<&'a mut PriorImportUses>,
    // The removed containment recount is replaced here, in the admitted row
    // move. Each adjacency count pays just the corresponding row's edges.
    pending: Option<usize>,
}

impl Rebase<'_> {
    fn reference(&mut self) -> Result<(), PublishedValueError> {
        if let Some(pending) = &mut self.pending {
            *pending = pending
                .checked_sub(1)
                .ok_or(PublishedValueError::Invalid("rebased containment count"))?;
            Ok(())
        } else {
            (self.charge)(1, 0)
        }
    }

    fn import(&mut self, key: RegionImport) -> Result<PublishedImportId, PublishedValueError> {
        if let Some(&id) = self.output.lookup.get(&key) {
            return Ok(id);
        }
        let id = PublishedImportId::new(self.output.imports.len())?;
        if self.output.lookup.len() == self.output.lookup.capacity() {
            let buckets = ((self.output.lookup.len() + 1) * 4).next_power_of_two();
            (self.charge)(
                0,
                buckets * (size_of::<(RegionImport, PublishedImportId)>() + 1),
            )?;
            self.output.lookup.reserve(1);
        }
        reserve(&mut self.output.imports, 1, NODE_LIMIT, self.charge)?;
        if let RegionImport::Region(region) = key {
            let region = usize::from(region);
            let regions_per_word = u64::BITS as usize;
            self.regional_users[region / regions_per_word] |= 1 << (region % regions_per_word);
        }
        if let Some(uses) = &mut self.prior_uses {
            uses.declarations += 1;
            if let RegionImport::Prior(prior) = key {
                let mask = &mut uses.masks[prior.index()];
                // Each region registers a coordinate once. A second user
                // makes this prior eligible for a grouped seed.
                let previous = *mask;
                if previous.is_power_of_two() {
                    uses.repeated.record(prior);
                }
                *mask |= 1 << self.group;
                if previous != 0 {
                    uses.repeated_consumers |= *mask;
                }
            }
        }
        self.output.lookup.insert(key, id);
        self.output.imports.push(key);
        Ok(id)
    }

    fn edge(&mut self, edge: PublishedEdge) -> Result<PublishedEdge, PublishedValueError> {
        self.reference()?;
        let edge = self.file_routes.resolve(self.group, edge);
        let (owner, node) = match edge {
            PublishedEdge::Local(old) => {
                let (group, node) = self
                    .layout
                    .location(old)
                    .ok_or(PublishedValueError::Invalid("region destination"))?;
                if group == self.group {
                    return Ok(PublishedEdge::Local(node));
                }
                let from = self.layout.0.regions[self.group].consumers;
                let to = self.layout.0.regions[group].consumers;
                if from == to || from & !to != 0 {
                    return Err(PublishedValueError::Invalid("region dependency"));
                }
                (RegionImport::Region(group as u16), node)
            }
            PublishedEdge::Imported { arena, node } => {
                if arena.index() >= self.source.import_count {
                    return Err(PublishedValueError::Invalid("region prior import"));
                }
                (RegionImport::Prior(arena), node)
            }
        };
        Ok(PublishedEdge::Imported {
            arena: self.import(owner)?,
            node,
        })
    }

    fn local(&mut self, id: &mut PublishedNodeId) -> Result<(), PublishedValueError> {
        self.reference()?;
        let (owner, offset) = self
            .layout
            .location(*id)
            .ok_or(PublishedValueError::Invalid("region backing"))?;
        if owner != self.group {
            return Err(PublishedValueError::Invalid("split local backing"));
        }
        *id = offset;
        Ok(())
    }

    fn single(&mut self, edge: &mut PublishedEdge) -> Result<(), PublishedValueError> {
        *edge = self.edge(*edge)?;
        Ok(())
    }

    fn optional(&mut self, edge: &mut Option<PublishedEdge>) -> Result<(), PublishedValueError> {
        if let Some(edge) = edge {
            self.single(edge)?;
        }
        Ok(())
    }

    fn range(&mut self, range: &mut PublishedEdgeRange) -> Result<(), PublishedValueError> {
        let original = range
            .resolve(self.source.edges)
            .ok_or(PublishedValueError::Invalid("region edge range"))?;
        let start = self.output.edges.len();
        let len = original.len();
        const INLINE: usize = PublishedEdgeRange::INLINE_MAX;
        if len <= INLINE {
            let mut slots = [PublishedEdge::Local(PublishedNodeId(0)); INLINE];
            for (slot, edge) in slots.iter_mut().zip(original.iter()) {
                *slot = self.edge(edge)?;
            }
            let relocated = &slots[..len];
            if let Some(inline) = PublishedEdgeRange::pack_inline(relocated) {
                *range = inline;
                return Ok(());
            }
            self.output.edges.reserve_span(len, self.charge)?;
            for &edge in relocated {
                self.output.edges.push(edge)?;
            }
        } else {
            let mut edges = original.iter();
            let mut run = ids::EdgeRun::new(self.edge(edges.next().unwrap())?);
            for edge in edges.by_ref() {
                let relocated = self.edge(edge)?;
                if !run.push(relocated) {
                    self.output.edges.reserve_span(len, self.charge)?;
                    // Materialize the checked prefix only after it stops fitting.
                    for prefix in run.iter() {
                        self.output.edges.push(prefix)?;
                    }
                    self.output.edges.push(relocated)?;
                    for edge in edges {
                        let relocated = self.edge(edge)?;
                        self.output.edges.push(relocated)?;
                    }
                    *range = PublishedEdgeRange {
                        start: start as u32,
                        len: len as u32,
                    };
                    return Ok(());
                }
            }
            *range = run.pack();
            return Ok(());
        }
        *range = PublishedEdgeRange {
            start: start as u32,
            len: len as u32,
        };
        Ok(())
    }

    fn depset(&mut self, range: &mut PublishedDepsetRange) -> Result<(), PublishedValueError> {
        let original = range.resolve(self.source.depset_inputs)?;
        self.successors.clear();
        reserve(self.successors, original.len(), EDGE_LIMIT, self.charge)?;
        let mut summary = SuccessorSummary::default();
        for input in original.iter() {
            let edge = self.edge(input.edge())?;
            let transitive = input.is_transitive();
            summary.observe(edge, transitive);
            self.successors
                .push(PublishedDepsetInput::with_relation(edge, transitive));
        }
        *range = PublishedDepsetRange::new(self.output.depset_bit_len, self.successors, summary);
        let records = range.record_count();
        (self.charge)(records, 0)?;
        reserve(&mut self.output.depsets, records, EDGE_LIMIT, self.charge)?;
        range.append(
            self.successors,
            &mut self.output.depsets,
            &mut self.output.depset_bit_len,
        );
        Ok(())
    }

    fn slice<'a, T: Clone>(
        &mut self,
        values: &'a mut Arc<[T]>,
    ) -> Result<&'a mut [T], PublishedValueError> {
        if values.is_empty() {
            return Ok(&mut []);
        }
        if Arc::get_mut(values).is_none() {
            (self.charge)(
                values.len(),
                size_of_val(values.as_ref()) + 2 * size_of::<usize>(),
            )?;
        }
        Ok(Arc::make_mut(values))
    }

    fn code(&mut self, code: &mut PublishedCode) -> Result<(), PublishedValueError> {
        self.range(&mut code.dependencies)?;
        for global in self.slice(&mut code.globals)? {
            self.optional(&mut global.value)?;
        }
        Ok(())
    }

    fn parameters(
        &mut self,
        parameters: &mut Arc<[PublishedParameter]>,
    ) -> Result<(), PublishedValueError> {
        for parameter in self.slice(parameters)? {
            self.optional(&mut parameter.annotation)?;
            if let PublishedParameterRequirement::Defaulted(edge) = &mut parameter.requirement {
                self.single(edge)?;
            }
        }
        Ok(())
    }

    fn row(&mut self, row: &mut PublishedNode) -> Result<(), PublishedValueError> {
        match row {
            PublishedNode::Function(f) => {
                self.code(&mut f.code)?;
                self.parameters(&mut f.parameters)?;
                self.optional(&mut f.return_annotation)?;
                self.range(&mut f.captures)
            }
            PublishedNode::Intrinsic(i) => {
                self.parameters(&mut i.parameters)?;
                self.optional(&mut i.return_annotation)?;
                self.optional(&mut i.receiver)
            }
            PublishedNode::Code(code) => self.code(code),
            PublishedNode::ProviderConstructor(constructor) => self.optional(&mut constructor.init),
            PublishedNode::RawProviderConstructor { provider, .. } => self.single(provider),
            PublishedNode::Cell { contents } => self.optional(contents),
            PublishedNode::Set(range)
            | PublishedNode::List(range)
            | PublishedNode::Tuple(range)
            | PublishedNode::Dictionary(range)
            | PublishedNode::Struct { values: range, .. } => self.range(range),
            PublishedNode::Provider(provider) => self.range(&mut provider.values),
            PublishedNode::ConfiguredTarget { providers, .. } => {
                for provider in self.slice(providers)? {
                    match provider {
                        PublishedTargetProvider::Occurrence(view)
                        | PublishedTargetProvider::Native { view, .. } => self.single(view)?,
                        PublishedTargetProvider::FileDefault(default) => {
                            self.local(&mut default.0)?
                        }
                    }
                }
                Ok(())
            }
            PublishedNode::FileTarget(target) => match &mut target.default {
                FileTargetDefault::View(default) => self.local(&mut default.0),
                FileTargetDefault::Source(_) => Ok(()),
            },
            PublishedNode::Depset(depset) => self.depset(&mut depset.successors),
            PublishedNode::CcVariables(variables) => {
                self.optional(&mut variables.parent)?;
                for (_, edge) in self.slice(&mut variables.locals)? {
                    self.single(edge)?;
                }
                for (_, seed) in self.slice(&mut variables.seed)? {
                    match seed {
                        PublishedVariableSeed::Value(edge) => self.single(edge)?,
                        PublishedVariableSeed::Sequence(range) => self.range(range)?,
                        PublishedVariableSeed::Missing | PublishedVariableSeed::Error(_) => {}
                    }
                }
                Ok(())
            }
            PublishedNode::SourceArtifact(PublishedSourceArtifact(storage)) => match storage {
                SourceArtifactStorage::Local(anchor) => self.local(anchor),
                SourceArtifactStorage::Anchor { .. } => Ok(()),
            },
            PublishedNode::Native(_) | PublishedNode::Leaf(_) => Ok(()),
        }
    }
}

fn reserve<T>(
    values: &mut Vec<T>,
    additional: usize,
    limit: usize,
    charge: Charge<'_>,
) -> Result<(), PublishedValueError> {
    let needed = values.len() + additional;
    if needed > limit {
        return Err(PublishedValueError::Limit("region reference storage"));
    }
    let capacity = values.capacity();
    if needed > capacity {
        let next = (2 * capacity).max(needed).min(limit);
        // Old and new allocations coexist if the allocator moves the buffer.
        charge(0, next * size_of::<T>())?;
        values.reserve_exact(next - values.len());
    }
    Ok(())
}

pub(super) fn verify(
    original: &ArenaRows,
    layout: &PublishedValueRegions,
    source: RegionSources<'_>,
    regions: &[RebasedRegion],
    mut probe: impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
) -> Result<(usize, usize, usize), PublishedValueError> {
    let mut cross = 0;
    let mut prior = 0;
    for region in regions {
        probe(region.imports.len(), 0)?;
        for import in &region.imports {
            match import {
                RegionImport::Region(_) => cross += 1,
                RegionImport::Prior(_) => prior += 1,
            }
        }
    }
    let mut expected = Vec::new();
    let mut references = 0;
    for (index, old) in original.iter().enumerate() {
        probe(1, 0)?;
        let (group, destination) = layout
            .location(PublishedNodeId(index as u32))
            .ok_or(PublishedValueError::Invalid("missing region destination"))?;
        let region = &regions[group];
        let rebound = region.rows[destination.index()]
            .as_ref()
            .ok_or(PublishedValueError::Invalid("missing rebased row"))?;
        expected.clear();
        let mut record = |edge| {
            probe(1, 0)?;
            reserve(&mut expected, 1, EDGE_LIMIT, &mut probe)?;
            let address = match edge {
                PublishedEdge::Local(node) => {
                    let (owner, node) = layout.location(node).ok_or(
                        PublishedValueError::Invalid("missing reference destination"),
                    )?;
                    (RegionImport::Region(owner as u16), node)
                }
                PublishedEdge::Imported { arena, node } => (RegionImport::Prior(arena), node),
            };
            expected.push(address);
            Ok(())
        };
        if let PublishedNode::SourceArtifact(PublishedSourceArtifact(
            SourceArtifactStorage::Local(anchor),
        )) = old
        {
            record(PublishedEdge::Local(*anchor))?;
        }
        projection::visit_edges(
            old,
            EdgeView::Stored(source.edges),
            source.depset_inputs,
            false,
            record,
        )?;
        references += expected.len();
        let mut expected = expected.iter().copied();
        let mut compare = |edge| {
            probe(1, 0)?;
            let address = match edge {
                PublishedEdge::Local(node) => (RegionImport::Region(group as u16), node),
                PublishedEdge::Imported { arena, node } => {
                    let key = *region
                        .imports
                        .get(arena.index())
                        .ok_or(PublishedValueError::Invalid("rebased import index"))?;
                    (key, node)
                }
            };
            if expected.next() != Some(address) {
                return Err(PublishedValueError::Invalid("rebased reference order"));
            }
            Ok(())
        };
        if let PublishedNode::SourceArtifact(PublishedSourceArtifact(
            SourceArtifactStorage::Local(anchor),
        )) = rebound
        {
            compare(PublishedEdge::Local(*anchor))?;
        }
        projection::visit_edges(
            rebound,
            region.edges.view(),
            &region.depset_inputs,
            false,
            compare,
        )?;
        if expected.next().is_some() {
            return Err(PublishedValueError::Invalid("rebased reference count"));
        }
        if let PublishedNode::Depset(old) = old {
            let PublishedNode::Depset(rebound) = rebound else {
                return Err(PublishedValueError::Invalid("rebased depset type"));
            };
            let old = old.successors.resolve(source.depset_inputs)?;
            let rebound = rebound.successors.resolve(&region.depset_inputs)?;
            probe(old.len() + rebound.len(), 0)?;
            if !old
                .iter()
                .map(PublishedDepsetInput::is_transitive)
                .eq(rebound.iter().map(PublishedDepsetInput::is_transitive))
            {
                return Err(PublishedValueError::Invalid("rebased depset relationships"));
            }
        }
    }
    Ok((references, cross, prior))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebased_run_uses_an_import_or_materializes_its_exact_prefix() {
        let count = 12;
        let original: Vec<_> = (1..=count)
            .map(|node| PublishedEdge::Local(PublishedNodeId(node as u32)))
            .collect();
        let mut run = ids::EdgeRun::new(original[0]);
        assert!(original[1..].iter().all(|&edge| run.push(edge)));
        let range = run.pack();
        let mut charge = |_, _| Ok(());
        for split in [false, true] {
            let mut masks = vec![3; count + 1];
            masks[0] = 1;
            if split {
                masks[count] = 1;
            }
            let layout = PublishedValueRegions::assign(&masks, 2, &mut charge).unwrap();
            let mut rows = vec![Some(PublishedNode::List(range))];
            rows.extend((0..count).map(|_| Some(PublishedNode::Cell { contents: None })));
            let mut offsets = vec![count as u32; count + 2];
            offsets[0] = 0;
            let regions = emit(
                &layout,
                rows,
                projection::ProjectionOffsets::for_test(offsets),
                RegionSources {
                    edges: &[],
                    depset_inputs: &[],
                    import_count: 0,
                    import_rows: 0,
                },
                &Routes::default(),
                None,
                charge,
                |_, _| Ok(()),
            )
            .unwrap();
            let region = &regions[0];
            let Some(PublishedNode::List(relocated)) = &region.rows[0] else {
                panic!("expected rebased list");
            };
            let decoded = region.edges.view().resolve(*relocated).unwrap();
            let expected = (1..=count).map(|index| {
                let (group, node) = layout.location(PublishedNodeId(index as u32)).unwrap();
                if group == 0 {
                    PublishedEdge::Local(node)
                } else {
                    PublishedEdge::Imported {
                        arena: PublishedImportId(0),
                        node,
                    }
                }
            });
            assert!(decoded.iter().eq(expected));
            assert_eq!(region.edges.view().len(), if split { count } else { 0 });
            assert_eq!(region.imports.as_ref(), &[RegionImport::Region(1)]);
        }
    }

    #[test]
    fn owned_regions_rebase_depset_order_and_distinguish_both_import_domains() {
        let mut charge = |_, _| Ok(());
        let layout = PublishedValueRegions::assign(&[1, 3, 3], 2, &mut charge).unwrap();
        let local = |id| PublishedEdge::Local(PublishedNodeId(id));
        let foreign = |id, node| PublishedEdge::Imported {
            arena: PublishedImportId(id),
            node: PublishedNodeId(node),
        };
        let inputs = [
            PublishedDepsetInput::direct(local(2)),
            PublishedDepsetInput::transitive(local(1)),
            PublishedDepsetInput::transitive(foreign(3, 13)),
        ];
        let mut summary = SuccessorSummary::default();
        for input in inputs {
            summary.observe(input.edge(), input.is_transitive());
        }
        let range = PublishedDepsetRange::new(0, &inputs, summary);
        let depset = |successors| {
            PublishedNode::Depset(PublishedDepset {
                order: crate::DepsetOrder::Default,
                element_type: AnalysisValueType::Function,
                depth: 2,
                occurrence: crate::AnalysisDepsetOccurrence::new(),
                successors,
            })
        };
        let mut backing = Vec::new();
        range.append(&inputs, &mut backing, &mut 0);
        let source = RegionSources {
            edges: &[],
            depset_inputs: &backing,
            import_count: 4,
            import_rows: 14,
        };
        let emit_with_count = |count| {
            emit(
                &layout,
                vec![
                    Some(depset(range)),
                    Some(depset(PublishedDepsetRange::stored(0, 0))),
                    Some(PublishedNode::Cell { contents: None }),
                ],
                projection::ProjectionOffsets::for_test(vec![0, count, count, count]),
                source,
                &Routes::default(),
                None,
                charge,
                |_, _| Ok(()),
            )
        };
        for invalid in [2, 4] {
            assert!(matches!(
                emit_with_count(invalid),
                Err(PublishedValueError::Invalid("rebased containment count"))
            ));
        }
        let regions = emit_with_count(3).unwrap();
        drop((layout, backing));
        assert_eq!(
            regions[0].imports.as_ref(),
            &[
                RegionImport::Region(1),
                RegionImport::Prior(PublishedImportId(3))
            ]
        );
        assert!(regions[1].imports.is_empty());
        assert!(!regions[0].has_regional_users);
        assert!(regions[1].has_regional_users);
        let Some(PublishedNode::Depset(root)) = &regions[0].rows[0] else {
            panic!("expected rebased depset");
        };
        assert!(
            root.successors
                .resolve(&regions[0].depset_inputs)
                .unwrap()
                .iter()
                .eq([
                    PublishedDepsetInput::direct(foreign(0, 1)),
                    PublishedDepsetInput::transitive(foreign(0, 0)),
                    PublishedDepsetInput::transitive(foreign(1, 13)),
                ])
        );
    }
}
