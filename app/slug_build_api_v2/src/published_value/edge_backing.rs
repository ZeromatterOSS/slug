//! Compact ordered destinations in one word allocation.
use std::ops::Range;

use super::*;

const _: () = assert!(NODE_LIMIT <= 1 << u16::BITS);

#[derive(Debug, Clone, Copy, Allocative)]
pub(super) enum EdgeWordLayout {
    Local,
    MixedLanes,
    IndexedImports,
}

impl EdgeWordLayout {
    pub(super) fn select(len: usize, imported: usize, import_count: usize) -> Self {
        if imported == 0 {
            Self::Local
        } else if import_count <= u16::MAX as usize
            && Self::MixedLanes.record_count(len, imported)
                <= Self::IndexedImports.record_count(len, imported)
        {
            Self::MixedLanes
        } else {
            Self::IndexedImports
        }
    }

    pub(super) fn record_count(self, len: usize, imported: usize) -> usize {
        let nodes = len.div_ceil(PackedEdgeWords::LANES);
        match self {
            Self::Local => nodes,
            Self::MixedLanes => len.div_ceil(2),
            Self::IndexedImports => {
                nodes
                    + len.div_ceil(PackedEdgeWords::GROUP)
                    + imported.div_ceil(PackedEdgeWords::LANES)
            }
        }
    }
}

#[derive(Debug, Allocative)]
pub(super) struct PackedEdgeWords {
    pub(super) words: Box<[u64]>,
    pub(super) len: usize,
    pub(super) layout: EdgeWordLayout,
}

impl PackedEdgeWords {
    const LANES: usize = (u64::BITS / u16::BITS) as usize;
    const GROUP: usize = u32::BITS as usize;

    pub(super) fn pack_checked(
        edges: &[PublishedEdge],
        imported: usize,
        layout: EdgeWordLayout,
    ) -> Self {
        const { assert!(EDGE_LIMIT <= u32::MAX as usize) };
        let len = edges.len();
        let words = match layout {
            EdgeWordLayout::Local => edges
                .chunks(Self::LANES)
                .map(|chunk| {
                    let mut word = 0;
                    for (lane, &edge) in chunk.iter().enumerate() {
                        let PublishedEdge::Local(node) = edge else {
                            unreachable!("checked local backing");
                        };
                        word |= u64::from(node.0) << (lane as u32 * u16::BITS);
                    }
                    word
                })
                .collect(),
            EdgeWordLayout::MixedLanes => edges
                .chunks(2)
                .map(|chunk| {
                    let mut word = 0;
                    for (lane, &edge) in chunk.iter().enumerate() {
                        let bits = match edge {
                            PublishedEdge::Local(node) => node.0,
                            PublishedEdge::Imported { arena, node } => {
                                // Zero denotes a local edge. Selection guarantees
                                // room for the offset on every valid import ID.
                                node.0 | ((arena.0 + 1) << u16::BITS)
                            }
                        };
                        word |= u64::from(bits) << (lane as u32 * u32::BITS);
                    }
                    word
                })
                .collect(),
            EdgeWordLayout::IndexedImports => Self::pack_indexed(edges, imported),
        };
        Self { words, len, layout }
    }

    fn pack_indexed(edges: &[PublishedEdge], imported: usize) -> Box<[u64]> {
        let len = edges.len();
        let mut words =
            vec![0; EdgeWordLayout::IndexedImports.record_count(len, imported)].into_boxed_slice();
        let (nodes, tail) = words.split_at_mut(len.div_ceil(Self::LANES));
        let (groups, imports) = tail.split_at_mut(len.div_ceil(Self::GROUP));
        let mut next_import = 0;
        for (group, chunk) in edges.chunks(Self::GROUP).enumerate() {
            let mut mask = 0u32;
            let first_import = next_import;
            for (lane, edge) in chunk.iter().enumerate() {
                let node = match *edge {
                    PublishedEdge::Local(node) => node,
                    PublishedEdge::Imported { arena, node } => {
                        mask |= 1 << lane;
                        Self::write_lane(imports, next_import, arena.0);
                        next_import += 1;
                        node
                    }
                };
                Self::write_lane(nodes, group * Self::GROUP + lane, node.0);
            }
            // Prefix and mask resolve any imported edge by rank in its
            // group. The node and import lanes both retain all 16 bits.
            groups[group] = ((first_import as u64) << u32::BITS) | u64::from(mask);
        }
        debug_assert_eq!(next_import, imported);
        words
    }

    fn write_lane(words: &mut [u64], index: usize, lane: u32) {
        let shift = (index % Self::LANES) as u32 * u16::BITS;
        words[index / Self::LANES] |= u64::from(lane) << shift;
    }

    fn read_lane(words: &[u64], index: usize) -> u32 {
        let shift = (index % Self::LANES) as u32 * u16::BITS;
        u32::from((words[index / Self::LANES] >> shift) as u16)
    }

    fn get(&self, index: usize) -> PublishedEdge {
        if matches!(self.layout, EdgeWordLayout::MixedLanes) {
            let lane = (self.words[index / 2] >> (index % 2 * u32::BITS as usize)) as u32;
            let node = PublishedNodeId(u32::from(lane as u16));
            return match (lane >> u16::BITS).checked_sub(1) {
                Some(arena) => PublishedEdge::Imported {
                    arena: PublishedImportId(arena),
                    node,
                },
                None => PublishedEdge::Local(node),
            };
        }
        let node = PublishedNodeId(Self::read_lane(&self.words, index));
        if matches!(self.layout, EdgeWordLayout::IndexedImports) {
            let group_start = self.len.div_ceil(Self::LANES);
            let group = self.words[group_start + index / Self::GROUP];
            let mask = group as u32;
            let bit = 1u32 << (index % Self::GROUP);
            if mask & bit != 0 {
                let first_import = (group >> u32::BITS) as usize;
                let rank = (mask & (bit - 1)).count_ones() as usize;
                let imports = &self.words[group_start + self.len.div_ceil(Self::GROUP)..];
                return PublishedEdge::Imported {
                    arena: PublishedImportId(Self::read_lane(imports, first_import + rank)),
                    node,
                };
            }
        }
        PublishedEdge::Local(node)
    }
}

#[test]
fn packed_lanes_preserve_the_full_ids_and_import_rank_across_groups() {
    let node = PublishedNodeId::new(NODE_LIMIT - 1).unwrap();
    let local = PublishedEdge::Local(node);
    let mut edges = [local; 78];
    for (index, arena) in [(0, 0), (31, 1), (32, 2), (33, 3), (74, NODE_LIMIT - 1)] {
        edges[index] = PublishedEdge::Imported {
            arena: PublishedImportId::new(arena).unwrap(),
            node,
        };
    }
    let layout = EdgeWordLayout::select(edges.len(), 5, NODE_LIMIT);
    assert!(matches!(layout, EdgeWordLayout::IndexedImports));
    let packed = PackedEdgeWords::pack_checked(&edges, 5, layout);
    assert_eq!(packed.words.len(), 25);
    assert!((0..edges.len()).map(|index| packed.get(index)).eq(edges));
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
