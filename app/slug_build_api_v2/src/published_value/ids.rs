use allocative::Allocative;
use dupe::Dupe;

use super::PublishedEdges;
use super::PublishedValueError;

macro_rules! id {
    ($name:ident, $limit:expr) => {
        #[derive(Debug, Clone, Copy, Dupe, Eq, PartialEq, Hash, Allocative)]
        pub struct $name(pub(super) u32);
        impl $name {
            pub fn new(index: usize) -> Result<Self, PublishedValueError> {
                if index >= $limit {
                    return Err(PublishedValueError::Limit(stringify!($name)));
                }
                Ok(Self(index as u32))
            }
            pub fn index(self) -> usize {
                self.0 as usize
            }
        }
    };
}
id!(PublishedNodeId, super::NODE_LIMIT);
id!(PublishedImportId, super::NODE_LIMIT);
id!(PublishedRootSlot, super::NODE_LIMIT);
#[derive(Debug, Clone, Copy, Dupe, Eq, PartialEq, Hash, Allocative)]
pub enum PublishedEdge {
    Local(PublishedNodeId),
    Imported {
        arena: PublishedImportId,
        node: PublishedNodeId,
    },
}
#[derive(Debug, Clone, Copy, Dupe, Eq, PartialEq, Allocative)]
pub struct PublishedEdgeRange {
    pub(super) start: u32,
    pub(super) len: u32,
}

impl PublishedEdgeRange {
    // The high nibble of a backing length is vacant under the edge limit.
    // Inline descriptors use that nibble for the tag and count, followed by
    // four 15-bit node ordinals in the remaining bits.
    const INLINE_NODE_BITS: u32 = 15;
    const INLINE_LENGTH_SHIFT: u32 = 28;
    const INLINE_TAG: u32 = 8;
    pub(super) const INLINE_MAX: usize = 4;
    const INLINE_NODE_MASK: u64 = (1 << Self::INLINE_NODE_BITS) - 1;

    /// Four local destinations fit in the existing range descriptor. Longer,
    /// imported, and high-numbered edges use the ordinary backing array.
    pub(super) fn pack_local(edges: &[PublishedEdge]) -> Option<Self> {
        if !(1..=Self::INLINE_MAX).contains(&edges.len()) {
            return None;
        }
        let mut bits = 0;
        for (index, edge) in edges.iter().enumerate() {
            let PublishedEdge::Local(node) = *edge else {
                return None;
            };
            let node = u64::from(node.0);
            if node > Self::INLINE_NODE_MASK {
                return None;
            }
            bits |= node << (index as u32 * Self::INLINE_NODE_BITS);
        }
        Some(Self {
            start: bits as u32,
            len: (bits >> 32) as u32
                | ((Self::INLINE_TAG + edges.len() as u32) << Self::INLINE_LENGTH_SHIFT),
        })
    }

    pub(super) fn inline_len(self) -> usize {
        let tag = self.len >> Self::INLINE_LENGTH_SHIFT;
        let len = tag.saturating_sub(Self::INLINE_TAG) as usize;
        if len <= Self::INLINE_MAX { len } else { 0 }
    }

    pub(super) fn inline(self) -> Option<PublishedEdges<'static>> {
        let len = self.inline_len();
        let bits = u64::from(self.start) | (u64::from(self.len) << 32);
        (len != 0).then(|| PublishedEdges::inline(bits, len))
    }

    pub(super) fn inline_node(bits: u64, index: usize) -> PublishedNodeId {
        let node = (bits >> (index as u32 * Self::INLINE_NODE_BITS)) & Self::INLINE_NODE_MASK;
        PublishedNodeId(node as u32)
    }

    pub(super) fn bounds(self) -> Option<std::ops::Range<usize>> {
        let start = self.start as usize;
        Some(start..start.checked_add(self.len as usize)?)
    }

    pub(super) fn resolve(self, stored: &[PublishedEdge]) -> Option<PublishedEdges<'_>> {
        if let Some(inline) = self.inline() {
            return Some(inline);
        }
        Some(PublishedEdges::stored(stored.get(self.bounds()?)?))
    }
}

const _: () = assert!(super::EDGE_LIMIT < (1 << PublishedEdgeRange::INLINE_LENGTH_SHIFT));
