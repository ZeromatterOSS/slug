//! Compact ordered destinations in one word allocation.
use std::ops::Range;

use super::*;

const _: () = assert!(NODE_LIMIT <= 1 << u16::BITS);

/// Observed in the checked append and relocation loops that write the backing.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct EdgeOrdinals {
    max_node: u32,
    max_import: u32,
    imported: usize,
}

impl EdgeOrdinals {
    pub(super) fn observe(&mut self, edge: PublishedEdge) {
        let node = match edge {
            PublishedEdge::Local(node) => node,
            PublishedEdge::Imported { arena, node } => {
                self.imported += 1;
                self.max_import = self.max_import.max(arena.0);
                node
            }
        };
        self.max_node = self.max_node.max(node.0);
    }

    pub(super) fn layout(self, len: usize) -> EdgeWordLayout {
        let node_bits = ordinal_bits(self.max_node);
        let import_bits = if self.imported == 0 {
            0
        } else {
            ordinal_bits(self.max_import + 1)
        };
        let inline_imports = EdgeWordLayout::Interleaved {
            node_bits,
            import_bits,
        };
        if import_bits == 0 {
            return inline_imports;
        }
        let indexed = EdgeWordLayout::IndexedImports {
            node_bits,
            import_bits: ordinal_bits(self.max_import),
        };
        if inline_imports.record_count(len, self) <= indexed.record_count(len, self) {
            inline_imports
        } else {
            indexed
        }
    }
}

fn ordinal_bits(maximum: u32) -> u8 {
    (u32::BITS - maximum.leading_zeros()).max(1) as u8
}

fn lanes(bits: u8) -> usize {
    (u64::BITS / u32::from(bits)) as usize
}

#[derive(Debug, Clone, Copy, Allocative)]
pub(super) enum EdgeWordLayout {
    Interleaved { node_bits: u8, import_bits: u8 },
    IndexedImports { node_bits: u8, import_bits: u8 },
}

impl EdgeWordLayout {
    pub(super) fn record_count(self, len: usize, ordinals: EdgeOrdinals) -> usize {
        match self {
            Self::Interleaved {
                node_bits,
                import_bits,
            } => len.div_ceil(lanes(node_bits + import_bits)),
            Self::IndexedImports {
                node_bits,
                import_bits,
            } => {
                len.div_ceil(lanes(node_bits))
                    + len.div_ceil(PackedEdgeWords::GROUP)
                    + ordinals.imported.div_ceil(lanes(import_bits))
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
    const GROUP: usize = u32::BITS as usize;

    pub(super) fn pack_checked(
        edges: &[PublishedEdge],
        ordinals: EdgeOrdinals,
        layout: EdgeWordLayout,
    ) -> Self {
        const { assert!(EDGE_LIMIT <= u32::MAX as usize) };
        let len = edges.len();
        let mut words = vec![0; layout.record_count(len, ordinals)].into_boxed_slice();
        match layout {
            EdgeWordLayout::Interleaved {
                node_bits,
                import_bits,
            } => {
                let bits = node_bits + import_bits;
                for (word, chunk) in words.iter_mut().zip(edges.chunks(lanes(bits))) {
                    for (index, edge) in chunk.iter().copied().enumerate() {
                        let value = match edge {
                            PublishedEdge::Local(node) => u64::from(node.0),
                            PublishedEdge::Imported { arena, node } => {
                                // Zero denotes a local edge in the import lane.
                                u64::from(node.0) | (u64::from(arena.0 + 1) << node_bits)
                            }
                        };
                        *word |= value << (index as u32 * u32::from(bits));
                    }
                }
            }
            EdgeWordLayout::IndexedImports {
                node_bits,
                import_bits,
            } => {
                let (nodes, tail) = words.split_at_mut(len.div_ceil(lanes(node_bits)));
                let (groups, imports) = tail.split_at_mut(len.div_ceil(Self::GROUP));
                let mut next_import = 0;
                for (group, chunk) in edges.chunks(Self::GROUP).enumerate() {
                    let mut mask = 0u32;
                    let first_import = next_import;
                    for (lane, edge) in chunk.iter().copied().enumerate() {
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
                            group * Self::GROUP + lane,
                            node_bits,
                            u64::from(node.0),
                        );
                    }
                    groups[group] = ((first_import as u64) << u32::BITS) | u64::from(mask);
                }
                debug_assert_eq!(next_import, ordinals.imported);
            }
        }
        Self { words, len, layout }
    }

    fn write_lane(words: &mut [u64], index: usize, bits: u8, value: u64) {
        let lanes = lanes(bits);
        words[index / lanes] |= value << ((index % lanes) as u32 * u32::from(bits));
    }

    fn read_lane(words: &[u64], index: usize, bits: u8) -> u64 {
        let lanes = lanes(bits);
        let word = words[index / lanes] >> ((index % lanes) as u32 * u32::from(bits));
        word & ((1 << bits) - 1)
    }

    fn get(&self, index: usize) -> PublishedEdge {
        match self.layout {
            EdgeWordLayout::Interleaved {
                node_bits,
                import_bits,
            } => {
                let lane = Self::read_lane(&self.words, index, node_bits + import_bits);
                let node = PublishedNodeId((lane & ((1 << node_bits) - 1)) as u32);
                match ((lane >> node_bits) as u32).checked_sub(1) {
                    Some(arena) => PublishedEdge::Imported {
                        arena: PublishedImportId(arena),
                        node,
                    },
                    None => PublishedEdge::Local(node),
                }
            }
            EdgeWordLayout::IndexedImports {
                node_bits,
                import_bits,
            } => {
                let node = PublishedNodeId(Self::read_lane(&self.words, index, node_bits) as u32);
                let group_start = self.len.div_ceil(lanes(node_bits));
                let group = self.words[group_start + index / Self::GROUP];
                let mask = group as u32;
                let bit = 1u32 << (index % Self::GROUP);
                if mask & bit == 0 {
                    return PublishedEdge::Local(node);
                }
                let first_import = (group >> u32::BITS) as usize;
                let rank = (mask & (bit - 1)).count_ones() as usize;
                let imports = &self.words[group_start + self.len.div_ceil(Self::GROUP)..];
                PublishedEdge::Imported {
                    arena: PublishedImportId(Self::read_lane(
                        imports,
                        first_import + rank,
                        import_bits,
                    ) as u32),
                    node,
                }
            }
        }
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
    let mut ordinals = EdgeOrdinals::default();
    for edge in edges {
        ordinals.observe(edge);
    }
    let layout = ordinals.layout(edges.len());
    assert!(matches!(layout, EdgeWordLayout::IndexedImports { .. }));
    let packed = PackedEdgeWords::pack_checked(&edges, ordinals, layout);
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
