//! Compact ordered destinations in one word allocation.
use std::ops::Range;

use super::edge_pages::EdgePages;
use super::edge_pages::EdgeSharingWork;
use super::ids::EdgeRun;
use super::ids::SharedArenaEdges;
use super::shared_slices::SharedSlices;
use super::*;

const _: () = assert!(NODE_LIMIT <= 1 << u16::BITS);
const _: () = assert!(EDGE_LIMIT <= u32::MAX as usize);

/// Observed in the checked append and relocation loops that write the backing.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct EdgeOrdinals {
    max_node: u32,
    max_import: u32,
    imported: usize,
}

impl EdgeOrdinals {
    pub(super) fn observe(&mut self, edge: PublishedEdge) {
        let (node, import) = edge.coordinates();
        self.observe_coordinates(node, import);
    }

    fn observe_coordinates(&mut self, node: u32, import: u32) {
        if let Some(arena) = import.checked_sub(1) {
            self.imported += 1;
            self.max_import = self.max_import.max(arena);
        }
        self.max_node = self.max_node.max(node);
    }

    pub(super) fn interleaved_widths(self) -> (u8, u8) {
        let node_bits = ordinal_bits(self.max_node);
        let import_bits = if self.imported == 0 {
            0
        } else {
            ordinal_bits(self.max_import + 1)
        };
        (node_bits, import_bits)
    }

    fn packing(self, len: usize) -> EdgePacking {
        let (node_bits, import_bits) = self.interleaved_widths();
        let inline_imports = EdgePacking {
            layout: EdgeWordLayout::Interleaved {
                node_bits,
                import_bits,
            },
            records: words_for_bits(len, node_bits + import_bits),
            scan: 0,
            tail_bounds: None,
        };
        if import_bits == 0 {
            return inline_imports;
        }
        let import_bits = ordinal_bits(self.max_import);
        // The prefix is the number of earlier imports. Leave the rest of
        // the word for the local/import mask.
        let group_bits = u64::BITS as u8 - ordinal_bits((self.imported - 1) as u32);
        let indexed = EdgePacking {
            layout: EdgeWordLayout::IndexedImports {
                node_bits,
                import_bits,
                group_bits,
            },
            records: words_for_bits(len, node_bits)
                + len.div_ceil(usize::from(group_bits))
                + words_for_bits(self.imported, import_bits),
            scan: 0,
            tail_bounds: None,
        };
        if inline_imports.records <= indexed.records {
            inline_imports
        } else {
            indexed
        }
    }
}

fn ordinal_bits(maximum: u32) -> u8 {
    (u32::BITS - maximum.leading_zeros()).max(1) as u8
}

fn words_for_bits(len: usize, bits: u8) -> usize {
    (len * usize::from(bits)).div_ceil(u64::BITS as usize)
}

const BLOCK_SHIFTS: [u8; 4] = [4, 5, 6, 7];

/// Full-width and block forecasts share the checked append and relocation loops.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct EdgeBackingOrdinals {
    global: EdgeOrdinals,
    blocks: [BlockForecast; BLOCK_SHIFTS.len()],
}

#[derive(Clone, Copy, Debug, Default)]
struct BlockForecast {
    open: BlockBounds,
    records: usize,
    payload_bits: usize,
}

impl EdgeBackingOrdinals {
    pub(super) fn observe(&mut self, edge: PublishedEdge, index: usize) {
        self.observe_blocks(edge, index, |_, _, _| {});
    }

    fn observe_blocks(
        &mut self,
        edge: PublishedEdge,
        index: usize,
        mut closed: impl FnMut(usize, u8, BlockPacking),
    ) {
        let (node, import) = edge.coordinates();
        self.global.observe_coordinates(node, import);
        self.blocks[0].open.observe(node, import);
        // A closed child contributes its bounds once to its parent.
        for (level, shift) in BLOCK_SHIFTS.into_iter().enumerate() {
            let block_len = 1 << shift;
            if !(index + 1).is_multiple_of(block_len) {
                break;
            }
            let block = &mut self.blocks[level];
            let finished = std::mem::take(&mut block.open);
            let plan = finished.packing(block_len);
            block.records += plan.records;
            block.payload_bits += plan.dense_payload_bits(block_len, finished.local_count);
            closed(block_len, finished.local_count, plan);
            if let Some(parent) = self.blocks.get_mut(level + 1) {
                parent.open.include(finished);
            }
        }
    }

    fn regional_tail(&self, len: usize) -> (u8, BlockPacking) {
        let mut tail = BlockBounds::default();
        for (block, shift) in self.blocks.iter().zip(BLOCK_SHIFTS) {
            if 1 << shift > REGIONAL_EDGE_GROUP {
                break;
            }
            tail.include(block.open);
        }
        (tail.local_count, tail.packing(len))
    }

    pub(super) fn packing(self, len: usize, work_available: usize) -> EdgePacking {
        let mut best = self.global.packing(len);
        if len == 0 || work_available == 0 {
            return best;
        }
        let mut tail = BlockBounds::default();
        for (block, shift) in self.blocks.into_iter().zip(BLOCK_SHIFTS) {
            // The larger open block owns completed children. Combine their
            // bounds with the unfinished descendants for the exact tail.
            tail.include(block.open);
            let tail_len = len % (1 << shift);
            let scan = len - tail_len;
            let mut records = block.records;
            let mut payload_bits = block.payload_bits;
            if tail_len != 0 {
                let plan = tail.packing(tail_len);
                records += plan.records;
                payload_bits += plan.dense_payload_bits(tail_len, tail.local_count);
            }
            let dense_records = len.div_ceil(1 << shift) + payload_bits.div_ceil(64);
            let dense = payload_bits < 1 << BLOCK_OFFSET_BITS && dense_records < records;
            if dense {
                records = dense_records;
            }
            if (records, scan) < (best.records, best.scan) && scan + records <= work_available {
                best = EdgePacking {
                    layout: EdgeWordLayout::Blocks { shift, dense },
                    records,
                    scan,
                    tail_bounds: (tail_len != 0).then_some(tail),
                };
            }
        }
        best
    }
}

#[derive(Clone, Copy, Debug)]
struct OrdinalBounds {
    min: u32,
    max: u32,
}

impl Default for OrdinalBounds {
    fn default() -> Self {
        Self {
            min: u32::MAX,
            max: 0,
        }
    }
}

impl OrdinalBounds {
    fn observe(&mut self, ordinal: u32) {
        self.min = self.min.min(ordinal);
        self.max = self.max.max(ordinal);
    }

    fn include(&mut self, other: Self) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
    }

    fn present(self) -> bool {
        self.min != u32::MAX
    }

    fn bits(self) -> u8 {
        delta_bits(self.max - self.min)
    }
}

struct NodeLane {
    base: u32,
    foreign_base: Option<u32>,
    bits: u8,
}

impl NodeLane {
    fn records(&self, len: usize, import_bits: u8) -> usize {
        1 + usize::from(self.foreign_base.is_some()) + words_for_bits(len, self.bits + import_bits)
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct BlockBounds {
    local_nodes: OrdinalBounds,
    foreign_nodes: OrdinalBounds,
    imports: OrdinalBounds,
    local_count: u8,
}

impl BlockBounds {
    fn observe(&mut self, node: u32, import: u32) {
        if import == 0 {
            self.local_nodes.observe(node);
            self.local_count += 1;
        } else {
            self.foreign_nodes.observe(node);
            self.imports.observe(import);
        }
    }

    fn include(&mut self, child: Self) {
        self.local_nodes.include(child.local_nodes);
        self.foreign_nodes.include(child.foreign_nodes);
        self.imports.include(child.imports);
        self.local_count += child.local_count;
    }

    fn node_lane(&self, len: usize, import_bits: u8) -> NodeLane {
        let mut combined = self.local_nodes;
        combined.include(self.foreign_nodes);
        let shared = NodeLane {
            base: combined.min,
            foreign_base: None,
            bits: combined.bits(),
        };
        if self.local_nodes.present() && self.foreign_nodes.present() {
            // The decoded import already identifies which node base to use.
            let split = NodeLane {
                base: self.local_nodes.min,
                foreign_base: Some(self.foreign_nodes.min),
                bits: self.local_nodes.bits().max(self.foreign_nodes.bits()),
            };
            if split.records(len, import_bits) < shared.records(len, import_bits) {
                return split;
            }
        }
        shared
    }

    fn import_lane(&self) -> (u32, u8, bool) {
        if !self.imports.present() {
            return (0, 0, false);
        }
        if !self.local_nodes.present() {
            return (self.imports.min, self.imports.bits(), false);
        }
        if self.imports.min == 1 {
            return (0, delta_bits(self.imports.max), false);
        }
        // Code zero is local. Positive codes address the packed foreign span.
        (
            self.imports.min,
            delta_bits(self.imports.max - self.imports.min + 1),
            true,
        )
    }

    fn packing(&self, len: usize) -> BlockPacking {
        let (import_base, import_bits, separate_local) = self.import_lane();
        let nodes = self.node_lane(len, import_bits);
        let records = nodes.records(len, import_bits);
        let local_count = usize::from(self.local_count);
        if local_count != 0 && local_count < len {
            let ranked = RankedLanes {
                local_base: self.local_nodes.min,
                local_bits: self.local_nodes.bits(),
                foreign_base: self.foreign_nodes.min,
                foreign_bits: self.foreign_nodes.bits(),
                import_base: self.imports.min,
                import_bits: self.imports.bits(),
            };
            let payload_bits = local_count * usize::from(ranked.local_bits)
                + (len - local_count) * usize::from(ranked.foreign_bits + ranked.import_bits);
            let ranked_records = 2 + len.div_ceil(64) + payload_bits.div_ceil(64);
            if ranked_records < records {
                return BlockPacking {
                    lanes: BlockLanes::Ranked(ranked),
                    records: ranked_records,
                };
            }
        }
        BlockPacking {
            lanes: BlockLanes::Interleaved(InterleavedLanes {
                nodes,
                import_base,
                import_bits,
                separate_local,
            }),
            records,
        }
    }
}

struct BlockPacking {
    lanes: BlockLanes,
    records: usize,
}

impl BlockPacking {
    fn dense_payload_bits(&self, len: usize, local_count: u8) -> usize {
        match &self.lanes {
            BlockLanes::Interleaved(lanes) => {
                let descriptor = usize::from(lanes.nodes.foreign_base.is_some())
                    * usize::from(SPLIT_DESCRIPTOR_BITS);
                descriptor + len * usize::from(lanes.nodes.bits + lanes.import_bits)
            }
            BlockLanes::Ranked(lanes) => {
                let locals = usize::from(local_count);
                usize::from(RANKED_DESCRIPTOR_BITS)
                    + len
                    + locals * usize::from(lanes.local_bits)
                    + (len - locals) * usize::from(lanes.foreign_bits + lanes.import_bits)
            }
        }
    }
}

enum BlockLanes {
    Interleaved(InterleavedLanes),
    Ranked(RankedLanes),
}

struct InterleavedLanes {
    nodes: NodeLane,
    import_base: u32,
    import_bits: u8,
    separate_local: bool,
}

struct RankedLanes {
    local_base: u32,
    local_bits: u8,
    foreign_base: u32,
    foreign_bits: u8,
    import_base: u32,
    import_bits: u8,
}

fn delta_bits(delta: u32) -> u8 {
    (u32::BITS - delta.leading_zeros()) as u8
}

// The header gives the payload offset, ordinal bases and lane widths.
// A split node lane stores its foreign base and width in the first payload word.
// Ranked lanes add one or two import masks after the descriptor.
// Dense blocks use bit offsets relative to the end of the headers. Their
// descriptors and final masks take only the bits required by the block.
// A zero-width lane is reconstructed entirely from its base.
const BLOCK_OFFSET_BITS: u8 = 20;
const NODE_BASE_BITS: u8 = u16::BITS as u8;
const IMPORT_BASE_BITS: u8 = NODE_BASE_BITS + 1;
const WIDTH_BITS: u8 = 5;
const NODE_BASE_SHIFT: u8 = BLOCK_OFFSET_BITS;
const IMPORT_BASE_SHIFT: u8 = NODE_BASE_SHIFT + NODE_BASE_BITS;
const NODE_WIDTH_SHIFT: u8 = IMPORT_BASE_SHIFT + IMPORT_BASE_BITS;
const IMPORT_WIDTH_SHIFT: u8 = NODE_WIDTH_SHIFT + WIDTH_BITS;
const SEPARATE_LOCAL: u64 = 1 << (u64::BITS - 1);
const SPLIT_NODE_BITS: u8 = (1 << WIDTH_BITS) - 1;
const RANKED_NODE_TAG: u8 = SPLIT_NODE_BITS - 1;
const SPLIT_DESCRIPTOR_BITS: u8 = NODE_BASE_BITS + WIDTH_BITS;
const RANKED_DESCRIPTOR_BITS: u8 = NODE_BASE_BITS + 2 * WIDTH_BITS;
const _: () = assert!(IMPORT_WIDTH_SHIFT + WIDTH_BITS < u64::BITS as u8);
const _: () = assert!(NODE_BASE_BITS < RANKED_NODE_TAG);
const _: () = assert!(1usize << BLOCK_SHIFTS[BLOCK_SHIFTS.len() - 1] <= 2 * 64);
// A ranked block is selected only when it is smaller than its interleaved form.
const _: () = assert!(
    (EDGE_LIMIT * (NODE_BASE_BITS as usize + IMPORT_BASE_BITS as usize)).div_ceil(64)
        + 2 * EDGE_LIMIT.div_ceil(1 << BLOCK_SHIFTS[0])
        < 1 << BLOCK_OFFSET_BITS
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative)]
pub(super) enum EdgeWordLayout {
    Interleaved {
        node_bits: u8,
        import_bits: u8,
    },
    WidenedImports {
        node_bits: u8,
        import_bits: u8,
    },
    RegionalGroups {
        node_bits: u8,
        import_bits: u8,
        directory: RegionalDirectoryLayout,
    },
    IndexedImports {
        node_bits: u8,
        import_bits: u8,
        group_bits: u8,
    },
    Blocks {
        shift: u8,
        dense: bool,
    },
}

#[derive(Clone, Copy)]
pub(super) struct EdgePacking {
    layout: EdgeWordLayout,
    pub(super) records: usize,
    scan: usize,
    // The append forecast still holds the exact bounds of its open block.
    tail_bounds: Option<BlockBounds>,
}

impl EdgePacking {
    pub(super) fn work(self) -> usize {
        self.records + self.scan
    }
}

#[derive(Debug, Allocative)]
pub(super) struct PackedEdgeWords {
    pub(super) words: EdgeWords,
    len: u32,
    // Regional layouts can use a shorter lane for their prefix.
    narrow_prefix: u32,
    pub(super) layout: EdgeWordLayout,
    shared: bool,
}

#[derive(Debug, Allocative)]
pub(super) enum EdgeWords {
    Shared(Arc<[u64]>),
    Owned(Vec<u64>),
    Paged(Arc<[EdgePages]>),
}

impl EdgeWords {
    fn view(&self) -> WordView<'_> {
        match self {
            Self::Shared(words) => WordView::Flat(words),
            Self::Owned(words) => WordView::Flat(words),
            Self::Paged(pages) => WordView::Paged(&pages[0], 0),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.view().len()
    }

    #[cfg(test)]
    fn flat(&self) -> &[u64] {
        match self.view() {
            WordView::Flat(words) => words,
            _ => panic!("test expects flat edge words"),
        }
    }
}

#[derive(Clone, Copy)]
enum WordView<'a> {
    Flat(&'a [u64]),
    Paged(&'a EdgePages, usize),
}

impl<'a> WordView<'a> {
    fn len(self) -> usize {
        match self {
            Self::Flat(words) => words.len(),
            Self::Paged(pages, start) => pages.len() - start,
        }
    }

    fn tail(self, offset: usize) -> Self {
        match self {
            Self::Flat(words) => Self::Flat(&words[offset..]),
            Self::Paged(pages, start) => Self::Paged(pages, start + offset),
        }
    }

    fn word(self, index: usize) -> u64 {
        match self {
            Self::Flat(words) => words[index],
            Self::Paged(pages, start) => pages.word(start + index),
        }
    }

    fn lane(self, index: usize, bits: u8) -> u64 {
        self.bits(index * usize::from(bits), bits)
    }

    fn bits(self, offset: usize, bits: u8) -> u64 {
        if bits == 0 {
            return 0;
        }
        let word = offset / u64::BITS as usize;
        let shift = (offset % u64::BITS as usize) as u32;
        let mut value = self.word(word) >> shift;
        if shift + u32::from(bits) > u64::BITS {
            value |= self.word(word + 1) << (u64::BITS - shift);
        }
        value & (u64::MAX >> (u64::BITS - u32::from(bits)))
    }
}

/// Emits checked coordinates directly into a regional backing. Start the
/// import lane one bit below its domain bound and widen future writes if a
/// checked coordinate needs the top bit.
pub(super) struct RegionalEdgeWriter {
    len: usize,
    node_bits: u8,
    import_bits: u8,
    max_import_bits: u8,
    narrow_prefix: usize,
    group_imports: u64,
    groups: u16,
    saved_bits: usize,
    words: Vec<u64>,
    ordinals: EdgeBackingOrdinals,
}

const REGIONAL_EDGE_GROUP: usize = u64::BITS as usize;
const REGIONAL_GROUP_RECORDS: usize = 2;
const REGIONAL_BLOCK_ENTRY: u32 = 1 << 31;
const _: () = assert!(EDGE_LIMIT * (2 * u16::BITS as usize + 1) <= u32::MAX as usize);

// The high two bits store log2 of the number of keys per word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative)]
pub(super) struct RegionalDirectoryLayout(u16);

impl RegionalDirectoryLayout {
    const COUNT_BITS: u32 = u16::BITS - 2;
    const COUNT_MASK: u16 = (1 << Self::COUNT_BITS) - 1;

    fn select(groups: u16, group_bits: u8, saved_bits: usize) -> Self {
        let width = group_bits + 1 + ordinal_bits(saved_bits as u32);
        let shift = (u64::BITS / u32::from(width)).ilog2().min(3);
        Self(groups | (shift as u16) << Self::COUNT_BITS)
    }

    fn entries(self) -> usize {
        usize::from(self.0 & Self::COUNT_MASK)
    }

    fn shift(self) -> u16 {
        self.0 >> Self::COUNT_BITS
    }

    fn keys_per_word(self) -> usize {
        1 << self.shift()
    }

    fn words(self) -> usize {
        let entries = self.entries();
        entries + entries.div_ceil(self.keys_per_word())
    }

    fn write(self, words: &mut Vec<u64>, payload_words: usize, ordinal_bits: u8) {
        let entries = self.entries();
        let end = words.len();
        let start = end - entries * REGIONAL_GROUP_RECORDS;
        let keys_per_word = self.keys_per_word();
        if keys_per_word == 1 {
            words.copy_within(start..end, payload_words);
        } else {
            let key_bits = 64 / keys_per_word;
            let mut target = payload_words;
            for first in (0..entries).step_by(keys_per_word) {
                let len = (entries - first).min(keys_per_word);
                let source = start + first * REGIONAL_GROUP_RECORDS;
                let mut keys = 0;
                for lane in 0..len {
                    let old_key = words[source + lane * REGIONAL_GROUP_RECORDS];
                    let saved = old_key >> u32::BITS;
                    let ordinal = u64::from(old_key as u32 & !REGIONAL_BLOCK_ENTRY);
                    let is_block = u64::from(old_key as u32 & REGIONAL_BLOCK_ENTRY != 0);
                    let key = (saved << (ordinal_bits + 1)) | (is_block << ordinal_bits) | ordinal;
                    debug_assert!(key < 1 << key_bits);
                    keys |= key << (lane * key_bits);
                }
                // All keys in this packet have been read. Each detail
                // moves forward in order, ending before the next unread entry.
                words[target] = keys;
                for lane in 0..len {
                    words[target + 1 + lane] = words[source + 1 + lane * REGIONAL_GROUP_RECORDS];
                }
                target += 1 + len;
            }
            debug_assert_eq!(target, payload_words + self.words());
        }
        words.truncate(payload_words + self.words());
    }
}

const _: () = assert!(
    EDGE_LIMIT.div_ceil(REGIONAL_EDGE_GROUP) <= RegionalDirectoryLayout::COUNT_MASK as usize
);

fn regional_group_bits(edges: usize) -> u8 {
    ordinal_bits((edges.saturating_sub(1) / REGIONAL_EDGE_GROUP) as u32)
}

struct RegionalDirectory<'a> {
    words: WordView<'a>,
    layout: RegionalDirectoryLayout,
    ordinal_mask: u64,
    block_bit: u64,
    savings_shift: u8,
}

impl<'a> RegionalDirectory<'a> {
    fn new(words: WordView<'a>, layout: RegionalDirectoryLayout, group_bits: u8) -> Self {
        let (ordinal_mask, block_bit, savings_shift) = if layout.shift() == 0 {
            (
                u64::from(!REGIONAL_BLOCK_ENTRY),
                u64::from(REGIONAL_BLOCK_ENTRY),
                u32::BITS as u8,
            )
        } else {
            ((1 << group_bits) - 1, 1 << group_bits, group_bits + 1)
        };
        Self {
            words: words.tail(words.len() - layout.words()),
            layout,
            ordinal_mask,
            block_bit,
            savings_shift,
        }
    }

    fn position(&self, index: usize) -> (usize, usize) {
        let keys = self.layout.keys_per_word();
        (
            (index >> self.layout.shift()) * (keys + 1),
            index & (keys - 1),
        )
    }

    fn key(&self, index: usize) -> u64 {
        let (start, lane) = self.position(index);
        let bits = 64 >> self.layout.shift();
        (self.words.word(start) >> (lane * bits)) & (u64::MAX >> (64 - bits))
    }

    fn detail(&self, index: usize) -> u64 {
        let (start, lane) = self.position(index);
        self.words.word(start + 1 + lane)
    }

    fn ordinal(&self, key: u64) -> usize {
        (key & self.ordinal_mask) as usize
    }

    fn savings(&self, key: u64) -> usize {
        (key >> self.savings_shift) as usize
    }

    fn find(&self, group: usize) -> usize {
        let mut left = 0;
        let mut right = self.layout.entries();
        while left < right {
            let mid = left + (right - left) / 2;
            if self.ordinal(self.key(mid)) > group {
                left = mid + 1;
            } else {
                right = mid;
            }
        }
        left
    }
}

impl RegionalEdgeWriter {
    pub(super) fn new(node_count: usize, import_count: usize) -> Self {
        assert!(node_count <= NODE_LIMIT && import_count <= NODE_LIMIT);
        let max_import_bits = if import_count == 0 {
            0
        } else {
            ordinal_bits(import_count as u32)
        };
        Self {
            len: 0,
            node_bits: ordinal_bits(node_count.saturating_sub(1) as u32),
            import_bits: max_import_bits.saturating_sub(1),
            max_import_bits,
            narrow_prefix: 0,
            group_imports: 0,
            groups: 0,
            saved_bits: 0,
            words: Vec::new(),
            ordinals: EdgeBackingOrdinals::default(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn reserve_span(
        &mut self,
        additional: usize,
        charge: &mut (impl FnMut(usize, usize) -> Result<(), PublishedValueError> + ?Sized),
    ) -> Result<(), PublishedValueError> {
        let end = self.len + additional;
        if end > EDGE_LIMIT {
            return Err(PublishedValueError::Limit("region reference storage"));
        }
        let max_bits = self.node_bits + self.max_import_bits;
        let narrow = if self.import_bits < self.max_import_bits {
            self.len
        } else {
            self.narrow_prefix
        };
        // A promotion can happen at the next edge. The existing prefix
        // retains its narrower width even when the rest needs the top bit.
        let directory = usize::from(self.groups) * REGIONAL_GROUP_RECORDS;
        let needed =
            (end * usize::from(max_bits) - narrow - self.saved_bits).div_ceil(64) + directory;
        if needed > self.words.len() {
            let old_end = self.words.len();
            let capacity = needed
                .max(old_end * 2)
                .min(words_for_bits(EDGE_LIMIT, max_bits));
            charge(0, capacity * size_of::<u64>())?;
            self.words.reserve_exact(capacity - old_end);
            self.words.resize(capacity, 0);
            // Append directory entries from the far end. They move only on
            // buffer growth and never obstruct the current group's writes.
            let old_start = old_end - directory;
            let new_start = capacity - directory;
            self.words.copy_within(old_start..old_end, new_start);
            self.words[old_start..old_end.min(new_start)].fill(0);
        }
        Ok(())
    }

    pub(super) fn push(&mut self, edge: PublishedEdge) -> Result<(), PublishedValueError> {
        let (node, import) = edge.coordinates();
        if node >= 1 << self.node_bits || import >= 1 << self.max_import_bits {
            return Err(PublishedValueError::Invalid("region edge coordinates"));
        }
        if import >= 1 << self.import_bits {
            self.narrow_prefix = self.len;
            self.import_bits = self.max_import_bits;
        }
        let bits = self.node_bits + self.import_bits;
        let offset = self.payload_bits();
        let directory = usize::from(self.groups) * REGIONAL_GROUP_RECORDS;
        debug_assert!((offset + usize::from(bits)).div_ceil(64) <= self.words.len() - directory);
        let value = u64::from(node) | (u64::from(import) << self.node_bits);
        // Stage at most one group at the tail of the final payload.
        PackedEdgeWords::write_bits(&mut self.words, offset, bits, value);
        self.group_imports |= u64::from(import != 0) << (self.len % REGIONAL_EDGE_GROUP);
        let mut group = None;
        self.ordinals
            .observe_blocks(edge, self.len, |len, locals, packing| {
                if len == REGIONAL_EDGE_GROUP {
                    group = Some((locals, packing));
                }
            });
        self.len += 1;
        if let Some((locals, packing)) = group {
            self.close_group(REGIONAL_EDGE_GROUP, locals, packing);
        }
        Ok(())
    }

    fn payload_bits(&self) -> usize {
        self.len * usize::from(self.node_bits + self.import_bits)
            - self.narrow_prefix
            - self.saved_bits
    }

    fn close_group(&mut self, len: usize, locals: u8, block: BlockPacking) {
        let imports = std::mem::take(&mut self.group_imports);
        let start = self.len - len;
        // The one group that crosses a lane widening already has a split
        // width. Leave it in that form.
        if start < self.narrow_prefix && self.narrow_prefix < self.len {
            return;
        }
        let width = self.node_bits + self.import_bits;
        let raw_bits = len * usize::from(width);
        let omitted_imports = usize::from(locals) * usize::from(self.import_bits);
        let block_bits = block.dense_payload_bits(len, locals);
        let block_savings = raw_bits.saturating_sub(block_bits);
        let saved = omitted_imports.max(block_savings);
        // The mask and cumulative offset must pay for their two words and
        // still remove at least one full word from the retained backing.
        if saved < (REGIONAL_GROUP_RECORDS + 1) * u64::BITS as usize {
            return;
        }

        let old_end = self.payload_bits();
        let old_start = old_end - raw_bits;
        let (kind, detail) = if block_savings > omitted_imports {
            (
                REGIONAL_BLOCK_ENTRY,
                self.write_rebased_block(old_start, old_end, len, width, block.lanes),
            )
        } else {
            self.omit_local_imports(old_start, len, width, imports);
            (0, imports)
        };
        let offset = old_end - saved;
        let used = offset.div_ceil(64);
        self.clear_group_tail(offset, old_end);
        self.saved_bits += saved;
        self.groups += 1;
        let directory = usize::from(self.groups) * REGIONAL_GROUP_RECORDS;
        let entry = self.words.len() - directory;
        debug_assert!(entry >= used);
        let token = kind | (start / REGIONAL_EDGE_GROUP) as u32;
        self.words[entry] = ((self.saved_bits as u64) << u32::BITS) | u64::from(token);
        self.words[entry + 1] = detail;
    }

    fn omit_local_imports(&mut self, start: usize, len: usize, width: u8, imports: u64) {
        let mut offset = start;
        for index in 0..len {
            let import_bits = if imports & (1 << index) == 0 {
                0
            } else {
                self.import_bits
            };
            let lane_bits = self.node_bits + import_bits;
            let lane = PackedEdgeWords::read_bits(
                &self.words,
                start + index * usize::from(width),
                lane_bits,
            );
            // Compact forward. The write ends within the lane just read.
            PackedEdgeWords::replace_bits(&mut self.words, offset, lane_bits, lane);
            offset += usize::from(lane_bits);
        }
    }

    fn write_rebased_block(
        &mut self,
        start: usize,
        end: usize,
        len: usize,
        width: u8,
        lanes: BlockLanes,
    ) -> u64 {
        // The two bases and rank mask can change lane widths. Keep only
        // this already checked group in scratch while rewriting its tail.
        let mut edges = [PublishedEdge::Local(PublishedNodeId(0)); REGIONAL_EDGE_GROUP];
        for (index, edge) in edges[..len].iter_mut().enumerate() {
            let lane =
                PackedEdgeWords::read_bits(&self.words, start + index * usize::from(width), width);
            let node = PublishedNodeId((lane & ((1 << self.node_bits) - 1)) as u32);
            *edge = PublishedEdge::from_coordinates(node, (lane >> self.node_bits) as u32);
        }
        self.clear_group_tail(start, end);
        PackedEdgeWords::pack_block(
            &PublishedEdges::stored(&edges[..len]),
            &mut self.words,
            start,
            0,
            true,
            lanes,
        )
    }

    fn clear_group_tail(&mut self, start: usize, end: usize) {
        let first_word = start.div_ceil(64);
        if !start.is_multiple_of(64) {
            self.words[first_word - 1] &= (1u64 << (start % 64)) - 1;
        }
        self.words[first_word..end.div_ceil(64)].fill(0);
    }

    pub(super) fn finish(mut self) -> (PackedEdgeWords, EdgeBackingOrdinals) {
        let tail = self.len % REGIONAL_EDGE_GROUP;
        if tail != 0 {
            let (locals, packing) = self.ordinals.regional_tail(tail);
            self.close_group(tail, locals, packing);
        }
        let used = self.payload_bits().div_ceil(64);
        let layout = if self.groups != 0 {
            let group_bits = regional_group_bits(self.len);
            let directory =
                RegionalDirectoryLayout::select(self.groups, group_bits, self.saved_bits);
            directory.write(&mut self.words, used, group_bits);
            EdgeWordLayout::RegionalGroups {
                node_bits: self.node_bits,
                import_bits: self.import_bits,
                directory,
            }
        } else if self.narrow_prefix == 0 {
            self.words.truncate(used);
            EdgeWordLayout::Interleaved {
                node_bits: self.node_bits,
                import_bits: self.import_bits,
            }
        } else {
            self.words.truncate(used);
            EdgeWordLayout::WidenedImports {
                node_bits: self.node_bits,
                import_bits: self.import_bits,
            }
        };
        let packed = PackedEdgeWords {
            words: EdgeWords::Owned(self.words),
            len: self.len as u32,
            narrow_prefix: self.narrow_prefix as u32,
            layout,
            shared: false,
        };
        (packed, self.ordinals)
    }
}

impl PackedEdgeWords {
    pub(super) fn len(&self) -> usize {
        self.len as usize
    }

    pub(super) fn storage_bytes(records: usize) -> usize {
        records * size_of::<u64>() + 2 * size_of::<usize>()
    }

    pub(super) fn shared_backing(&self) -> Option<(usize, usize, usize)> {
        match &self.words {
            EdgeWords::Shared(words) if self.shared => Some((
                words.as_ptr() as usize,
                words.len(),
                Self::storage_bytes(words.len()),
            )),
            _ => None,
        }
    }

    pub(super) fn pages(&self) -> Option<&Arc<[EdgePages]>> {
        match &self.words {
            EdgeWords::Paged(pages) => Some(pages),
            _ => None,
        }
    }

    pub(super) fn has_shared_backing(&self) -> bool {
        self.shared || self.pages().is_some()
    }

    pub(super) fn can_share_pages(&self) -> bool {
        EdgePages::eligible(self.words.len())
            && matches!(self.words, EdgeWords::Owned(_) | EdgeWords::Shared(_))
    }

    pub(super) fn share_backing(
        &self,
        storage: &PackedEdgeStorage,
        allow_pages: bool,
        work: &EdgeSharingWork,
    ) -> Option<Self> {
        let WordView::Flat(words) = self.words.view() else {
            return None;
        };
        if words.is_empty() {
            return None;
        }
        work.pay(words.len())?;
        let hash = fxhash::hash64(words);
        let backing = allow_pages
            .then(|| storage.share_pages(hash, words, work))
            .flatten()
            .or_else(|| {
                let EdgeWords::Shared(flat) = &self.words else {
                    return None;
                };
                work.pay(1)?;
                storage
                    .words
                    .share(
                        hash,
                        Self::storage_bytes(words.len()),
                        |prior| work.equal(prior, words),
                        || flat.clone(),
                    )
                    .map(EdgeWords::Shared)
            })?;
        Some(Self {
            words: backing,
            len: self.len,
            narrow_prefix: self.narrow_prefix,
            layout: self.layout,
            shared: true,
        })
    }

    pub(super) fn records(&self) -> usize {
        self.pages()
            .map_or_else(|| self.words.len(), |pages| pages[0].records())
    }

    pub(super) fn relocated_bytes(&self) -> usize {
        match &self.words {
            EdgeWords::Owned(words) => words.capacity() * size_of::<u64>(),
            EdgeWords::Shared(words) => Self::storage_bytes(words.len()),
            EdgeWords::Paged(pages) => pages[0].bytes(),
        }
    }

    pub(super) fn pack_checked(edges: EdgeView<'_>, packing: EdgePacking) -> Self {
        let len = edges.len();
        let layout = packing.layout;
        if let EdgeView::Packed(prior) = edges
            && prior.layout == layout
        {
            assert_eq!(prior.words.len(), packing.records);
            return Self {
                words: EdgeWords::Shared(match prior.words.view() {
                    WordView::Flat(words) => Arc::from(words),
                    view => (0..view.len()).map(|index| view.word(index)).collect(),
                }),
                len: prior.len,
                narrow_prefix: prior.narrow_prefix,
                layout,
                shared: false,
            };
        }
        // RepeatN has an exact length, allowing Arc to allocate the slice directly.
        let mut storage: Arc<[u64]> = std::iter::repeat_n(0, packing.records).collect();
        let mut words = Arc::get_mut(&mut storage).expect("newly allocated edge words");
        match layout {
            EdgeWordLayout::Interleaved {
                node_bits,
                import_bits,
            } => {
                let bits = node_bits + import_bits;
                for (index, edge) in edges.span(0..len).iter().enumerate() {
                    let value = match edge {
                        PublishedEdge::Local(node) => u64::from(node.0),
                        PublishedEdge::Imported { arena, node } => {
                            // Zero denotes a local edge in the import lane.
                            u64::from(node.0) | (u64::from(arena.0 + 1) << node_bits)
                        }
                    };
                    Self::write_lane(&mut words, index, bits, value);
                }
            }
            EdgeWordLayout::WidenedImports { .. } | EdgeWordLayout::RegionalGroups { .. } => {
                unreachable!("an ordinal forecast uses a uniform or blocked layout")
            }
            EdgeWordLayout::IndexedImports {
                node_bits,
                import_bits,
                group_bits,
            } => {
                let group_len = usize::from(group_bits);
                let (nodes, tail) = words.split_at_mut(words_for_bits(len, node_bits));
                let (groups, imports) = tail.split_at_mut(len.div_ceil(group_len));
                let mut next_import = 0;
                for (group, start) in (0..len).step_by(group_len).enumerate() {
                    let chunk = edges.span(start..(start + group_len).min(len));
                    let mut mask = 0u64;
                    let first_import = next_import;
                    for (lane, edge) in chunk.iter().enumerate() {
                        let node = match edge {
                            PublishedEdge::Local(node) => node,
                            PublishedEdge::Imported { arena, node } => {
                                mask |= 1 << lane;
                                Self::write_lane(
                                    imports,
                                    next_import,
                                    import_bits,
                                    u64::from(arena.0),
                                );
                                next_import += 1;
                                node
                            }
                        };
                        Self::write_lane(
                            nodes,
                            group * group_len + lane,
                            node_bits,
                            u64::from(node.0),
                        );
                    }
                    groups[group] = if mask == 0 {
                        0
                    } else {
                        ((first_import as u64) << group_bits) | mask
                    };
                }
                debug_assert_eq!(words_for_bits(next_import, import_bits), imports.len());
            }
            EdgeWordLayout::Blocks { shift, dense } => {
                let block_len = 1 << shift;
                let header_count = len.div_ceil(block_len);
                let (headers, payload) = words.split_at_mut(header_count);
                let mut bit_offset = 0;
                for (index, start) in (0..len).step_by(block_len).enumerate() {
                    let chunk = edges.span(start..(start + block_len).min(len));
                    let bounds = packing
                        .tail_bounds
                        .filter(|_| chunk.len() < block_len)
                        .unwrap_or_else(|| {
                            let mut bounds = BlockBounds::default();
                            for edge in chunk.iter() {
                                let (node, import) = edge.coordinates();
                                bounds.observe(node, import);
                            }
                            bounds
                        });
                    let plan = bounds.packing(chunk.len());
                    let (header_offset, payload_bits) = if dense {
                        (
                            bit_offset,
                            plan.dense_payload_bits(chunk.len(), bounds.local_count),
                        )
                    } else {
                        (header_count + bit_offset / 64, (plan.records - 1) * 64)
                    };
                    headers[index] = Self::pack_block(
                        &chunk,
                        payload,
                        bit_offset,
                        header_offset,
                        dense,
                        plan.lanes,
                    );
                    bit_offset += payload_bits;
                }
                debug_assert_eq!(bit_offset.div_ceil(64), payload.len());
            }
        }
        Self {
            words: EdgeWords::Shared(storage),
            len: len as u32,
            narrow_prefix: 0,
            layout,
            shared: false,
        }
    }

    fn pack_block(
        edges: &PublishedEdges<'_>,
        payload: &mut [u64],
        bit_offset: usize,
        header_offset: usize,
        dense: bool,
        lanes: BlockLanes,
    ) -> u64 {
        match lanes {
            BlockLanes::Interleaved(lanes) => Self::pack_interleaved_block(
                edges,
                payload,
                bit_offset,
                header_offset,
                dense,
                lanes,
            ),
            BlockLanes::Ranked(lanes) => {
                Self::pack_ranked_block(edges, payload, bit_offset, header_offset, dense, lanes)
            }
        }
    }

    fn block_header(
        offset: usize,
        local_base: u32,
        import_base: u32,
        node_tag: u8,
        import_bits: u8,
    ) -> u64 {
        offset as u64
            | (u64::from(local_base) << NODE_BASE_SHIFT)
            | (u64::from(import_base) << IMPORT_BASE_SHIFT)
            | (u64::from(node_tag) << NODE_WIDTH_SHIFT)
            | (u64::from(import_bits) << IMPORT_WIDTH_SHIFT)
    }

    fn pack_interleaved_block(
        edges: &PublishedEdges<'_>,
        payload: &mut [u64],
        mut bit: usize,
        header_offset: usize,
        dense: bool,
        lanes: InterleavedLanes,
    ) -> u64 {
        let InterleavedLanes {
            nodes,
            import_base,
            import_bits,
            separate_local,
        } = lanes;
        let mut node_tag = nodes.bits;
        if let Some(base) = nodes.foreign_base {
            let width = if dense { SPLIT_DESCRIPTOR_BITS } else { 64 };
            let descriptor = u64::from(base) | (u64::from(nodes.bits) << NODE_BASE_BITS);
            Self::write_bits(payload, bit, width, descriptor);
            bit += usize::from(width);
            node_tag = SPLIT_NODE_BITS;
        }
        let width = nodes.bits + import_bits;
        if width != 0 {
            for edge in edges.iter() {
                let (node, import) = edge.coordinates();
                let base = if import == 0 {
                    nodes.base
                } else {
                    nodes.foreign_base.unwrap_or(nodes.base)
                };
                let import = if separate_local && import == 0 {
                    0
                } else {
                    import - import_base + u32::from(separate_local)
                };
                let bits = u64::from(node - base) | (u64::from(import) << nodes.bits);
                Self::write_bits(payload, bit, width, bits);
                bit += usize::from(width);
            }
        }
        Self::block_header(
            header_offset,
            nodes.base,
            import_base,
            node_tag,
            import_bits,
        ) | (if separate_local { SEPARATE_LOCAL } else { 0 })
    }

    fn pack_ranked_block(
        edges: &PublishedEdges<'_>,
        payload: &mut [u64],
        bit_offset: usize,
        header_offset: usize,
        dense: bool,
        lanes: RankedLanes,
    ) -> u64 {
        let (descriptor_width, mask_bits) = if dense {
            (RANKED_DESCRIPTOR_BITS, edges.len())
        } else {
            (64, edges.len().next_multiple_of(64))
        };
        let mut descriptor = u64::from(lanes.foreign_base)
            | (u64::from(lanes.local_bits) << NODE_BASE_BITS)
            | (u64::from(lanes.foreign_bits) << SPLIT_DESCRIPTOR_BITS);
        if !dense {
            descriptor |= ((mask_bits / 64 - 1) as u64) << RANKED_DESCRIPTOR_BITS;
        }
        Self::write_bits(payload, bit_offset, descriptor_width, descriptor);
        let mask_offset = bit_offset + usize::from(descriptor_width);
        let mut bit = mask_offset + mask_bits;
        for (index, edge) in edges.iter().enumerate() {
            let (node, import) = edge.coordinates();
            let (width, value) = if import == 0 {
                (lanes.local_bits, u64::from(node - lanes.local_base))
            } else {
                Self::write_bits(payload, mask_offset + index, 1, 1);
                (
                    lanes.foreign_bits + lanes.import_bits,
                    u64::from(node - lanes.foreign_base)
                        | (u64::from(import - lanes.import_base) << lanes.foreign_bits),
                )
            };
            if width != 0 {
                Self::write_bits(payload, bit, width, value);
                bit += usize::from(width);
            }
        }
        Self::block_header(
            header_offset,
            lanes.local_base,
            lanes.import_base,
            RANKED_NODE_TAG,
            lanes.import_bits,
        )
    }

    fn write_lane(words: &mut [u64], index: usize, bits: u8, value: u64) {
        Self::write_bits(words, index * usize::from(bits), bits, value);
    }

    pub(super) fn write_bits(words: &mut [u64], offset: usize, bits: u8, value: u64) {
        let word = offset / u64::BITS as usize;
        let shift = (offset % u64::BITS as usize) as u32;
        words[word] |= value << shift;
        if shift + u32::from(bits) > u64::BITS {
            words[word + 1] |= value >> (u64::BITS - shift);
        }
    }

    fn replace_bits(words: &mut [u64], offset: usize, bits: u8, value: u64) {
        let word = offset / 64;
        let shift = offset % 64;
        let mask = (1u64 << bits) - 1;
        words[word] = (words[word] & !(mask << shift)) | (value << shift);
        if shift + usize::from(bits) > 64 {
            words[word + 1] = (words[word + 1] & !(mask >> (64 - shift))) | (value >> (64 - shift));
        }
    }

    pub(super) fn read_lane(words: &[u64], index: usize, bits: u8) -> u64 {
        Self::read_bits(words, index * usize::from(bits), bits)
    }

    pub(super) fn read_bits(words: &[u64], offset: usize, bits: u8) -> u64 {
        WordView::Flat(words).bits(offset, bits)
    }

    fn get_ranked_block(
        payload: WordView<'_>,
        index: usize,
        bit_offset: usize,
        dense_len: Option<usize>,
        local_base: u64,
        import_base: u64,
        import_bits: u8,
    ) -> PublishedEdge {
        let descriptor_width = if dense_len.is_some() {
            RANKED_DESCRIPTOR_BITS
        } else {
            64
        };
        let descriptor = payload.bits(bit_offset, descriptor_width);
        let foreign_base = descriptor & ((1 << NODE_BASE_BITS) - 1);
        let local_bits = ((descriptor >> NODE_BASE_BITS) & ((1 << WIDTH_BITS) - 1)) as u8;
        let foreign_bits = ((descriptor >> SPLIT_DESCRIPTOR_BITS) & ((1 << WIDTH_BITS) - 1)) as u8;
        let mask_bits = dense_len
            .unwrap_or_else(|| (1 + ((descriptor >> RANKED_DESCRIPTOR_BITS) & 1) as usize) * 64);
        let mask_offset = bit_offset + usize::from(descriptor_width);
        let mask_start = index / 64 * 64;
        let flag = 1 << (index % 64);
        let mask = payload.bits(
            mask_offset + mask_start,
            (mask_bits - mask_start).min(64) as u8,
        );
        let prior = if mask_start == 0 {
            0
        } else {
            payload.bits(mask_offset, 64).count_ones()
        };
        let foreign_width = foreign_bits + import_bits;
        // The payload follows edge order. Rank gives the bit offset without a scan.
        let prior_foreign = (prior + (mask & (flag - 1)).count_ones()) as usize;
        let bit = mask_offset
            + mask_bits
            + (index - prior_foreign) * usize::from(local_bits)
            + prior_foreign * usize::from(foreign_width);
        let (base, import, node_bits, width) = if mask & flag == 0 {
            (local_base, 0, local_bits, local_bits)
        } else {
            (foreign_base, import_base, foreign_bits, foreign_width)
        };
        let lane = payload.bits(bit, width);
        let node = PublishedNodeId((base + (lane & ((1 << node_bits) - 1))) as u32);
        PublishedEdge::from_coordinates(node, (import + (lane >> node_bits)) as u32)
    }

    fn interleaved_at(&self, offset: usize, node_bits: u8, width: u8) -> PublishedEdge {
        let lane = self.words.view().bits(offset, width);
        let node = PublishedNodeId((lane & ((1 << node_bits) - 1)) as u32);
        PublishedEdge::from_coordinates(node, (lane >> node_bits) as u32)
    }

    fn regional_group_at(
        &self,
        index: usize,
        node_bits: u8,
        import_bits: u8,
        layout: RegionalDirectoryLayout,
    ) -> PublishedEdge {
        let prefix = self.narrow_prefix as usize;
        let width = node_bits + import_bits;
        let raw_offset = index * usize::from(width) - index.min(prefix);
        let raw_width = width - u8::from(index < prefix);
        let group = index / REGIONAL_EDGE_GROUP;
        // Appending entries from the far end orders them by decreasing group.
        let view = self.words.view();
        let directory = RegionalDirectory::new(view, layout, regional_group_bits(self.len()));
        let entry = directory.find(group);
        if entry < layout.entries() {
            let key = directory.key(entry);
            let saved = directory.savings(key);
            if directory.ordinal(key) == group {
                let detail = directory.detail(entry);
                let group_start = group * REGIONAL_EDGE_GROUP;
                let lane = index - group_start;
                let preceding = if entry + 1 < layout.entries() {
                    directory.savings(directory.key(entry + 1))
                } else {
                    0
                };
                if key & directory.block_bit != 0 {
                    let lanes = (self.len() - group_start).min(REGIONAL_EDGE_GROUP);
                    let offset =
                        group_start * usize::from(width) - group_start.min(prefix) - preceding;
                    return Self::block_at(view, detail, lane, offset, Some(lanes));
                }
                let flag = 1 << lane;
                let preceding_locals = lane - (detail & (flag - 1)).count_ones() as usize;
                let offset =
                    raw_offset - preceding - preceding_locals * usize::from(raw_width - node_bits);
                let width = if detail & flag == 0 {
                    node_bits
                } else {
                    raw_width
                };
                return self.interleaved_at(offset, node_bits, width);
            }
            return self.interleaved_at(raw_offset - saved, node_bits, raw_width);
        }
        self.interleaved_at(raw_offset, node_bits, raw_width)
    }

    fn get(&self, index: usize) -> PublishedEdge {
        match self.layout {
            EdgeWordLayout::Interleaved {
                node_bits,
                import_bits,
            } => {
                let width = node_bits + import_bits;
                self.interleaved_at(index * usize::from(width), node_bits, width)
            }
            EdgeWordLayout::WidenedImports {
                node_bits,
                import_bits,
            } => {
                let prefix = self.narrow_prefix as usize;
                let width = node_bits + import_bits;
                let offset = index * usize::from(width) - index.min(prefix);
                self.interleaved_at(offset, node_bits, width - u8::from(index < prefix))
            }
            EdgeWordLayout::RegionalGroups {
                node_bits,
                import_bits,
                directory,
            } => self.regional_group_at(index, node_bits, import_bits, directory),
            EdgeWordLayout::IndexedImports {
                node_bits,
                import_bits,
                group_bits,
            } => {
                let group_len = usize::from(group_bits);
                let view = self.words.view();
                let node = PublishedNodeId(view.lane(index, node_bits) as u32);
                let group_start = words_for_bits(self.len(), node_bits);
                let group = view.word(group_start + index / group_len);
                let bit = 1u64 << (index % group_len);
                if group & bit == 0 {
                    return PublishedEdge::Local(node);
                }
                let first_import = (group >> group_bits) as usize;
                let rank = (group & (bit - 1)).count_ones() as usize;
                let imports = view.tail(group_start + self.len().div_ceil(group_len));
                PublishedEdge::Imported {
                    arena: PublishedImportId(imports.lane(first_import + rank, import_bits) as u32),
                    node,
                }
            }
            EdgeWordLayout::Blocks { shift, dense } => {
                let view = self.words.view();
                let header = view.word(index >> shift);
                let header_offset = (header & ((1 << BLOCK_OFFSET_BITS) - 1)) as usize;
                let block_len = 1usize << shift;
                let lane_index = index & (block_len - 1);
                let (payload, bit_offset, dense_len) = if dense {
                    let headers = self.len().div_ceil(block_len);
                    let len = (self.len() - (index - lane_index)).min(block_len);
                    (view.tail(headers), header_offset, Some(len))
                } else {
                    (view, header_offset * 64, None)
                };
                Self::block_at(payload, header, lane_index, bit_offset, dense_len)
            }
        }
    }

    fn block_at(
        payload: WordView<'_>,
        header: u64,
        lane_index: usize,
        bit_offset: usize,
        dense_len: Option<usize>,
    ) -> PublishedEdge {
        let field = |shift, bits| (header >> shift) & ((1u64 << bits) - 1);
        let local_base = field(NODE_BASE_SHIFT, NODE_BASE_BITS);
        let base_import = field(IMPORT_BASE_SHIFT, IMPORT_BASE_BITS);
        let node_tag = field(NODE_WIDTH_SHIFT, WIDTH_BITS) as u8;
        let import_bits = field(IMPORT_WIDTH_SHIFT, WIDTH_BITS) as u8;
        if node_tag == RANKED_NODE_TAG {
            return Self::get_ranked_block(
                payload,
                lane_index,
                bit_offset,
                dense_len,
                local_base,
                base_import,
                import_bits,
            );
        }
        let (foreign_base, node_bits, bit_offset) = if node_tag == SPLIT_NODE_BITS {
            let width = if dense_len.is_some() {
                SPLIT_DESCRIPTOR_BITS
            } else {
                64
            };
            let split = payload.bits(bit_offset, width);
            (
                split & ((1 << NODE_BASE_BITS) - 1),
                (split >> NODE_BASE_BITS) as u8,
                bit_offset + usize::from(width),
            )
        } else {
            (local_base, node_tag, bit_offset)
        };
        let width = node_bits + import_bits;
        let lane = payload.bits(bit_offset + lane_index * usize::from(width), width);
        let code = lane >> node_bits;
        let separate_local = header & SEPARATE_LOCAL != 0;
        let import = if separate_local && code == 0 {
            0
        } else {
            (base_import + code - u64::from(separate_local)) as u32
        };
        let base = if import == 0 {
            local_base
        } else {
            foreign_base
        };
        let node = PublishedNodeId((base + (lane & ((1 << node_bits) - 1))) as u32);
        PublishedEdge::from_coordinates(node, import)
    }
}

/// Workspace-local reuse of packed words. An arena keeps its own layout and
/// coordinate space even when the numerical payload is shared.
#[derive(Debug)]
pub struct PackedEdgeStorage {
    words: SharedSlices<u64>,
    pages: SharedSlices<u64>,
    directories: SharedSlices<EdgePages>,
    pub(super) literals: SharedSlices<PublishedNode>,
}

impl Default for PackedEdgeStorage {
    fn default() -> Self {
        // Include retained hash storage and words pinned by dead weak entries.
        Self {
            words: SharedSlices::new(1024 * 1024),
            pages: SharedSlices::with_cold_retirement(256 * 1024),
            directories: SharedSlices::with_cold_retirement(256 * 1024),
            literals: SharedSlices::with_cold_retirement(512 * 1024),
        }
    }
}

impl PackedEdgeStorage {
    fn share_pages(&self, hash: u64, words: &[u64], work: &EdgeSharingWork) -> Option<EdgeWords> {
        work.pay(1)?;
        if let Some(flat) = self.words.find(hash, |prior| work.equal(prior, words)) {
            return Some(EdgeWords::Shared(flat));
        }
        let equal = |prior: &[EdgePages]| prior[0].matches(words, work);
        work.pay(1)?;
        if let Some(pages) = self.directories.find(hash, equal) {
            return Some(EdgeWords::Paged(pages));
        }
        let pages = EdgePages::pack(words, &self.pages, work)?;
        work.pay(1)?;
        self.directories
            .share(hash, pages.directory_bytes(), equal, || Arc::from([pages]))
            .map(EdgeWords::Paged)
    }
}

#[test]
fn inline_ranges_keep_high_imports_and_use_all_short_count_tags() {
    let local = PublishedEdge::Local(PublishedNodeId(19));
    let imported = PublishedEdge::Imported {
        arena: PublishedImportId(4),
        node: PublishedNodeId(7),
    };
    let highest = PublishedEdge::Imported {
        arena: PublishedImportId::new(NODE_LIMIT - 1).unwrap(),
        node: PublishedNodeId::new(NODE_LIMIT - 1).unwrap(),
    };
    for edges in [
        &[highest][..],
        &[local, imported, local, imported, local, imported][..],
        &[PublishedEdge::Local(PublishedNodeId(1)); 8][..],
    ] {
        let range = PublishedEdgeRange::pack_inline(edges).unwrap();
        assert_eq!(range.inline_len(), edges.len());
        assert!(range.bounds().is_none());
        let decoded = range.inline().unwrap();
        assert!(decoded.iter().eq(edges.iter().copied()));
        assert_eq!(decoded.get(edges.len()), None);
    }
    assert!(PublishedEdgeRange::pack_inline(&[highest, local]).is_none());
}

#[test]
fn whole_word_matches_pay_one_hash_and_one_exact_comparison() {
    let storage = PackedEdgeStorage::default();
    let candidate = || PackedEdgeWords {
        words: EdgeWords::Shared((0..32).collect::<Arc<[u64]>>()),
        len: 256,
        narrow_prefix: 0,
        layout: EdgeWordLayout::Interleaved {
            node_bits: 8,
            import_bits: 0,
        },
        shared: false,
    };
    let insert = EdgeSharingWork::new(33);
    let first = candidate().share_backing(&storage, false, &insert).unwrap();
    assert_eq!(insert.remaining(), 0);
    let too_short = EdgeSharingWork::new(64);
    assert!(
        candidate()
            .share_backing(&storage, true, &too_short)
            .is_none()
    );
    let exact = EdgeSharingWork::new(65);
    let second = candidate().share_backing(&storage, true, &exact).unwrap();
    assert_eq!(exact.remaining(), 0);
    assert_eq!(second.shared_backing(), first.shared_backing());
}

#[test]
fn inline_stride_keeps_the_full_import_ordinal_and_reverse_order() {
    let arena = PublishedImportId::new(NODE_LIMIT - 1).unwrap();
    let descending =
        [u16::MAX, u16::MAX - 64, u16::MAX - 128].map(|node| PublishedEdge::Imported {
            arena,
            node: PublishedNodeId(u32::from(node)),
        });
    let range = PublishedEdgeRange::pack_inline(&descending).unwrap();
    let edges = range.inline().unwrap();
    assert!(edges.iter().rev().eq(descending.into_iter().rev()));
    assert_eq!(edges.get(descending.len()), None);
}

#[test]
fn same_arena_lanes_keep_absolute_and_relative_nodes_in_input_order() {
    let arena = PublishedImportId::new(NODE_LIMIT - 1).unwrap();
    let foreign = |node| PublishedEdge::Imported {
        arena,
        node: PublishedNodeId(node),
    };
    for nodes in [[101, 7, 101, 100], [65534, 65530, 65529, 65535]] {
        let edges = nodes.map(foreign);
        let range = PublishedEdgeRange::pack_inline(&edges).unwrap();
        assert_eq!(range.inline_len(), edges.len());
        let view = range.inline().unwrap();
        assert!(view.iter().eq(edges));
        assert!(view.iter().rev().eq(edges.into_iter().rev()));
        assert_eq!(view.get(edges.len()), None);
    }
    assert!(PublishedEdgeRange::pack_inline(&[0, 32768, 65535].map(foreign)).is_none());
}

#[test]
fn regional_import_groups_keep_order_across_growth_widening_and_raw_groups() {
    let widening = 2 * REGIONAL_EDGE_GROUP + 17;
    let len = 6 * REGIONAL_EDGE_GROUP + 41;
    let edges = (0..len)
        .map(|index| {
            let node = PublishedNodeId(((index * 137) % 4096) as u32);
            let local = match index / REGIONAL_EDGE_GROUP {
                0 | 5 | 6 => true,
                3 => index % 4 != 0,
                _ => false,
            };
            if local {
                PublishedEdge::Local(node)
            } else {
                PublishedEdge::Imported {
                    arena: PublishedImportId(if index < widening { 254 } else { 255 }),
                    node,
                }
            }
        })
        .collect::<Vec<_>>();
    let mut writer = RegionalEdgeWriter::new(4096, 300);
    let mut growths = 0;
    for span in edges.chunks(23) {
        writer
            .reserve_span(span.len(), &mut |visits, _| {
                assert_eq!(visits, 0);
                growths += 1;
                Ok(())
            })
            .unwrap();
        for &edge in span {
            writer.push(edge).unwrap();
        }
    }
    let (packed, _) = writer.finish();
    let saved = 64 * 8 + (48 + 64 + 41) * 9;
    assert!(growths > 1);
    assert!(matches!(
        packed.layout,
        EdgeWordLayout::RegionalGroups { directory, .. } if directory.entries() == 6
    ));
    assert!(
        packed.words.len()
            <= (len * 21 - widening - saved).div_ceil(64) + 4 * REGIONAL_GROUP_RECORDS
    );
    let range = EdgeView::Packed(&packed).span(0..len);
    assert!(range.iter().eq(edges.iter().copied()));
    assert!(range.iter().rev().eq(edges.iter().rev().copied()));
}

#[test]
fn regional_blocks_reuse_the_checked_bounds_for_full_and_partial_groups() {
    let len = REGIONAL_EDGE_GROUP + 33;
    let edges = (0..len)
        .map(|index| PublishedEdge::Imported {
            arena: PublishedImportId(254),
            node: PublishedNodeId(4000 + (index % 7) as u32),
        })
        .collect::<Vec<_>>();
    let mut writer = RegionalEdgeWriter::new(4096, 300);
    for span in edges.chunks(15) {
        writer.reserve_span(span.len(), &mut |_, _| Ok(())).unwrap();
        for &edge in span {
            writer.push(edge).unwrap();
        }
    }
    let (packed, _) = writer.finish();
    assert!(matches!(
        packed.layout,
        EdgeWordLayout::RegionalGroups { directory, .. } if directory.entries() == 2
    ));
    assert_eq!(packed.words.len(), (len * 3).div_ceil(64) + 3);
    let span = EdgeView::Packed(&packed).span(0..len);
    assert!(span.iter().eq(edges.iter().copied()));
    assert!(span.iter().rev().eq(edges.iter().rev().copied()));
}

#[test]
fn regional_directory_keeps_odd_keys_and_wide_offsets_with_their_details() {
    let groups = 5;
    for (group_bits, step, keys_per_word) in [(3, 192, 4), (4, 512, 2), (13, 1 << 19, 1)] {
        let mut words = vec![123, 456];
        for group in (0..u32::from(groups)).rev() {
            let kind = if group % 2 == 0 {
                REGIONAL_BLOCK_ENTRY
            } else {
                0
            };
            let saved = u64::from(group + 1) * step as u64;
            words.push((saved << u32::BITS) | u64::from(group | kind));
            words.push(u64::MAX - u64::from(group));
        }
        let layout =
            RegionalDirectoryLayout::select(groups, group_bits, usize::from(groups) * step);
        assert_eq!(layout.keys_per_word(), keys_per_word);
        layout.write(&mut words, 2, group_bits);
        assert_eq!(words[..2], [123, 456]);
        assert_eq!(
            words.len(),
            2 + usize::from(groups) + usize::from(groups).div_ceil(keys_per_word)
        );
        let directory = RegionalDirectory::new(WordView::Flat(&words), layout, group_bits);
        for group in 0..usize::from(groups) {
            let entry = directory.find(group);
            assert_eq!(entry, usize::from(groups) - group - 1);
            let key = directory.key(entry);
            assert_eq!(directory.ordinal(key), group);
            assert_eq!(directory.savings(key), (group + 1) * step);
            assert_eq!(key & directory.block_bit != 0, group % 2 == 0);
            assert_eq!(directory.detail(entry), u64::MAX - group as u64);
        }
    }
}

#[test]
fn regional_import_lane_preserves_the_narrow_prefix_across_reserves() {
    let len = 193usize;
    let narrow = PublishedImportId(254);
    let wide = PublishedImportId(255);
    for narrow_prefix in [0, 35, len] {
        let edges = (0..len)
            .map(|index| {
                let node = PublishedNodeId((3 * index) as u32);
                if index % 5 == 4 {
                    PublishedEdge::Local(node)
                } else {
                    let arena = if index < narrow_prefix { narrow } else { wide };
                    PublishedEdge::Imported { arena, node }
                }
            })
            .collect::<Vec<_>>();
        let mut writer = RegionalEdgeWriter::new(4096, 300);
        for span in edges.chunks(19) {
            writer.reserve_span(span.len(), &mut |_, _| Ok(())).unwrap();
            for &edge in span {
                writer.push(edge).unwrap();
            }
        }
        let (packed, _) = writer.finish();
        assert_eq!(
            packed.narrow_prefix as usize,
            if narrow_prefix == len {
                0
            } else {
                narrow_prefix
            }
        );
        assert!(packed.words.len() <= (len * 21 - narrow_prefix).div_ceil(64));
        let range = EdgeView::Packed(&packed).span(0..len);
        assert!(range.iter().eq(edges.iter().copied()));
        assert!(range.iter().rev().eq(edges.iter().rev().copied()));
    }
}

#[test]
fn regional_words_keep_the_full_ids_and_repack_to_identical_canonical_words() {
    let edges = (0..137)
        .map(|index| {
            let node = PublishedNodeId((index * 13 % 147 + 65000) as u32);
            if index % 3 == 0 {
                PublishedEdge::Local(node)
            } else {
                PublishedEdge::Imported {
                    arena: PublishedImportId((NODE_LIMIT - 1 - index % 30) as u32),
                    node,
                }
            }
        })
        .collect::<Vec<_>>();
    let mut writer = RegionalEdgeWriter::new(NODE_LIMIT, NODE_LIMIT);
    let mut bytes = 0;
    let mut charge = |visits, allocation| {
        assert_eq!(visits, 0);
        bytes += allocation;
        Ok(())
    };
    for span in edges.chunks(23) {
        writer.reserve_span(span.len(), &mut charge).unwrap();
        for &edge in span {
            writer.push(edge).unwrap();
        }
    }
    let (packed, ordinals) = writer.finish();
    let view = EdgeView::Packed(&packed);
    assert_eq!(view.len(), edges.len());
    assert!(view.records() < view.len());
    assert!(view.span(0..edges.len()).iter().eq(edges.iter().copied()));
    assert!(bytes >= packed.relocated_bytes());
    for budget in [0, NODE_LIMIT] {
        let packing = ordinals.packing(edges.len(), budget);
        let expected = PackedEdgeWords::pack_checked(EdgeView::Stored(&edges), packing);
        let canonical = PackedEdgeWords::pack_checked(view, packing);
        assert_eq!(expected.layout, canonical.layout);
        assert_eq!(expected.words.flat(), canonical.words.flat());
    }
}

#[test]
fn packed_lanes_preserve_the_full_ids_and_import_rank_across_groups() {
    let node = PublishedNodeId::new(NODE_LIMIT - 1).unwrap();
    let local = PublishedEdge::Local(node);
    let mut edges = [local; 178];
    for (index, arena) in [(0, 0), (60, 1), (61, 2), (62, 3), (74, NODE_LIMIT - 1)] {
        edges[index] = PublishedEdge::Imported {
            arena: PublishedImportId::new(arena).unwrap(),
            node,
        };
    }
    let mut ordinals = EdgeOrdinals::default();
    for edge in edges {
        ordinals.observe(edge);
    }
    let packing = ordinals.packing(edges.len());
    assert!(matches!(
        packing.layout,
        EdgeWordLayout::IndexedImports { .. }
    ));
    let packed = PackedEdgeWords::pack_checked(EdgeView::Stored(&edges), packing);
    assert_eq!(packed.words.len(), 50);
    assert!((0..edges.len()).map(|index| packed.get(index)).eq(edges));
}

#[test]
fn odd_edge_widths_cross_words_without_padding_or_losing_order() {
    let edges = (0..78)
        .map(|index| {
            let node = PublishedNodeId::new((index * 83) % 1024).unwrap();
            if index % 3 == 0 {
                PublishedEdge::Imported {
                    arena: PublishedImportId::new((index * 5) % 31).unwrap(),
                    node,
                }
            } else {
                PublishedEdge::Local(node)
            }
        })
        .collect::<Vec<_>>();
    for (layout, expected) in [
        (
            EdgeWordLayout::IndexedImports {
                node_bits: 10,
                import_bits: 5,
                group_bits: 59,
            },
            18,
        ),
        (
            EdgeWordLayout::Interleaved {
                node_bits: 10,
                import_bits: 5,
            },
            19,
        ),
    ] {
        let packed = PackedEdgeWords::pack_checked(
            EdgeView::Stored(&edges),
            EdgePacking {
                layout,
                records: expected,
                scan: 0,
                tail_bounds: None,
            },
        );
        assert_eq!(packed.words.len(), expected);
        assert!(
            (0..edges.len())
                .map(|index| packed.get(index))
                .eq(edges.iter().copied())
        );
    }
}

#[test]
fn edge_blocks_rebase_both_ordinals_and_pay_for_the_extra_scan() {
    let block_len = 64;
    let edges: Vec<_> = (0..block_len * 3 + 5)
        .map(|index| {
            let lane = index % block_len;
            match index / block_len {
                0 => PublishedEdge::Imported {
                    arena: PublishedImportId(u16::MAX as u32 - (lane % 3) as u32),
                    node: PublishedNodeId(u16::MAX as u32 - (lane % 23) as u32),
                },
                1 => PublishedEdge::Local(PublishedNodeId(20_000 + (lane * 7 % 19) as u32)),
                2 if lane % 2 == 0 => PublishedEdge::Local(PublishedNodeId(lane as u32)),
                2 => PublishedEdge::Imported {
                    arena: PublishedImportId(0),
                    node: PublishedNodeId(lane as u32),
                },
                _ => PublishedEdge::Imported {
                    arena: PublishedImportId(u16::MAX as u32),
                    node: PublishedNodeId(u16::MAX as u32),
                },
            }
        })
        .collect();
    let mut ordinals = EdgeBackingOrdinals::default();
    for (index, &edge) in edges.iter().enumerate() {
        ordinals.observe(edge, index);
    }
    let records = 4 + 7 + 5 + 7;
    let work = block_len * 3 + records;
    let packed = ordinals.packing(edges.len(), work);
    assert!(matches!(
        packed.layout,
        EdgeWordLayout::Blocks {
            shift: 6,
            dense: false
        }
    ));
    assert_eq!(packed.records, records);
    assert_eq!(packed.work(), work);
    let fallback = ordinals.packing(edges.len(), work - 1);
    assert!(fallback.records > records);
    for packing in [packed, fallback] {
        let backing = PackedEdgeWords::pack_checked(EdgeView::Stored(&edges), packing);
        assert_eq!(backing.words.len(), packing.records);
        assert!(
            (0..edges.len())
                .rev()
                .map(|i| backing.get(i))
                .eq(edges.iter().rev().copied())
        );
    }
}

#[test]
fn short_edge_backing_packs_with_only_the_retained_word_budget() {
    let edges: Vec<_> = (0..63)
        .map(|index| PublishedEdge::Imported {
            arena: PublishedImportId(u32::from(u16::MAX)),
            node: PublishedNodeId(60_000 + index % 3),
        })
        .collect();
    let mut ordinals = EdgeBackingOrdinals::default();
    for (index, &edge) in edges.iter().enumerate() {
        ordinals.observe(edge, index);
    }
    let plan = ordinals.packing(edges.len(), 3);
    assert_eq!(plan.records, 3);
    assert_eq!(plan.work(), 3);
    let backing = PackedEdgeWords::pack_checked(EdgeView::Stored(&edges), plan);
    assert!((0..edges.len()).map(|index| backing.get(index)).eq(edges));
}

#[test]
fn edge_blocks_choose_the_smallest_backing_for_each_distribution() {
    for shift in BLOCK_SHIFTS {
        let edges: Vec<_> = (0..(3 << shift) + 5)
            .map(|index| {
                let base = ((index >> shift) & 1) * 40_000;
                PublishedEdge::Local(PublishedNodeId(base + index % 7))
            })
            .collect();
        let mut ordinals = EdgeBackingOrdinals::default();
        for (index, &edge) in edges.iter().enumerate() {
            ordinals.observe(edge, index);
        }
        let plan = ordinals.packing(edges.len(), usize::MAX);
        assert!(
            matches!(plan.layout, EdgeWordLayout::Blocks { shift: selected, .. } if selected == shift)
        );
        let expected = 4 + words_for_bits(edges.len(), 3);
        assert_eq!(plan.records, expected);
        let packed = PackedEdgeWords::pack_checked(EdgeView::Stored(&edges), plan);
        assert_eq!(packed.words.len(), expected);
        assert!((0..edges.len()).map(|index| packed.get(index)).eq(edges));
    }
}

#[test]
fn large_edge_backings_keep_word_offsets_when_bit_offsets_would_overflow() {
    let edges: Vec<_> = (0..1 << 17)
        .map(|index| {
            let base = (index / 32 % 2) * 40_000;
            let node = (index % 32 * 79) % 512;
            PublishedEdge::Local(PublishedNodeId(base + node))
        })
        .collect();
    let mut ordinals = EdgeBackingOrdinals::default();
    for (index, &edge) in edges.iter().enumerate() {
        ordinals.observe(edge, index);
    }
    let plan = ordinals.packing(edges.len(), usize::MAX);
    assert!(matches!(
        plan.layout,
        EdgeWordLayout::Blocks {
            shift: 5,
            dense: false
        }
    ));
    assert_eq!(plan.records, edges.len() / 32 * 6);
    let packed = PackedEdgeWords::pack_checked(EdgeView::Stored(&edges), plan);
    assert!((0..edges.len()).map(|index| packed.get(index)).eq(edges));
}

#[test]
fn mixed_edge_blocks_pack_a_foreign_span_independently_of_local_edges() {
    let block_len = 64;
    let edges: Vec<_> = (0..block_len * 3 + 5)
        .map(|index| {
            let lane = index % block_len;
            let node = PublishedNodeId((((index / block_len) % 2) * 65_000 + lane % 7) as u32);
            if lane % 2 == 0 {
                PublishedEdge::Local(node)
            } else {
                PublishedEdge::Imported {
                    arena: PublishedImportId(u32::from(u16::MAX) - (lane % 3) as u32),
                    node,
                }
            }
        })
        .collect();
    let mut ordinals = EdgeBackingOrdinals::default();
    for (index, &edge) in edges.iter().enumerate() {
        ordinals.observe(edge, index);
    }
    let plan = ordinals.packing(edges.len(), usize::MAX);
    assert!(matches!(
        plan.layout,
        EdgeWordLayout::Blocks {
            shift: 6,
            dense: false
        }
    ));
    // Three node bits and two import bits per edge, plus the block headers.
    assert_eq!(plan.records, 3 * (1 + words_for_bits(block_len, 5)) + 2);
    let packed = PackedEdgeWords::pack_checked(EdgeView::Stored(&edges), plan);
    assert!(
        packed.words.flat()[..4]
            .iter()
            .all(|header| header & SEPARATE_LOCAL != 0)
    );
    assert!((0..edges.len()).map(|index| packed.get(index)).eq(edges));
}

#[test]
fn mixed_edge_blocks_split_node_bases_when_the_descriptor_saves_words() {
    let block_len = 64;
    for (node_bits, import_bits, max_arena) in [(0, 1, 0), (3, 2, u32::from(u16::MAX))] {
        let edges: Vec<_> = (0..block_len * 3 + 5)
            .map(|index| {
                let lane = index % block_len;
                let base = ((index / block_len + lane % 2) % 2) * 65_000;
                let node = PublishedNodeId((base + (lane & ((1 << node_bits) - 1))) as u32);
                if lane % 2 == 0 {
                    PublishedEdge::Local(node)
                } else {
                    PublishedEdge::Imported {
                        arena: PublishedImportId(max_arena.saturating_sub((lane % 3) as u32)),
                        node,
                    }
                }
            })
            .collect();
        let mut ordinals = EdgeBackingOrdinals::default();
        for (index, &edge) in edges.iter().enumerate() {
            ordinals.observe(edge, index);
        }
        let bits = 3 * (21 + block_len * usize::from(node_bits + import_bits))
            + 5 * usize::from(NODE_BASE_BITS + import_bits);
        let records = 4 + bits.div_ceil(64);
        let plan = ordinals.packing(edges.len(), edges.len() + records);
        assert!(matches!(
            plan.layout,
            EdgeWordLayout::Blocks {
                shift: 6,
                dense: true
            }
        ));
        assert_eq!(plan.records, records);
        assert_eq!(plan.work(), block_len * 3 + records);
        let packed = PackedEdgeWords::pack_checked(EdgeView::Stored(&edges), plan);
        let node_tag = |header| (header >> NODE_WIDTH_SHIFT) & u64::from(SPLIT_NODE_BITS);
        assert!(
            packed.words.flat()[..3]
                .iter()
                .all(|&header| node_tag(header) == u64::from(SPLIT_NODE_BITS))
        );
        // The tail saves one payload word, so the shared base costs the same.
        assert_eq!(node_tag(packed.words.flat()[3]), u64::from(NODE_BASE_BITS));
        assert!(
            (0..edges.len())
                .rev()
                .map(|index| packed.get(index))
                .eq(edges.iter().rev().copied())
        );
    }
}

#[test]
fn ranked_edge_blocks_use_independent_widths_across_masks_and_partial_blocks() {
    let block_len = 128;
    let len = 2 * block_len + 71;
    let sparse = [0, 15, 32, 47, 63, 64, 80, 96, 111, 127];
    for sparse_imports in [true, false] {
        let edges: Vec<_> = (0..len)
            .map(|index| {
                let lane = index % block_len;
                let wide = sparse.contains(&lane);
                let widest = u32::from(u16::MAX);
                let node = PublishedNodeId(if wide {
                    if lane % 2 == 0 { 0 } else { widest }
                } else {
                    60_000 + u32::from(sparse_imports) * (lane % 2) as u32
                });
                if wide == sparse_imports {
                    PublishedEdge::Imported {
                        arena: PublishedImportId(if sparse_imports && lane % 2 == 0 {
                            0
                        } else {
                            widest
                        }),
                        node,
                    }
                } else {
                    PublishedEdge::Local(node)
                }
            })
            .collect();
        let mut ordinals = EdgeBackingOrdinals::default();
        for (index, &edge) in edges.iter().enumerate() {
            ordinals.observe(edge, index);
        }
        let records = if sparse_imports { 28 } else { 16 };
        let plan = ordinals.packing(edges.len(), edges.len() + records);
        assert!(matches!(
            plan.layout,
            EdgeWordLayout::Blocks {
                shift: 7,
                dense: true
            }
        ));
        assert_eq!(plan.records, records);
        assert_eq!(plan.work(), block_len * 2 + records);
        let packed = PackedEdgeWords::pack_checked(EdgeView::Stored(&edges), plan);
        assert!(packed.words.flat()[..3].iter().all(|&header| {
            (header >> NODE_WIDTH_SHIFT) & u64::from(SPLIT_NODE_BITS) == u64::from(RANKED_NODE_TAG)
        }));
        assert!(
            (0..edges.len())
                .rev()
                .map(|index| packed.get(index))
                .eq(edges.iter().rev().copied())
        );
    }
}

#[derive(Debug, Allocative)]
pub(super) enum ArenaEdges {
    Stored(Box<[PublishedEdge]>),
    Packed(PackedEdgeWords),
}

#[derive(Clone, Copy)]
pub(super) enum EdgeView<'a> {
    Stored(&'a [PublishedEdge]),
    Packed(&'a PackedEdgeWords),
}

impl<'a> EdgeView<'a> {
    pub(super) fn len(self) -> usize {
        match self {
            Self::Stored(edges) => edges.len(),
            Self::Packed(edges) => edges.len(),
        }
    }

    pub(super) fn records(self) -> usize {
        match self {
            Self::Stored(edges) => edges.len(),
            Self::Packed(edges) => edges.records(),
        }
    }

    fn span(self, span: Range<usize>) -> PublishedEdges<'a> {
        match self {
            Self::Stored(edges) => PublishedEdges::stored(&edges[span]),
            Self::Packed(edges) => PublishedEdges(EdgeStorage::Packed { edges, span }),
        }
    }

    pub(super) fn resolve(self, range: PublishedEdgeRange) -> Option<PublishedEdges<'a>> {
        match self {
            Self::Stored(edges) => range.resolve(edges),
            Self::Packed(edges) => {
                if let Some(inline) = range.inline() {
                    return Some(inline);
                }
                let span = range.bounds()?;
                (span.end <= edges.len())
                    .then(|| PublishedEdges(EdgeStorage::Packed { edges, span }))
            }
        }
    }
}

impl ArenaEdges {
    pub(super) fn view(&self) -> EdgeView<'_> {
        match self {
            Self::Stored(edges) => EdgeView::Stored(edges),
            Self::Packed(edges) => EdgeView::Packed(edges),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.view().len()
    }

    pub(super) fn resolve(&self, range: PublishedEdgeRange) -> Option<PublishedEdges<'_>> {
        self.view().resolve(range)
    }
}

/// An ordered edge range that decodes destinations on demand without allocation.
#[derive(Debug)]
pub struct PublishedEdges<'a>(EdgeStorage<'a>);

#[derive(Debug)]
enum EdgeStorage<'a> {
    Stored(&'a [PublishedEdge]),
    Run(EdgeRun),
    SharedArena(SharedArenaEdges),
    Inline {
        range: PublishedEdgeRange,
        len: usize,
    },
    Packed {
        edges: &'a PackedEdgeWords,
        span: Range<usize>,
    },
}

impl<'a> PublishedEdges<'a> {
    pub(super) fn stored(edges: &'a [PublishedEdge]) -> Self {
        Self(EdgeStorage::Stored(edges))
    }

    pub(super) fn run(run: EdgeRun) -> Self {
        Self(EdgeStorage::Run(run))
    }

    pub(super) fn shared_arena(edges: SharedArenaEdges) -> Self {
        Self(EdgeStorage::SharedArena(edges))
    }

    pub(super) fn inline(range: PublishedEdgeRange, len: usize) -> Self {
        Self(EdgeStorage::Inline { range, len })
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            EdgeStorage::Stored(edges) => edges.len(),
            EdgeStorage::Run(run) => run.len(),
            EdgeStorage::SharedArena(edges) => edges.len(),
            EdgeStorage::Inline { len, .. } => *len,
            EdgeStorage::Packed { span, .. } => span.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, index: usize) -> Option<PublishedEdge> {
        match &self.0 {
            EdgeStorage::Stored(edges) => edges.get(index).copied(),
            EdgeStorage::Run(run) => (index < run.len()).then(|| run.edge(index)),
            EdgeStorage::SharedArena(edges) => (index < edges.len()).then(|| edges.edge(index)),
            EdgeStorage::Inline { range, len } => (index < *len).then(|| range.inline_edge(index)),
            EdgeStorage::Packed { edges, span } => {
                (index < span.len()).then(|| edges.get(span.start + index))
            }
        }
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = PublishedEdge> + DoubleEndedIterator + '_ {
        (0..self.len()).map(|index| self.get(index).expect("checked edge offset"))
    }
}

impl PartialEq for PublishedEdges<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl Eq for PublishedEdges<'_> {}
