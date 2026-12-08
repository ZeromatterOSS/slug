//! Share checked row descriptors while keeping their logical IDs and roots.

use std::mem::size_of;

use super::edge_backing::PackedEdgeWords;
use super::literal_rows::LiteralPage;
use super::literal_rows::SelectedLiterals;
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
    // Source targets precede rebased empty tags and literal ordinals.
    empty_start: u32,
    empty_first: Option<u8>,
    literal_start: u32,
    bits: u8,
}

impl RowEncoding {
    fn new(
        targets: Option<TargetBounds>,
        relative_targets: bool,
        empty: Option<TargetBounds>,
        literals: u32,
    ) -> Self {
        let empty_start = targets.map_or(0, |bounds| (bounds.maximum - bounds.minimum + 1) as u32);
        let codes =
            empty_start + empty.map_or(0, |bounds| (bounds.maximum - bounds.minimum + 1) as u32);
        Self {
            target_base: targets.map_or(0, |bounds| bounds.minimum),
            relative_targets,
            empty_start,
            empty_first: empty.map(|bounds| bounds.minimum as u8),
            literal_start: if literals == 0 { u32::MAX } else { codes },
            bits: bit_width((codes + literals).saturating_sub(1)),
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

#[derive(Clone, Copy, Debug, Allocative)]
pub(super) struct RowSpan {
    first: u16,
    last: u16,
}

impl Default for RowSpan {
    fn default() -> Self {
        Self {
            first: u16::MAX,
            last: 0,
        }
    }
}

impl RowSpan {
    pub(super) fn observe(&mut self, index: usize) {
        let index = u16::try_from(index).expect("checked packed row index");
        self.first = self.first.min(index);
        self.last = self.last.max(index);
    }

    fn include(self, other: Self) -> Self {
        Self {
            first: self.first.min(other.first),
            last: self.last.max(other.last),
        }
    }

    fn len(self) -> usize {
        (usize::from(self.last) + 1).saturating_sub(usize::from(self.first))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RowCounts {
    aliases: u32,
    alias_rows: RowSpan,
    absolute: TargetBounds,
    relative: TargetBounds,
    empty_count: u32,
    empty_rows: RowSpan,
    empty_kinds: TargetBounds,
    source_artifacts: u32,
    pub(super) literals: usize,
    file_targets: bool,
}

impl RowCounts {
    pub(super) fn observe(&mut self, id: PublishedNodeId, row: &PublishedNode) {
        if let PublishedNode::SourceArtifact(PublishedSourceArtifact(storage)) = row {
            self.source_artifacts += 1;
            if let SourceArtifactStorage::Local(anchor) = storage {
                self.aliases += 1;
                self.alias_rows.observe(id.index());
                self.absolute.observe(anchor.0 as i32);
                self.relative.observe(anchor.0 as i32 - id.0 as i32);
            }
        } else if matches!(row, PublishedNode::FileTarget(_)) {
            self.file_targets = true;
        } else if let Some(kind) = EmptyContainer::of(row) {
            self.empty_count += 1;
            self.empty_rows.observe(id.index());
            self.empty_kinds.observe(kind as i32);
        } else if let PublishedNode::Leaf(leaf) = row {
            self.literals += usize::from(leaf.literal().is_some());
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
    span: RowSpan,
    rows_per_block: u8,
    encoding: RowEncoding,
    literal_bytes: usize,
    literal_records: usize,
}

pub(super) struct PreparedRowPacking {
    pub(super) layout: RowPacking,
    pub(super) literal_codes: Box<[u32]>,
    pub(super) literals: Box<[LiteralPage]>,
}

impl PreparedRowPacking {
    pub(super) fn pack(
        self,
        draft: Vec<Option<PublishedNode>>,
    ) -> Result<Box<PackedRows>, PublishedValueError> {
        self.layout.pack(draft, &self.literal_codes, self.literals)
    }
}

impl RowPacking {
    fn new(
        rows: usize,
        packed: usize,
        span: RowSpan,
        encoding: RowEncoding,
        literals: Option<&SelectedLiterals>,
    ) -> Self {
        Self {
            rows,
            packed,
            span,
            rows_per_block: u64::BITS as u8 - bit_width(packed as u32),
            encoding,
            literal_bytes: literals.map_or(0, |draft| draft.bytes),
            literal_records: literals.map_or(0, |draft| draft.unique + draft.pages.len() - 1),
        }
    }

    pub(super) fn select(
        rows: usize,
        counts: RowCounts,
        bytes_left: usize,
        literals: Option<&SelectedLiterals>,
    ) -> Option<Self> {
        let aliases = counts.aliases as usize;
        let empty_count = counts.empty_count as usize;
        let literal_count = literals.map_or(0, |draft| draft.packed);
        let literal_codes = literals.map_or(0, |draft| draft.unique as u32);
        let literal_rows = literals.map_or_else(RowSpan::default, |draft| draft.span);
        debug_assert!(aliases + empty_count + literal_count <= rows && rows <= NODE_LIMIT);
        let alias_encoding = |empty| {
            let absolute = RowEncoding::new(Some(counts.absolute), false, empty, literal_codes);
            let relative = RowEncoding::new(Some(counts.relative), true, empty, literal_codes);
            if relative.bits < absolute.bits {
                relative
            } else {
                absolute
            }
        };
        let empty = Some(counts.empty_kinds);
        // The selected families share one rank index. Layouts with literal
        // pages also count all page contents and guards in the local seal.
        [
            (literal_count != 0).then(|| {
                Self::new(
                    rows,
                    literal_count,
                    literal_rows,
                    RowEncoding::new(None, false, None, literal_codes),
                    literals,
                )
            }),
            (aliases != 0).then(|| {
                Self::new(
                    rows,
                    aliases + literal_count,
                    literal_rows.include(counts.alias_rows),
                    alias_encoding(None),
                    literals,
                )
            }),
            (empty_count != 0).then(|| {
                Self::new(
                    rows,
                    empty_count + literal_count,
                    literal_rows.include(counts.empty_rows),
                    RowEncoding::new(None, false, empty, literal_codes),
                    literals,
                )
            }),
            (aliases != 0 && empty_count != 0).then(|| {
                Self::new(
                    rows,
                    aliases + empty_count + literal_count,
                    literal_rows
                        .include(counts.alias_rows)
                        .include(counts.empty_rows),
                    alias_encoding(empty),
                    literals,
                )
            }),
        ]
        .into_iter()
        .flatten()
        .filter(|packing| packing.packed > packing.records() && packing.bytes() <= bytes_left)
        .min_by_key(|packing| (packing.retained_records(rows), packing.bytes()))
    }

    fn block_count(self) -> usize {
        let span = self.span.len();
        if span == self.packed {
            0
        } else {
            span.div_ceil(usize::from(self.rows_per_block))
        }
    }

    fn lane_words(self) -> usize {
        (self.packed * usize::from(self.encoding.bits)).div_ceil(u64::BITS as usize)
    }

    fn records(self) -> usize {
        1 + self.block_count() + self.lane_words()
    }

    pub(super) fn retained_records(self, draft_records: usize) -> usize {
        draft_records - self.packed + self.records() + self.literal_records
    }

    pub(super) fn bytes(self) -> usize {
        size_of::<PackedRows>()
            + (self.rows - self.packed) * size_of::<PublishedNode>()
            + (self.block_count() + self.lane_words()) * size_of::<u64>()
            + self.literal_bytes
    }

    pub(super) fn pack(
        self,
        draft: Vec<Option<PublishedNode>>,
        literal_codes: &[u32],
        literals: Box<[LiteralPage]>,
    ) -> Result<Box<PackedRows>, PublishedValueError> {
        if draft.len() != self.rows {
            return Err(PublishedValueError::Invalid("packed row count"));
        }
        let mut rows = Vec::with_capacity(self.rows - self.packed);
        let mut words = vec![0; self.block_count() + self.lane_words()];
        let (blocks, lanes) = words.split_at_mut(self.block_count());
        let dense_span = blocks.is_empty();
        let mut packed = 0;
        let mut block = 0;
        let rows_per_block = usize::from(self.rows_per_block);
        for (index, row) in draft.into_iter().enumerate() {
            let position = index
                .checked_sub(usize::from(self.span.first))
                .filter(|_| index <= usize::from(self.span.last));
            if !dense_span && position.is_some_and(|offset| offset % rows_per_block == 0) {
                block = (packed as u64) << rows_per_block;
            }
            let mut row = row.ok_or(PublishedValueError::Invalid("incomplete row"))?;
            let literal = literal_codes.get(index).copied().unwrap_or(0);
            let code = match literal.checked_sub(1) {
                Some(code) => Some(self.encoding.literal_start + code),
                None => self.encoding.encode(index, &row),
            };
            if let Some(code) = code {
                let offset = position.ok_or(PublishedValueError::Invalid("packed row span"))?;
                if packed == self.packed || bit_width(code) > self.encoding.bits {
                    return Err(PublishedValueError::Invalid("packed row code"));
                }
                if !dense_span {
                    block |= 1 << (offset % rows_per_block);
                }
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
            if !dense_span
                && let Some(offset) = position
                && ((offset + 1) % rows_per_block == 0 || index == usize::from(self.span.last))
            {
                blocks[offset / rows_per_block] = block;
            }
        }
        if packed != self.packed || rows.len() != self.rows - packed {
            return Err(PublishedValueError::Invalid("packed row layout"));
        }
        Ok(Box::new(PackedRows {
            len: self.rows as u32,
            span: self.span,
            rows_per_block: self.rows_per_block,
            lane_start: self.block_count() as u16,
            encoding: self.encoding,
            rows: rows.into_boxed_slice(),
            words: words.into_boxed_slice(),
            literals,
        }))
    }
}

#[derive(Debug, Allocative)]
pub(super) struct PackedRows {
    len: u32,
    span: RowSpan,
    rows_per_block: u8,
    lane_start: u16,
    encoding: RowEncoding,
    rows: Box<[PublishedNode]>,
    // Presence masks and prefix ranks precede the packed row codes.
    words: Box<[u64]>,
    pub(super) literals: Box<[LiteralPage]>,
}

impl PackedRows {
    pub(super) fn len(&self) -> usize {
        self.len as usize
    }

    fn position(&self, index: usize) -> (usize, bool) {
        // The dense prefix and suffix have a known rank, so no mask words
        // are needed outside the span containing the encoded rows.
        let Some(offset) = index.checked_sub(usize::from(self.span.first)) else {
            return (0, false);
        };
        if index > usize::from(self.span.last) {
            return (self.len() - self.rows.len(), false);
        }
        if self.lane_start == 0 {
            // Every row in this span has a code, so its offset is its rank.
            return (offset, true);
        }
        let rows_per_block = usize::from(self.rows_per_block);
        let block = self.words[offset / rows_per_block];
        let bit = 1 << (offset % rows_per_block);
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
        if !self.encoding.has_aliases() || index >= self.len() {
            return None;
        }
        let (ordinal, packed) = self.position(index);
        let target = self
            .encoding
            .target(index, packed.then(|| self.code(ordinal))?)?;
        Some(PublishedNodeId(target as u32))
    }

    pub(super) fn get(&self, index: usize) -> Option<&PublishedNode> {
        if index >= self.len() {
            return None;
        }
        let (ordinal, packed) = self.position(index);
        if !packed {
            return self.rows.get(index - ordinal);
        }
        let code = self.code(ordinal);
        if let Some(literal) = code.checked_sub(self.encoding.literal_start) {
            let mut index = literal as usize;
            for page in &self.literals {
                if index < page.rows.len() {
                    return page.rows.get(index);
                }
                index -= page.rows.len();
            }
            return None;
        }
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
    let packing = RowPacking::select(NODE_LIMIT, counts, usize::MAX, None).unwrap();
    assert_eq!(packing.span.last, u16::MAX);
    assert_eq!(packing.block_count(), 12);
    let encoding = RowEncoding::new(Some(counts.relative), true, None, 0);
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

#[cfg(test)]
#[test]
fn packed_row_rank_covers_the_encoded_span() {
    let mut counts = RowCounts::default();
    let empty = PublishedEdgeRange { start: 12, len: 0 };
    let draft: Vec<_> = (0..400)
        .map(|index| {
            let row = match index {
                79..=180 if index % 4 == 1 => PublishedNode::List(empty),
                79..=180 if index % 4 != 0 => PublishedNode::Tuple(empty),
                _ => PublishedNode::Cell { contents: None },
            };
            counts.observe(PublishedNodeId::new(index).unwrap(), &row);
            Some(row)
        })
        .collect();
    let packing = RowPacking::select(draft.len(), counts, usize::MAX, None).unwrap();
    assert_eq!(packing.block_count(), 2);
    assert_eq!((packing.span.first, packing.span.last), (79, 179));
    let packed = packing.pack(draft, &[], Box::default()).unwrap();
    assert_eq!(packed.words.len(), packing.records() - 1);
    for index in 0..packed.len() {
        match (index, packed.get(index).unwrap()) {
            (79..=179, PublishedNode::List(range)) if index % 4 == 1 => assert_eq!(range.len, 0),
            (79..=179, PublishedNode::Tuple(range)) if index % 4 >= 2 => assert_eq!(range.len, 0),
            (_, PublishedNode::Cell { contents: None }) => {
                assert!(!(79..=179).contains(&index) || index % 4 == 0);
            }
            _ => panic!("unexpected row at {index}"),
        }
    }
    assert!(packed.get(packed.len()).is_none());
}

#[cfg(test)]
#[test]
fn contiguous_packed_rows_use_their_offset_as_rank() {
    let mut counts = RowCounts::default();
    let packed_range = 23..107;
    let draft: Vec<_> = (0..161)
        .map(|index| {
            let row = if packed_range.contains(&index) {
                PublishedNode::List(PublishedEdgeRange { start: 12, len: 0 })
            } else {
                PublishedNode::Cell { contents: None }
            };
            counts.observe(PublishedNodeId::new(index).unwrap(), &row);
            Some(row)
        })
        .collect();
    let packing = RowPacking::select(draft.len(), counts, usize::MAX, None).unwrap();
    assert_eq!(
        packing.retained_records(draft.len()),
        draft.len() - packed_range.len() + 1
    );
    let packed = packing.pack(draft, &[], Box::default()).unwrap();
    assert!(packed.words.is_empty());
    for index in 0..packed.len() {
        match packed.get(index).unwrap() {
            PublishedNode::List(range) => assert!(packed_range.contains(&index) && range.len == 0),
            PublishedNode::Cell { contents: None } => assert!(!packed_range.contains(&index)),
            _ => panic!("unexpected row at {index}"),
        }
    }
}
