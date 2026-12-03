//! Packed local source-artifact aliases with independent logical row IDs.

use std::mem::size_of;

use super::*;

const ROWS_PER_BLOCK: usize = (u64::BITS - u16::BITS) as usize;
const _: () = assert!(NODE_LIMIT <= 1 << u16::BITS);

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SourceRowCounts {
    anchors: usize,
    aliases: usize,
    largest_target: u32,
}

impl SourceRowCounts {
    pub(super) fn observe(&mut self, row: &PublishedNode) {
        if let PublishedNode::SourceArtifact(artifact) = row {
            match artifact.0 {
                SourceArtifactStorage::Anchor { .. } => self.anchors += 1,
                SourceArtifactStorage::Local(anchor) => {
                    self.aliases += 1;
                    self.largest_target = self.largest_target.max(anchor.0);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct SourceAliasPacking {
    rows: usize,
    counts: SourceRowCounts,
    target_bits: u32,
}

impl SourceAliasPacking {
    pub(super) fn select(rows: usize, counts: SourceRowCounts) -> Option<Self> {
        debug_assert!(counts.anchors + counts.aliases <= rows && rows <= NODE_LIMIT);
        let target_bits = (u32::BITS - counts.largest_target.leading_zeros()).max(1);
        let packing = Self {
            rows,
            counts,
            target_bits,
        };
        (counts.aliases > packing.records()).then_some(packing)
    }

    fn block_count(self) -> usize {
        self.rows.div_ceil(ROWS_PER_BLOCK)
    }

    fn targets_per_word(self) -> usize {
        (u64::BITS / self.target_bits) as usize
    }

    fn target_words(self) -> usize {
        self.counts.aliases.div_ceil(self.targets_per_word())
    }

    fn records(self) -> usize {
        1 + self.counts.anchors + self.block_count() + self.target_words()
    }

    pub(super) fn saved_records(self) -> usize {
        self.counts.aliases - self.records()
    }

    pub(super) fn bytes(self) -> usize {
        size_of::<PackedSourceRows>()
            + (self.rows - self.counts.aliases + self.counts.anchors) * size_of::<PublishedNode>()
            + (self.block_count() + self.target_words()) * size_of::<u64>()
    }

    pub(super) fn pack(
        self,
        draft: Vec<Option<PublishedNode>>,
    ) -> Result<Box<PackedSourceRows>, PublishedValueError> {
        if draft.len() != self.rows {
            return Err(PublishedValueError::Invalid("source alias row count"));
        }
        let mut rows = Vec::with_capacity(self.rows - self.counts.aliases);
        let mut representatives = Vec::with_capacity(self.counts.anchors);
        let mut blocks = Vec::with_capacity(self.block_count());
        let mut targets = Vec::with_capacity(self.target_words());
        let mut aliases = 0;
        let mut block = 0;
        let mut target_word = 0;
        let target_lanes = self.targets_per_word();
        for (index, row) in draft.into_iter().enumerate() {
            let offset = index % ROWS_PER_BLOCK;
            if offset == 0 {
                block = (aliases as u64) << ROWS_PER_BLOCK;
            }
            let mut row = row.ok_or(PublishedValueError::Invalid("incomplete row"))?;
            match &mut row {
                PublishedNode::SourceArtifact(PublishedSourceArtifact(
                    SourceArtifactStorage::Local(anchor),
                )) => {
                    if aliases == self.counts.aliases {
                        return Err(PublishedValueError::Invalid("source alias count"));
                    }
                    block |= 1 << offset;
                    target_word |=
                        u64::from(anchor.0) << ((aliases % target_lanes) as u32 * self.target_bits);
                    aliases += 1;
                    if aliases % target_lanes == 0 {
                        targets.push(std::mem::take(&mut target_word));
                    }
                }
                _ => {
                    if rows.len() == self.rows - self.counts.aliases {
                        return Err(PublishedValueError::Invalid("source alias row count"));
                    }
                    if let PublishedNode::SourceArtifact(PublishedSourceArtifact(
                        SourceArtifactStorage::Anchor { packed_alias, .. },
                    )) = &mut row
                    {
                        if representatives.len() == self.counts.anchors {
                            return Err(PublishedValueError::Invalid("source anchor count"));
                        }
                        *packed_alias = representatives.len() as u16;
                        representatives.push(PublishedNode::SourceArtifact(
                            PublishedSourceArtifact(SourceArtifactStorage::Local(PublishedNodeId(
                                index as u32,
                            ))),
                        ));
                    }
                    rows.push(row);
                }
            }
            if offset + 1 == ROWS_PER_BLOCK || index + 1 == self.rows {
                blocks.push(block);
            }
        }
        if aliases % target_lanes != 0 {
            targets.push(target_word);
        }
        if aliases != self.counts.aliases || representatives.len() != self.counts.anchors {
            return Err(PublishedValueError::Invalid("source alias layout"));
        }
        Ok(Box::new(PackedSourceRows {
            len: self.rows,
            target_bits: self.target_bits,
            rows: rows.into_boxed_slice(),
            representatives: representatives.into_boxed_slice(),
            blocks: blocks.into_boxed_slice(),
            targets: targets.into_boxed_slice(),
        }))
    }
}

#[derive(Debug, Allocative)]
pub(super) struct PackedSourceRows {
    len: usize,
    target_bits: u32,
    rows: Box<[PublishedNode]>,
    // One exact Local descriptor for each anchor. Logical rows can share
    // this descriptor while retaining their own slots and identities.
    representatives: Box<[PublishedNode]>,
    // Each block stores its alias mask and the number of preceding aliases.
    blocks: Box<[u64]>,
    targets: Box<[u64]>,
}

impl PackedSourceRows {
    pub(super) fn len(&self) -> usize {
        self.len
    }

    fn position(&self, index: usize) -> (usize, bool) {
        let block = self.blocks[index / ROWS_PER_BLOCK];
        let bit = 1 << (index % ROWS_PER_BLOCK);
        let preceding = (block >> ROWS_PER_BLOCK) as usize;
        (
            preceding + (block & (bit - 1)).count_ones() as usize,
            block & bit != 0,
        )
    }

    fn target(&self, ordinal: usize) -> usize {
        let lanes = (u64::BITS / self.target_bits) as usize;
        let shift = (ordinal % lanes) as u32 * self.target_bits;
        let word = self.targets[ordinal / lanes];
        ((word >> shift) & ((1 << self.target_bits) - 1)) as usize
    }

    pub(super) fn get(&self, index: usize) -> Option<&PublishedNode> {
        if index >= self.len {
            return None;
        }
        let (ordinal, alias) = self.position(index);
        if !alias {
            return self.rows.get(index - ordinal);
        }
        let anchor = self.target(ordinal);
        let (preceding, alias) = self.position(anchor);
        debug_assert!(
            !alias,
            "a source alias directly addresses its checked anchor"
        );
        let PublishedNode::SourceArtifact(PublishedSourceArtifact(SourceArtifactStorage::Anchor {
            packed_alias,
            ..
        })) = self.rows.get(anchor - preceding)?
        else {
            return None;
        };
        self.representatives.get(usize::from(*packed_alias))
    }
}
