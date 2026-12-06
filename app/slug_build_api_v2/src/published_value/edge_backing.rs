//! Compact ordered destinations in one word allocation.
use std::ops::Range;

use super::ids::EdgeRun;
use super::ids::SharedArenaEdges;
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

    pub(super) fn interleaved_widths(self) -> (u8, u8) {
        let node_bits = ordinal_bits(self.max_node);
        let import_bits = if self.imported == 0 {
            0
        } else {
            ordinal_bits(self.max_import + 1)
        };
        (node_bits, import_bits)
    }

    pub(super) fn layout(self, len: usize) -> EdgeWordLayout {
        let (node_bits, import_bits) = self.interleaved_widths();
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
            // The prefix is the number of earlier imports. Leave the rest of
            // the word for the local/import mask.
            group_bits: u64::BITS as u8 - ordinal_bits((self.imported - 1) as u32),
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

fn words_for_bits(len: usize, bits: u8) -> usize {
    (len * usize::from(bits)).div_ceil(u64::BITS as usize)
}

#[derive(Debug, Clone, Copy, Allocative)]
pub(super) enum EdgeWordLayout {
    Interleaved {
        node_bits: u8,
        import_bits: u8,
    },
    IndexedImports {
        node_bits: u8,
        import_bits: u8,
        group_bits: u8,
    },
}

impl EdgeWordLayout {
    pub(super) fn record_count(self, len: usize, ordinals: EdgeOrdinals) -> usize {
        match self {
            Self::Interleaved {
                node_bits,
                import_bits,
            } => words_for_bits(len, node_bits + import_bits),
            Self::IndexedImports {
                node_bits,
                import_bits,
                group_bits,
            } => {
                words_for_bits(len, node_bits)
                    + len.div_ceil(usize::from(group_bits))
                    + words_for_bits(ordinals.imported, import_bits)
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
                for (index, edge) in edges.iter().copied().enumerate() {
                    let value = match edge {
                        PublishedEdge::Local(node) => u64::from(node.0),
                        PublishedEdge::Imported { arena, node } => {
                            // Zero denotes a local edge in the import lane.
                            u64::from(node.0) | (u64::from(arena.0 + 1) << node_bits)
                        }
                    };
                    Self::write_lane(&mut words, index, bits, value);
                }
            }
            EdgeWordLayout::IndexedImports {
                node_bits,
                import_bits,
                group_bits,
            } => {
                let group_len = usize::from(group_bits);
                let (nodes, tail) = words.split_at_mut(words_for_bits(len, node_bits));
                let (groups, imports) = tail.split_at_mut(len.div_ceil(group_len));
                let mut next_import = 0;
                for (group, chunk) in edges.chunks(group_len).enumerate() {
                    let mut mask = 0u64;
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
                            group * group_len + lane,
                            node_bits,
                            u64::from(node.0),
                        );
                    }
                    groups[group] = if mask == 0 {
                        0
                    } else {
                        ((first_import as u64) << group_bits) | mask
                    };
                }
                debug_assert_eq!(next_import, ordinals.imported);
            }
        }
        Self { words, len, layout }
    }

    fn write_lane(words: &mut [u64], index: usize, bits: u8, value: u64) {
        Self::write_bits(words, index * usize::from(bits), bits, value);
    }

    pub(super) fn write_bits(words: &mut [u64], offset: usize, bits: u8, value: u64) {
        let word = offset / u64::BITS as usize;
        let shift = (offset % u64::BITS as usize) as u32;
        words[word] |= value << shift;
        if shift + u32::from(bits) > u64::BITS {
            words[word + 1] |= value >> (u64::BITS - shift);
        }
    }

    pub(super) fn read_lane(words: &[u64], index: usize, bits: u8) -> u64 {
        Self::read_bits(words, index * usize::from(bits), bits)
    }

    pub(super) fn read_bits(words: &[u64], offset: usize, bits: u8) -> u64 {
        let word = offset / u64::BITS as usize;
        let shift = (offset % u64::BITS as usize) as u32;
        let mut value = words[word] >> shift;
        if shift + u32::from(bits) > u64::BITS {
            value |= words[word + 1] << (u64::BITS - shift);
        }
        value & ((1 << bits) - 1)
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
                group_bits,
            } => {
                let group_len = usize::from(group_bits);
                let node = PublishedNodeId(Self::read_lane(&self.words, index, node_bits) as u32);
                let group_start = words_for_bits(self.len, node_bits);
                let group = self.words[group_start + index / group_len];
                let bit = 1u64 << (index % group_len);
                if group & bit == 0 {
                    return PublishedEdge::Local(node);
                }
                let first_import = (group >> group_bits) as usize;
                let rank = (group & (bit - 1)).count_ones() as usize;
                let imports = &self.words[group_start + self.len.div_ceil(group_len)..];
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
fn inline_ranges_keep_high_imports_and_use_all_short_count_tags() {
    let local = PublishedEdge::Local(PublishedNodeId(19));
    let imported = PublishedEdge::Imported {
        arena: PublishedImportId(4),
        node: PublishedNodeId(7),
    };
    let highest = PublishedEdge::Imported {
        arena: PublishedImportId::new(NODE_LIMIT - 1).unwrap(),
        node: PublishedNodeId::new(NODE_LIMIT - 1).unwrap(),
    };
    for edges in [
        &[highest][..],
        &[local, imported, local, imported, local, imported][..],
        &[PublishedEdge::Local(PublishedNodeId(1)); 8][..],
    ] {
        let range = PublishedEdgeRange::pack_inline(edges).unwrap();
        assert_eq!(range.inline_len(), edges.len());
        assert!(range.bounds().is_none());
        let decoded = range.inline().unwrap();
        assert!(decoded.iter().eq(edges.iter().copied()));
        assert_eq!(decoded.get(edges.len()), None);
    }
    assert!(PublishedEdgeRange::pack_inline(&[highest, local]).is_none());
}

#[test]
fn inline_stride_keeps_the_full_import_ordinal_and_reverse_order() {
    let arena = PublishedImportId::new(NODE_LIMIT - 1).unwrap();
    let descending =
        [u16::MAX, u16::MAX - 64, u16::MAX - 128].map(|node| PublishedEdge::Imported {
            arena,
            node: PublishedNodeId(u32::from(node)),
        });
    let range = PublishedEdgeRange::pack_inline(&descending).unwrap();
    let edges = range.inline().unwrap();
    assert!(edges.iter().rev().eq(descending.into_iter().rev()));
    assert_eq!(edges.get(descending.len()), None);
}

#[test]
fn same_arena_lanes_keep_absolute_and_relative_nodes_in_input_order() {
    let arena = PublishedImportId::new(NODE_LIMIT - 1).unwrap();
    let foreign = |node| PublishedEdge::Imported {
        arena,
        node: PublishedNodeId(node),
    };
    for nodes in [[101, 7, 101, 100], [65534, 65530, 65529, 65535]] {
        let edges = nodes.map(foreign);
        let range = PublishedEdgeRange::pack_inline(&edges).unwrap();
        assert_eq!(range.inline_len(), edges.len());
        let view = range.inline().unwrap();
        assert!(view.iter().eq(edges));
        assert!(view.iter().rev().eq(edges.into_iter().rev()));
        assert_eq!(view.get(edges.len()), None);
    }
    assert!(PublishedEdgeRange::pack_inline(&[0, 32768, 65535].map(foreign)).is_none());
}

#[test]
fn packed_lanes_preserve_the_full_ids_and_import_rank_across_groups() {
    let node = PublishedNodeId::new(NODE_LIMIT - 1).unwrap();
    let local = PublishedEdge::Local(node);
    let mut edges = [local; 178];
    for (index, arena) in [(0, 0), (60, 1), (61, 2), (62, 3), (74, NODE_LIMIT - 1)] {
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
    assert_eq!(packed.words.len(), 50);
    assert!((0..edges.len()).map(|index| packed.get(index)).eq(edges));
}

#[test]
fn odd_edge_widths_cross_words_without_padding_or_losing_order() {
    let edges = (0..78)
        .map(|index| {
            let node = PublishedNodeId::new((index * 83) % 1024).unwrap();
            if index % 3 == 0 {
                PublishedEdge::Imported {
                    arena: PublishedImportId::new((index * 5) % 31).unwrap(),
                    node,
                }
            } else {
                PublishedEdge::Local(node)
            }
        })
        .collect::<Vec<_>>();
    let mut ordinals = EdgeOrdinals::default();
    for &edge in &edges {
        ordinals.observe(edge);
    }
    for (layout, expected) in [
        (
            EdgeWordLayout::IndexedImports {
                node_bits: 10,
                import_bits: 5,
                group_bits: 59,
            },
            18,
        ),
        (
            EdgeWordLayout::Interleaved {
                node_bits: 10,
                import_bits: 5,
            },
            19,
        ),
    ] {
        let packed = PackedEdgeWords::pack_checked(&edges, ordinals, layout);
        assert_eq!(packed.words.len(), expected);
        assert!(
            (0..edges.len())
                .map(|index| packed.get(index))
                .eq(edges.iter().copied())
        );
    }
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
    Run(EdgeRun),
    SharedArena(SharedArenaEdges),
    Inline {
        range: PublishedEdgeRange,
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

    pub(super) fn run(run: EdgeRun) -> Self {
        Self(EdgeStorage::Run(run))
    }

    pub(super) fn shared_arena(edges: SharedArenaEdges) -> Self {
        Self(EdgeStorage::SharedArena(edges))
    }

    pub(super) fn inline(range: PublishedEdgeRange, len: usize) -> Self {
        Self(EdgeStorage::Inline { range, len })
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            EdgeStorage::Stored(edges) => edges.len(),
            EdgeStorage::Run(run) => run.len(),
            EdgeStorage::SharedArena(edges) => edges.len(),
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
            EdgeStorage::Run(run) => (index < run.len()).then(|| run.edge(index)),
            EdgeStorage::SharedArena(edges) => (index < edges.len()).then(|| edges.edge(index)),
            EdgeStorage::Inline { range, len } => (index < *len).then(|| range.inline_edge(index)),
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
