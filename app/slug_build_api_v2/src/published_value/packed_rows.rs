//! Share checked row descriptors while keeping their logical IDs and roots.

use std::mem::size_of;

use super::edge_backing::PackedEdgeWords;
use super::*;

const _: () = assert!(NODE_LIMIT <= 1 << u16::BITS);

#[derive(Clone, Copy, Debug)]
struct TargetBounds {
    minimum: i32,
    maximum: i32,
}

impl Default for TargetBounds {
    fn default() -> Self {
        Self {
            minimum: i32::MAX,
            maximum: i32::MIN,
        }
    }
}

impl TargetBounds {
    fn observe(&mut self, value: i32) {
        self.minimum = self.minimum.min(value);
        self.maximum = self.maximum.max(value);
    }
}

#[derive(Clone, Copy)]
enum EmptyContainer {
    List,
    Tuple,
    Set,
    Dictionary,
}

impl EmptyContainer {
    fn of(row: &PublishedNode) -> Option<Self> {
        let (kind, range) = match row {
            PublishedNode::List(range) => (Self::List, range),
            PublishedNode::Tuple(range) => (Self::Tuple, range),
            PublishedNode::Set(range) => (Self::Set, range),
            PublishedNode::Dictionary(range) => (Self::Dictionary, range),
            _ => return None,
        };
        (range.len == 0).then_some(kind)
    }

    fn descriptor(tag: usize) -> Option<&'static PublishedNode> {
        const EMPTY: PublishedEdgeRange = PublishedEdgeRange { start: 0, len: 0 };
        // Empty ranges reference no edges regardless of their checked offset.
        static ROWS: [PublishedNode; 4] = [
            PublishedNode::List(EMPTY),
            PublishedNode::Tuple(EMPTY),
            PublishedNode::Set(EMPTY),
            PublishedNode::Dictionary(EMPTY),
        ];
        ROWS.get(tag)
    }
}

#[derive(Clone, Copy, Debug, Allocative)]
struct RowEncoding {
    target_base: i32,
    relative_targets: bool,
    // Source-target offsets occupy [0, empty_start). The remaining codes
    // are empty container tags rebased to the first kind present.
    empty_start: u32,
    empty_first: Option<u8>,
    bits: u8,
}

impl RowEncoding {
    fn new(
        targets: Option<TargetBounds>,
        relative_targets: bool,
        empty: Option<TargetBounds>,
    ) -> Self {
        let empty_start = targets.map_or(0, |bounds| (bounds.maximum - bounds.minimum + 1) as u32);
        let codes =
            empty_start + empty.map_or(0, |bounds| (bounds.maximum - bounds.minimum + 1) as u32);
        Self {
            target_base: targets.map_or(0, |bounds| bounds.minimum),
            relative_targets,
            empty_start,
            empty_first: empty.map(|bounds| bounds.minimum as u8),
            bits: bit_width(codes - 1),
        }
    }

    fn has_aliases(self) -> bool {
        self.empty_start != 0
    }

    fn base_at(self, index: usize) -> i32 {
        self.target_base
            + if self.relative_targets {
                index as i32
            } else {
                0
            }
    }

    fn encode(self, index: usize, row: &PublishedNode) -> Option<u32> {
        if self.has_aliases()
            && let PublishedNode::SourceArtifact(PublishedSourceArtifact(
                SourceArtifactStorage::Local(anchor),
            )) = row
        {
            let code = (anchor.0 as i32 - self.base_at(index)) as u32;
            debug_assert!(code < self.empty_start);
            return Some(code);
        }
        let first = self.empty_first?;
        let kind = EmptyContainer::of(row)?;
        Some(self.empty_start + u32::from(kind as u8 - first))
    }

    fn target(self, index: usize, code: u32) -> Option<usize> {
        (code < self.empty_start).then(|| (self.base_at(index) + code as i32) as usize)
    }
}

fn bit_width(value: u32) -> u8 {
    (u32::BITS - value.leading_zeros()) as u8
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RowCounts {
    aliases: u32,
    absolute: TargetBounds,
    relative: TargetBounds,
    empty_count: u32,
    empty_kinds: TargetBounds,
    source_artifacts: u32,
    file_targets: bool,
}

impl RowCounts {
    pub(super) fn observe(&mut self, id: PublishedNodeId, row: &PublishedNode) {
        if let PublishedNode::SourceArtifact(PublishedSourceArtifact(storage)) = row {
            self.source_artifacts += 1;
            if let SourceArtifactStorage::Local(anchor) = storage {
                self.aliases += 1;
                self.absolute.observe(anchor.0 as i32);
                self.relative.observe(anchor.0 as i32 - id.0 as i32);
            }
        } else if matches!(row, PublishedNode::FileTarget(_)) {
            self.file_targets = true;
        } else if let Some(kind) = EmptyContainer::of(row) {
            self.empty_count += 1;
            self.empty_kinds.observe(kind as i32);
        }
    }

    pub(super) fn file_rows(&self, rows: usize) -> ArenaFileRows {
        if self.file_targets {
            ArenaFileRows::FileTargets
        } else if rows != 0 && self.source_artifacts as usize == rows {
            ArenaFileRows::SourceArtifactsOnly
        } else {
            ArenaFileRows::Other
        }
    }

    pub(super) fn source_artifacts(&self) -> usize {
        self.source_artifacts as usize
    }
}

#[derive(Clone, Copy)]
pub(super) struct RowPacking {
    rows: usize,
    packed: usize,
    rows_per_block: u8,
    encoding: RowEncoding,
}

impl RowPacking {
    fn new(rows: usize, packed: usize, encoding: RowEncoding) -> Self {
        Self {
            rows,
            packed,
            rows_per_block: u64::BITS as u8 - bit_width(packed as u32),
            encoding,
        }
    }

    pub(super) fn select(rows: usize, counts: RowCounts, bytes_left: usize) -> Option<Self> {
        let aliases = counts.aliases as usize;
        let empty_count = counts.empty_count as usize;
        debug_assert!(aliases + empty_count <= rows && rows <= NODE_LIMIT);
        let alias_encoding = |empty| {
            let absolute = RowEncoding::new(Some(counts.absolute), false, empty);
            let relative = RowEncoding::new(Some(counts.relative), true, empty);
            if relative.bits < absolute.bits {
                relative
            } else {
                absolute
            }
        };
        let empty = Some(counts.empty_kinds);
        // Both families share one rank index when the combined lane pays for
        // itself. A sparse family can otherwise stay in the dense row array.
        [
            (aliases != 0).then(|| Self::new(rows, aliases, alias_encoding(None))),
            (empty_count != 0)
                .then(|| Self::new(rows, empty_count, RowEncoding::new(None, false, empty))),
            (aliases != 0 && empty_count != 0)
                .then(|| Self::new(rows, aliases + empty_count, alias_encoding(empty))),
        ]
        .into_iter()
        .flatten()
        .filter(|packing| packing.packed > packing.records() && packing.bytes() <= bytes_left)
        .min_by_key(|packing| (std::cmp::Reverse(packing.saved_records()), packing.bytes()))
    }

    fn block_count(self) -> usize {
        self.rows.div_ceil(usize::from(self.rows_per_block))
    }

    fn lane_words(self) -> usize {
        (self.packed * usize::from(self.encoding.bits)).div_ceil(u64::BITS as usize)
    }

    fn records(self) -> usize {
        1 + self.block_count() + self.lane_words()
    }

    pub(super) fn saved_records(self) -> usize {
        self.packed - self.records()
    }

    pub(super) fn bytes(self) -> usize {
        size_of::<PackedRows>()
            + (self.rows - self.packed) * size_of::<PublishedNode>()
            + (self.block_count() + self.lane_words()) * size_of::<u64>()
    }

    pub(super) fn pack(
        self,
        draft: Vec<Option<PublishedNode>>,
    ) -> Result<Box<PackedRows>, PublishedValueError> {
        if draft.len() != self.rows {
            return Err(PublishedValueError::Invalid("packed row count"));
        }
        let mut rows = Vec::with_capacity(self.rows - self.packed);
        let mut words = vec![0; self.block_count() + self.lane_words()];
        let (blocks, lanes) = words.split_at_mut(self.block_count());
        let mut packed = 0;
        let mut block = 0;
        let rows_per_block = usize::from(self.rows_per_block);
        for (index, row) in draft.into_iter().enumerate() {
            let offset = index % rows_per_block;
            if offset == 0 {
                block = (packed as u64) << rows_per_block;
            }
            let mut row = row.ok_or(PublishedValueError::Invalid("incomplete row"))?;
            if let Some(code) = self.encoding.encode(index, &row) {
                if packed == self.packed || bit_width(code) > self.encoding.bits {
                    return Err(PublishedValueError::Invalid("packed row code"));
                }
                block |= 1 << offset;
                if self.encoding.bits != 0 {
                    PackedEdgeWords::write_bits(
                        lanes,
                        packed * usize::from(self.encoding.bits),
                        self.encoding.bits,
                        u64::from(code),
                    );
                }
                packed += 1;
            } else {
                if rows.len() == self.rows - self.packed {
                    return Err(PublishedValueError::Invalid("dense row count"));
                }
                if self.encoding.has_aliases()
                    && let PublishedNode::SourceArtifact(PublishedSourceArtifact(
                        SourceArtifactStorage::Anchor { sealed, .. },
                    )) = &mut row
                {
                    *sealed = true;
                }
                rows.push(row);
            }
            if offset + 1 == rows_per_block || index + 1 == self.rows {
                blocks[index / rows_per_block] = block;
            }
        }
        if packed != self.packed || rows.len() != self.rows - packed {
            return Err(PublishedValueError::Invalid("packed row layout"));
        }
        Ok(Box::new(PackedRows {
            len: self.rows,
            rows_per_block: self.rows_per_block,
            lane_start: self.block_count() as u16,
            encoding: self.encoding,
            rows: rows.into_boxed_slice(),
            words: words.into_boxed_slice(),
        }))
    }
}

#[derive(Debug, Allocative)]
pub(super) struct PackedRows {
    len: usize,
    rows_per_block: u8,
    lane_start: u16,
    encoding: RowEncoding,
    rows: Box<[PublishedNode]>,
    // Presence masks and prefix ranks precede the packed row codes.
    words: Box<[u64]>,
}

impl PackedRows {
    pub(super) fn len(&self) -> usize {
        self.len
    }

    fn position(&self, index: usize) -> (usize, bool) {
        let rows_per_block = usize::from(self.rows_per_block);
        let block = self.words[index / rows_per_block];
        let bit = 1 << (index % rows_per_block);
        let preceding = (block >> rows_per_block) as usize;
        (
            preceding + (block & (bit - 1)).count_ones() as usize,
            block & bit != 0,
        )
    }

    fn code(&self, ordinal: usize) -> u32 {
        if self.encoding.bits == 0 {
            return 0;
        }
        PackedEdgeWords::read_lane(
            &self.words[usize::from(self.lane_start)..],
            ordinal,
            self.encoding.bits,
        ) as u32
    }

    pub(super) fn alias_target(&self, index: usize) -> Option<PublishedNodeId> {
        if !self.encoding.has_aliases() || index >= self.len {
            return None;
        }
        let (ordinal, packed) = self.position(index);
        let target = self
            .encoding
            .target(index, packed.then(|| self.code(ordinal))?)?;
        Some(PublishedNodeId(target as u32))
    }

    pub(super) fn get(&self, index: usize) -> Option<&PublishedNode> {
        if index >= self.len {
            return None;
        }
        let (ordinal, packed) = self.position(index);
        if !packed {
            return self.rows.get(index - ordinal);
        }
        let code = self.code(ordinal);
        let Some(anchor) = self.encoding.target(index, code) else {
            let tag = (code - self.encoding.empty_start) as usize
                + usize::from(self.encoding.empty_first?);
            return EmptyContainer::descriptor(tag);
        };
        let (preceding, packed) = self.position(anchor);
        debug_assert!(
            !packed,
            "a source alias directly addresses its checked anchor"
        );
        // The logical row still owns its original slot and alias edge. Only
        // its borrowed value descriptor is shared with the anchor.
        self.rows.get(anchor - preceding)
    }
}

#[cfg(test)]
#[test]
fn varying_relative_targets_cross_word_boundaries() {
    let mut counts = RowCounts::default();
    let pairs: Vec<_> = (0..80)
        .map(|ordinal| {
            let index = NODE_LIMIT - 1 - ordinal * 8;
            let anchor = PublishedNodeId::new(index - (ordinal % 5 + 1)).unwrap();
            counts.observe(
                PublishedNodeId::new(index).unwrap(),
                &PublishedNode::SourceArtifact(PublishedSourceArtifact(
                    SourceArtifactStorage::Local(anchor),
                )),
            );
            (index, anchor)
        })
        .collect();
    let packing = RowPacking::select(NODE_LIMIT, counts, usize::MAX);
    // This sample is intentionally too sparse to pay for a full arena mask.
    assert!(packing.is_none());
    let encoding = RowEncoding::new(Some(counts.relative), true, None);
    assert_eq!(encoding.bits, 3);
    let mut words = vec![0; 4];
    for (ordinal, &(index, anchor)) in pairs.iter().enumerate() {
        let row = PublishedNode::SourceArtifact(PublishedSourceArtifact(
            SourceArtifactStorage::Local(anchor),
        ));
        let code = encoding.encode(index, &row).unwrap();
        PackedEdgeWords::write_bits(&mut words, ordinal * 3, encoding.bits, u64::from(code));
    }
    for (ordinal, &(index, anchor)) in pairs.iter().enumerate() {
        let code = PackedEdgeWords::read_lane(&words, ordinal, encoding.bits) as u32;
        assert_eq!(encoding.target(index, code), Some(anchor.index()));
    }
}
