//! Ordered arena backing with four local or two mixed destinations per word.
use std::ops::Range;

use super::*;

const _: () = assert!(NODE_LIMIT <= 1 << u16::BITS);

#[derive(Debug, Clone, Copy, Allocative)]
pub(super) enum EdgeWordLayout {
    Local,
    Mixed,
}

impl EdgeWordLayout {
    pub(super) fn lane_bits(self) -> u32 {
        match self {
            Self::Local => u16::BITS,
            Self::Mixed => u32::BITS,
        }
    }

    pub(super) fn lanes(self) -> usize {
        (u64::BITS / self.lane_bits()) as usize
    }

    pub(super) fn encode(self, edge: PublishedEdge) -> Result<u64, PublishedValueError> {
        match edge {
            PublishedEdge::Local(node) => Ok(u64::from(node.0)),
            PublishedEdge::Imported { arena, node } if matches!(self, Self::Mixed) => {
                // Zero in the arena lane denotes a local node. Mixed packing
                // is enabled only when all import IDs fit with this offset.
                let arena = u16::try_from(arena.0 + 1)
                    .map_err(|_| PublishedValueError::Invalid("mixed edge import"))?;
                Ok(u64::from(node.0) | (u64::from(arena) << u16::BITS))
            }
            PublishedEdge::Imported { .. } => {
                Err(PublishedValueError::Invalid("local edge backing"))
            }
        }
    }

    fn decode(self, lane: u64) -> PublishedEdge {
        let node = PublishedNodeId((lane as u16).into());
        if matches!(self, Self::Mixed)
            && let Some(arena) = ((lane as u32) >> u16::BITS).checked_sub(1)
        {
            return PublishedEdge::Imported {
                arena: PublishedImportId(arena),
                node,
            };
        }
        PublishedEdge::Local(node)
    }
}

#[test]
fn packed_lanes_preserve_the_node_and_import_limits() {
    let node = PublishedNodeId::new(NODE_LIMIT - 1).unwrap();
    let local = PublishedEdge::Local(node);
    for layout in [EdgeWordLayout::Local, EdgeWordLayout::Mixed] {
        assert_eq!(layout.decode(layout.encode(local).unwrap()), local);
    }
    let layout = EdgeWordLayout::Mixed;
    let imported = PublishedEdge::Imported {
        arena: PublishedImportId::new(u16::MAX as usize - 1).unwrap(),
        node,
    };
    assert_eq!(layout.decode(layout.encode(imported).unwrap()), imported);
    assert!(
        layout
            .encode(PublishedEdge::Imported {
                arena: PublishedImportId::new(u16::MAX as usize).unwrap(),
                node,
            })
            .is_err()
    );
}

#[derive(Debug, Allocative)]
pub(super) struct PackedEdgeWords {
    pub(super) words: Box<[u64]>,
    pub(super) len: usize,
    pub(super) layout: EdgeWordLayout,
}

#[derive(Debug, Allocative)]
pub(super) enum ArenaEdges {
    Stored(Box<[PublishedEdge]>),
    Packed(PackedEdgeWords),
}

impl ArenaEdges {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Stored(edges) => edges.len(),
            Self::Packed(edges) => edges.len,
        }
    }

    pub(super) fn resolve(&self, range: PublishedEdgeRange) -> Option<PublishedEdges<'_>> {
        match self {
            Self::Stored(edges) => range.resolve(edges),
            Self::Packed(edges) => {
                if let Some(inline) = range.inline() {
                    return Some(inline);
                }
                let span = range.bounds()?;
                (span.end <= edges.len).then(|| PublishedEdges(EdgeStorage::Packed { edges, span }))
            }
        }
    }
}

/// An ordered edge range that decodes destinations on demand without allocation.
#[derive(Debug)]
pub struct PublishedEdges<'a>(EdgeStorage<'a>);

#[derive(Debug)]
enum EdgeStorage<'a> {
    Stored(&'a [PublishedEdge]),
    Inline {
        bits: u64,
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

    pub(super) fn inline(bits: u64, len: usize) -> Self {
        Self(EdgeStorage::Inline { bits, len })
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            EdgeStorage::Stored(edges) => edges.len(),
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
            EdgeStorage::Inline { bits, len } => (index < *len)
                .then(|| PublishedEdge::Local(PublishedEdgeRange::inline_node(*bits, index))),
            EdgeStorage::Packed { edges, span } => (index < span.len()).then(|| {
                let index = span.start + index;
                let lanes = edges.layout.lanes();
                let word = edges.words[index / lanes];
                let shift = (index % lanes) as u32 * edges.layout.lane_bits();
                edges.layout.decode(word >> shift)
            }),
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
