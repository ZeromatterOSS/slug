//! Successor indexes are implicit when each child array is referenced in slot order.
use std::mem::size_of_val;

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
        let mixed = (0..131)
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
