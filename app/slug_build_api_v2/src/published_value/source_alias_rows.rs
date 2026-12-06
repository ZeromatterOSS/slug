//! Packed local source-artifact aliases with independent logical row IDs.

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

    fn encoding(self, relative: bool) -> TargetEncoding {
        TargetEncoding {
            base: self.minimum,
            bits: bit_width((self.maximum - self.minimum) as u32),
            relative,
        }
    }
}

#[derive(Clone, Copy, Debug, Allocative)]
struct TargetEncoding {
    base: i32,
    bits: u8,
    relative: bool,
}

impl TargetEncoding {
    fn base_at(self, index: usize) -> i32 {
        self.base + if self.relative { index as i32 } else { 0 }
    }

    fn write(self, words: &mut [u64], ordinal: usize, index: usize, target: PublishedNodeId) {
        let encoded = target.0 as i32 - self.base_at(index);
        debug_assert!(encoded >= 0 && bit_width(encoded as u32) <= self.bits);
        if self.bits != 0 {
            PackedEdgeWords::write_bits(
                words,
                ordinal * usize::from(self.bits),
                self.bits,
                encoded as u64,
            );
        }
    }

    fn read(self, words: &[u64], ordinal: usize, index: usize) -> usize {
        let encoded = if self.bits == 0 {
            0
        } else {
            PackedEdgeWords::read_lane(words, ordinal, self.bits) as i32
        };
        (self.base_at(index) + encoded) as usize
    }
}

fn bit_width(value: u32) -> u8 {
    (u32::BITS - value.leading_zeros()) as u8
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SourceRowCounts {
    aliases: usize,
    absolute: TargetBounds,
    relative: TargetBounds,
}

impl SourceRowCounts {
    pub(super) fn observe(&mut self, id: PublishedNodeId, row: &PublishedNode) {
        if let PublishedNode::SourceArtifact(PublishedSourceArtifact(
            SourceArtifactStorage::Local(anchor),
        )) = row
        {
            self.aliases += 1;
            self.absolute.observe(anchor.0 as i32);
            self.relative.observe(anchor.0 as i32 - id.0 as i32);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct SourceAliasPacking {
    rows: usize,
    aliases: usize,
    rows_per_block: u8,
    targets: TargetEncoding,
}

impl SourceAliasPacking {
    pub(super) fn select(rows: usize, counts: SourceRowCounts) -> Option<Self> {
        debug_assert!(counts.aliases <= rows && rows <= NODE_LIMIT);
        if counts.aliases == 0 {
            return None;
        }
        let absolute = counts.absolute.encoding(false);
        let relative = counts.relative.encoding(true);
        // Size both fields from the checked draft. Constant displacements
        // need only their base, and small ranks leave more bits for the mask.
        let packing = Self {
            rows,
            aliases: counts.aliases,
            rows_per_block: u64::BITS as u8 - bit_width(counts.aliases as u32),
            targets: if relative.bits < absolute.bits {
                relative
            } else {
                absolute
            },
        };
        (counts.aliases > packing.records()).then_some(packing)
    }

    fn block_count(self) -> usize {
        self.rows.div_ceil(usize::from(self.rows_per_block))
    }

    fn target_words(self) -> usize {
        (self.aliases * usize::from(self.targets.bits)).div_ceil(u64::BITS as usize)
    }

    fn records(self) -> usize {
        1 + self.block_count() + self.target_words()
    }

    pub(super) fn saved_records(self) -> usize {
        self.aliases - self.records()
    }

    pub(super) fn bytes(self) -> usize {
        size_of::<PackedSourceRows>()
            + (self.rows - self.aliases) * size_of::<PublishedNode>()
            + (self.block_count() + self.target_words()) * size_of::<u64>()
    }

    pub(super) fn pack(
        self,
        draft: Vec<Option<PublishedNode>>,
    ) -> Result<Box<PackedSourceRows>, PublishedValueError> {
        if draft.len() != self.rows {
            return Err(PublishedValueError::Invalid("source alias row count"));
        }
        let mut rows = Vec::with_capacity(self.rows - self.aliases);
        let mut words = vec![0; self.block_count() + self.target_words()];
        let (blocks, targets) = words.split_at_mut(self.block_count());
        let mut aliases = 0;
        let mut block = 0;
        let rows_per_block = usize::from(self.rows_per_block);
        for (index, row) in draft.into_iter().enumerate() {
            let offset = index % rows_per_block;
            if offset == 0 {
                block = (aliases as u64) << rows_per_block;
            }
            let mut row = row.ok_or(PublishedValueError::Invalid("incomplete row"))?;
            match &mut row {
                PublishedNode::SourceArtifact(PublishedSourceArtifact(
                    SourceArtifactStorage::Local(anchor),
                )) => {
                    if aliases == self.aliases {
                        return Err(PublishedValueError::Invalid("source alias count"));
                    }
                    block |= 1 << offset;
                    self.targets.write(targets, aliases, index, *anchor);
                    aliases += 1;
                }
                _ => {
                    if rows.len() == self.rows - self.aliases {
                        return Err(PublishedValueError::Invalid("source alias row count"));
                    }
                    if let PublishedNode::SourceArtifact(PublishedSourceArtifact(
                        SourceArtifactStorage::Anchor { sealed, .. },
                    )) = &mut row
                    {
                        *sealed = true;
                    }
                    rows.push(row);
                }
            }
            if offset + 1 == rows_per_block || index + 1 == self.rows {
                blocks[index / rows_per_block] = block;
            }
        }
        if aliases != self.aliases || rows.len() != self.rows - aliases {
            return Err(PublishedValueError::Invalid("source alias layout"));
        }
        Ok(Box::new(PackedSourceRows {
            len: self.rows,
            rows_per_block: self.rows_per_block,
            target_start: self.block_count() as u16,
            targets: self.targets,
            rows: rows.into_boxed_slice(),
            words: words.into_boxed_slice(),
        }))
    }
}

#[derive(Debug, Allocative)]
pub(super) struct PackedSourceRows {
    len: usize,
    rows_per_block: u8,
    target_start: u16,
    targets: TargetEncoding,
    rows: Box<[PublishedNode]>,
    // Alias masks and prefix ranks precede the stream of encoded targets.
    words: Box<[u64]>,
}

impl PackedSourceRows {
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

    fn target(&self, ordinal: usize, index: usize) -> usize {
        self.targets.read(
            &self.words[usize::from(self.target_start)..],
            ordinal,
            index,
        )
    }

    pub(super) fn alias_target(&self, index: usize) -> Option<PublishedNodeId> {
        let (ordinal, alias) = self.position(index);
        alias.then(|| PublishedNodeId(self.target(ordinal, index) as u32))
    }

    pub(super) fn get(&self, index: usize) -> Option<&PublishedNode> {
        if index >= self.len {
            return None;
        }
        let (ordinal, alias) = self.position(index);
        if !alias {
            return self.rows.get(index - ordinal);
        }
        let anchor = self.target(ordinal, index);
        let (preceding, alias) = self.position(anchor);
        debug_assert!(
            !alias,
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
    let mut counts = SourceRowCounts::default();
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
    let packing = SourceAliasPacking::select(NODE_LIMIT, counts);
    // This sample is intentionally too sparse to pay for a full arena mask.
    assert!(packing.is_none());
    let encoding = counts.relative.encoding(true);
    assert_eq!(encoding.bits, 3);
    let mut words = vec![0; 4];
    for (ordinal, &(index, anchor)) in pairs.iter().enumerate() {
        encoding.write(&mut words, ordinal, index, anchor);
    }
    for (ordinal, &(index, anchor)) in pairs.iter().enumerate() {
        assert_eq!(encoding.read(&words, ordinal, index), anchor.index());
    }
}
