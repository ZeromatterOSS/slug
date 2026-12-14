//! Successor indexes are implicit when each child array is referenced in slot order.
use std::mem::size_of_val;
use std::ops::Range;

use super::DenseSuccessor;

#[derive(Debug, allocative::Allocative)]
pub(super) enum DenseSuccessors {
    Explicit(Box<[DenseSuccessor]>),
    Leaves(u32),
    External(u32),
    Interleaved { len: u32, blocks: Box<[LeafMask]> },
}

#[derive(Debug, allocative::Allocative)]
pub(super) struct LeafMask {
    mask: u64,
    leaves_before: u32,
}

const BLOCK_LEN: usize = u64::BITS as usize;

impl DenseSuccessors {
    pub(super) fn new(entries: Vec<DenseSuccessor>) -> Self {
        let mut leaves = 0;
        let mut external = 0;
        for entry in &entries {
            match *entry {
                DenseSuccessor::Leaf(index) if index == leaves => leaves += 1,
                DenseSuccessor::External(index) if index == external => external += 1,
                _ => return Self::Explicit(entries.into_boxed_slice()),
            }
        }
        if external == 0 {
            return Self::Leaves(leaves);
        }
        if leaves == 0 {
            return Self::External(external);
        }
        let len = leaves + external;
        let count = entries.len().div_ceil(BLOCK_LEN);
        if count * std::mem::size_of::<LeafMask>() >= size_of_val(entries.as_slice()) {
            return Self::Explicit(entries.into_boxed_slice());
        }
        // The original indexes have already validated the two independent
        // sequences. A bit and the block's prefix rank recover either index.
        let mut blocks = Vec::with_capacity(count);
        let mut leaves_before = 0;
        for group in entries.chunks(BLOCK_LEN) {
            let mut mask = 0;
            for (offset, entry) in group.iter().enumerate() {
                if matches!(entry, DenseSuccessor::Leaf(_)) {
                    mask |= 1 << offset;
                }
            }
            blocks.push(LeafMask {
                mask,
                leaves_before,
            });
            leaves_before += mask.count_ones();
        }
        Self::Interleaved {
            len,
            blocks: blocks.into_boxed_slice(),
        }
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Self::Explicit(entries) => entries.len(),
            Self::Leaves(len) | Self::External(len) | Self::Interleaved { len, .. } => {
                *len as usize
            }
        }
    }

    pub(super) fn retained_records(&self) -> usize {
        match self {
            Self::Explicit(entries) => entries.len(),
            Self::Leaves(_) | Self::External(_) => 0,
            Self::Interleaved { blocks, .. } => blocks.len(),
        }
    }

    pub(super) fn retained_bytes(&self) -> usize {
        match self {
            Self::Explicit(entries) => size_of_val(entries.as_ref()),
            Self::Leaves(_) | Self::External(_) => 0,
            Self::Interleaved { blocks, .. } => size_of_val(blocks.as_ref()),
        }
    }

    /// Borrow the existing block cursor. Iterating a block's indices reads
    /// the mask, so the caller can pay for that read before entering it.
    pub(super) fn interleaved_external_blocks(
        &self,
        range: Range<usize>,
    ) -> Option<impl Iterator<Item = impl Iterator<Item = usize> + '_> + '_> {
        let Self::Interleaved { blocks, .. } = self else {
            return None;
        };
        debug_assert!(range.end <= self.len());
        let first = range.start / BLOCK_LEN;
        let end = if range.is_empty() {
            first
        } else {
            range.end.div_ceil(BLOCK_LEN)
        };
        Some(
            blocks[first..end]
                .iter()
                .enumerate()
                .map(move |(index, block)| {
                    let base = (first + index) * BLOCK_LEN;
                    let low = range.start.saturating_sub(base);
                    let high = (range.end - base).min(BLOCK_LEN);
                    let mut unread = None;
                    std::iter::from_fn(move || {
                        let pending = unread.get_or_insert_with(|| {
                            !block.mask & (u64::MAX << low) & (u64::MAX >> (BLOCK_LEN - high))
                        });
                        if *pending == 0 {
                            return None;
                        }
                        let offset = pending.trailing_zeros() as usize;
                        *pending &= *pending - 1;
                        let earlier_leaves = block.leaves_before as usize
                            + (block.mask & ((1u64 << offset) - 1)).count_ones() as usize;
                        Some(base + offset - earlier_leaves)
                    })
                }),
        )
    }

    pub(super) fn at(&self, index: usize) -> DenseSuccessor {
        debug_assert!(index < self.len());
        match self {
            Self::Explicit(entries) => entries[index],
            Self::Leaves(_) => DenseSuccessor::Leaf(index as u32),
            Self::External(_) => DenseSuccessor::External(index as u32),
            Self::Interleaved { blocks, .. } => {
                let block = &blocks[index / BLOCK_LEN];
                let bit = 1u64 << (index % BLOCK_LEN);
                let leaves_before = block.leaves_before + (block.mask & (bit - 1)).count_ones();
                if block.mask & bit != 0 {
                    DenseSuccessor::Leaf(leaves_before)
                } else {
                    DenseSuccessor::External(index as u32 - leaves_before)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successor_storage_keeps_ordinals_and_explicit_aliases() {
        let mut leaves = 0;
        let mut external = 0;
        let mixed: Vec<_> = (0..131)
            .map(|index| {
                if index % 3 == 0 {
                    let next = DenseSuccessor::Leaf(leaves);
                    leaves += 1;
                    next
                } else {
                    let next = DenseSuccessor::External(external);
                    external += 1;
                    next
                }
            })
            .collect();
        let interleaved = DenseSuccessors::new(mixed.clone());
        for span in [3..3, 4..61, 61..130, 64..128, 0..131] {
            let expected = mixed[span.clone()].iter().filter_map(|entry| match *entry {
                DenseSuccessor::External(slot) => Some(slot as usize),
                _ => None,
            });
            let actual = interleaved
                .interleaved_external_blocks(span)
                .unwrap()
                .flatten();
            assert!(actual.eq(expected));
        }
        for explicit in [
            vec![DenseSuccessor::Leaf(0), DenseSuccessor::Local(0)],
            vec![DenseSuccessor::External(0), DenseSuccessor::External(0)],
        ] {
            let explicit = DenseSuccessors::new(explicit);
            assert!(explicit.interleaved_external_blocks(0..2).is_none());
        }

        for (entries, records) in [
            (vec![], 0),
            (vec![DenseSuccessor::Leaf(0), DenseSuccessor::Leaf(1)], 0),
            (
                vec![DenseSuccessor::External(0), DenseSuccessor::External(1)],
                0,
            ),
            (mixed, 3),
            (
                vec![DenseSuccessor::External(0), DenseSuccessor::External(0)],
                2,
            ),
            (vec![DenseSuccessor::Leaf(0), DenseSuccessor::Local(0)], 2),
        ] {
            let stored = DenseSuccessors::new(entries.clone());
            assert_eq!(stored.retained_records(), records);
            assert_eq!(stored.len(), entries.len());
            assert!((0..stored.len()).map(|index| stored.at(index)).eq(entries));
        }
    }
}
