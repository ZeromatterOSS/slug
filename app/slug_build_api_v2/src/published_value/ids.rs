use allocative::Allocative;
use dupe::Dupe;

use super::NODE_LIMIT;
use super::PublishedEdges;
use super::PublishedValueError;
use super::edge_backing::EdgeOrdinals;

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

impl PublishedEdge {
    pub(super) fn coordinates(self) -> (u32, u32) {
        match self {
            Self::Local(node) => (node.0, 0),
            Self::Imported { arena, node } => (node.0, arena.0 + 1),
        }
    }

    pub(super) fn from_coordinates(node: PublishedNodeId, import: u32) -> Self {
        match import.checked_sub(1) {
            Some(arena) => Self::Imported {
                arena: PublishedImportId(arena),
                node,
            },
            None => Self::Local(node),
        }
    }
}

#[derive(Debug, Clone, Copy, Dupe, Eq, PartialEq, Allocative)]
pub struct PublishedEdgeRange {
    pub(super) start: u32,
    pub(super) len: u32,
}

impl PublishedEdgeRange {
    // The high nibble is zero for a backing range. Tags 1–8 hold a count
    // and variable-width lanes. Tags 9–12 hold up to four local ordinals
    // without width metadata.
    const INLINE_NODE_BITS: u32 = 15;
    const INLINE_LENGTH_SHIFT: u32 = 28;
    const LOCAL_TAG: u32 = 8;
    const INLINE_LOCAL_MAX: usize = 4;
    const RUN_TAG: u32 = 13;
    const SHARED_ARENA_TAG: u32 = 14;
    const DENSE_NODE_SHIFT: u32 = 50;
    const DENSE_IMPORT_SHIFT: u32 = 55;
    const DENSE_WIDTH_MASK: u64 = 31;
    pub(super) const INLINE_MAX: usize = Self::LOCAL_TAG as usize;
    const INLINE_NODE_MASK: u64 = (1 << Self::INLINE_NODE_BITS) - 1;

    pub(super) fn pack_local(edges: &[PublishedEdge]) -> Option<Self> {
        if !(1..=Self::INLINE_LOCAL_MAX).contains(&edges.len()) {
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
                | ((Self::LOCAL_TAG + edges.len() as u32) << Self::INLINE_LENGTH_SHIFT),
        })
    }

    /// Use the row's range word for short ordered local and imported references.
    pub(super) fn pack_inline(edges: &[PublishedEdge]) -> Option<Self> {
        if !(1..=Self::INLINE_MAX).contains(&edges.len()) {
            return None;
        }
        if let Some(local) = Self::pack_local(edges) {
            return Some(local);
        }

        let mut ordinals = EdgeOrdinals::default();
        for &edge in edges {
            match edge {
                PublishedEdge::Local(node) if node.index() < NODE_LIMIT => {}
                PublishedEdge::Imported { arena, node }
                    if arena.index() < NODE_LIMIT && node.index() < NODE_LIMIT => {}
                _ => return None,
            }
            ordinals.observe(edge);
        }
        let (node_bits, import_bits) = ordinals.interleaved_widths();
        let width = usize::from(node_bits + import_bits);
        if width * edges.len() > Self::DENSE_NODE_SHIFT as usize {
            let (&first, rest) = edges.split_first()?;
            let mut run = EdgeRun::new(first);
            if rest.iter().all(|&edge| run.push(edge)) {
                return Some(run.pack());
            }
            return SharedArenaEdges::pack(edges);
        }
        let mut bits = (u64::from(node_bits) << Self::DENSE_NODE_SHIFT)
            | (u64::from(import_bits) << Self::DENSE_IMPORT_SHIFT);
        for (index, &edge) in edges.iter().enumerate() {
            let (node, import) = edge.coordinates();
            let lane = u64::from(node) | (u64::from(import) << node_bits);
            bits |= lane << (index * width);
        }
        Some(Self {
            start: bits as u32,
            len: (bits >> 32) as u32 | ((edges.len() as u32) << Self::INLINE_LENGTH_SHIFT),
        })
    }

    pub(super) fn inline_len(self) -> usize {
        let tag = self.len >> Self::INLINE_LENGTH_SHIFT;
        if tag == Self::RUN_TAG {
            return EdgeRun::unpack(self.inline_bits()).len();
        }
        if tag == Self::SHARED_ARENA_TAG {
            return SharedArenaEdges::count(self.inline_bits());
        }
        if tag <= Self::LOCAL_TAG {
            return tag as usize;
        }
        let len = (tag - Self::LOCAL_TAG) as usize;
        if len <= Self::INLINE_LOCAL_MAX {
            len
        } else {
            0
        }
    }

    pub(super) fn inline(self) -> Option<PublishedEdges<'static>> {
        let tag = self.len >> Self::INLINE_LENGTH_SHIFT;
        if tag == Self::RUN_TAG {
            return EdgeRun::from_payload(self.inline_bits()).map(PublishedEdges::run);
        }
        if tag == Self::SHARED_ARENA_TAG {
            return Some(PublishedEdges::shared_arena(SharedArenaEdges::unpack(
                self.inline_bits(),
            )?));
        }
        let len = self.inline_len();
        if (1..=Self::LOCAL_TAG).contains(&tag) {
            let bits = self.inline_bits();
            let (node_bits, import_bits) = Self::dense_widths(bits);
            if node_bits == 0
                || (node_bits + import_bits) as usize * len > Self::DENSE_NODE_SHIFT as usize
            {
                return None;
            }
        }
        (len != 0).then(|| PublishedEdges::inline(self, len))
    }

    fn inline_bits(self) -> u64 {
        u64::from(self.start) | (u64::from(self.len) << 32)
    }

    fn dense_widths(bits: u64) -> (u64, u64) {
        (
            (bits >> Self::DENSE_NODE_SHIFT) & Self::DENSE_WIDTH_MASK,
            (bits >> Self::DENSE_IMPORT_SHIFT) & Self::DENSE_WIDTH_MASK,
        )
    }

    pub(super) fn inline_edge(self, index: usize) -> PublishedEdge {
        let bits = self.inline_bits();
        if (self.len >> Self::INLINE_LENGTH_SHIFT) > Self::LOCAL_TAG {
            let node = (bits >> (index as u32 * Self::INLINE_NODE_BITS)) & Self::INLINE_NODE_MASK;
            return PublishedEdge::Local(PublishedNodeId(node as u32));
        }

        let (node_bits, import_bits) = Self::dense_widths(bits);
        let width = node_bits + import_bits;
        let lane = (bits >> (index as u64 * width)) & ((1 << width) - 1);
        let node = PublishedNodeId((lane & ((1 << node_bits) - 1)) as u32);
        PublishedEdge::from_coordinates(node, (lane >> node_bits) as u32)
    }

    pub(super) fn bounds(self) -> Option<std::ops::Range<usize>> {
        if self.len >> Self::INLINE_LENGTH_SHIFT != 0 {
            return None;
        }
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

/// One arena ordinal and ordered node lanes, optionally relative to their minimum.
#[derive(Debug)]
pub(super) struct SharedArenaEdges {
    lanes: u64,
    base: u32,
    import: u32,
    len: u8,
    width: u8,
}

impl SharedArenaEdges {
    const IMPORT_SHIFT: u32 = 43;
    const IMPORT_MASK: u64 = (1 << 17) - 1;
    const COUNT_SHIFT: u32 = 40;
    const LANES_BITS: u32 = 39;
    const HAS_BASE: u64 = 1 << Self::LANES_BITS;
    const DELTA_BITS: u32 = Self::LANES_BITS - u16::BITS;

    fn width(count: usize, relative: bool) -> u8 {
        let bits = if relative {
            Self::DELTA_BITS
        } else {
            Self::LANES_BITS
        };
        (bits / count as u32).min(u16::BITS) as u8
    }

    fn pack(edges: &[PublishedEdge]) -> Option<PublishedEdgeRange> {
        let count = edges.len();
        debug_assert!((2..=PublishedEdgeRange::INLINE_MAX).contains(&count));
        let (&first, rest) = edges.split_first()?;
        let (node, import) = first.coordinates();
        let (mut min, mut max) = (node, node);
        for &edge in rest {
            let (node, arena) = edge.coordinates();
            if arena != import {
                return None;
            }
            min = min.min(node);
            max = max.max(node);
        }
        let mut width = Self::width(count, false);
        let mut base = 0;
        let mut bits =
            (u64::from(import) << Self::IMPORT_SHIFT) | (((count - 2) as u64) << Self::COUNT_SHIFT);
        if max >= 1 << width {
            base = min;
            width = Self::width(count, true);
            if max - base >= 1 << width {
                return None;
            }
            bits |= Self::HAS_BASE | (u64::from(base) << Self::DELTA_BITS);
        }
        for (index, &edge) in edges.iter().enumerate() {
            let (node, _) = edge.coordinates();
            bits |= u64::from(node - base) << (index * usize::from(width));
        }
        Some(PublishedEdgeRange {
            start: bits as u32,
            len: (bits >> 32) as u32
                | (PublishedEdgeRange::SHARED_ARENA_TAG << PublishedEdgeRange::INLINE_LENGTH_SHIFT),
        })
    }

    fn count(bits: u64) -> usize {
        2 + ((bits >> Self::COUNT_SHIFT) & 7) as usize
    }

    fn unpack(bits: u64) -> Option<Self> {
        let count = Self::count(bits);
        let import = ((bits >> Self::IMPORT_SHIFT) & Self::IMPORT_MASK) as u32;
        if count > PublishedEdgeRange::INLINE_MAX || import as usize > NODE_LIMIT {
            return None;
        }
        let relative = bits & Self::HAS_BASE != 0;
        let base = if relative {
            (bits >> Self::DELTA_BITS) as u16 as u32
        } else {
            0
        };
        Some(Self {
            lanes: bits,
            base,
            import,
            len: count as u8,
            width: Self::width(count, relative),
        })
    }

    pub(super) fn len(&self) -> usize {
        usize::from(self.len)
    }

    pub(super) fn edge(&self, index: usize) -> PublishedEdge {
        let lane = (self.lanes >> (index * usize::from(self.width))) & ((1 << self.width) - 1);
        PublishedEdge::from_coordinates(PublishedNodeId(self.base + lane as u32), self.import)
    }
}

/// A same-arena range whose ordered destinations advance by a small stride.
/// The row's existing descriptor holds the first destination and all metadata.
#[derive(Debug)]
pub(super) struct EdgeRun {
    first: u32,
    import: u32,
    stride: i32,
    len: u32,
}

impl EdgeRun {
    const IMPORT_SHIFT: u32 = u16::BITS;
    const STRIDE_SHIFT: u32 = Self::IMPORT_SHIFT + 17;
    const LEN_SHIFT: u32 = Self::STRIDE_SHIFT + 7;
    const STRIDE_BIAS: i32 = 64;
    const PAYLOAD_BITS: u32 = 32 + PublishedEdgeRange::INLINE_LENGTH_SHIFT;

    pub(super) fn new(edge: PublishedEdge) -> Self {
        let (first, import) = edge.coordinates();
        Self {
            first,
            import,
            stride: 0,
            len: 1,
        }
    }

    pub(super) fn push(&mut self, edge: PublishedEdge) -> bool {
        let (node, import) = edge.coordinates();
        if import != self.import {
            return false;
        }
        let distance = node as i32 - self.first as i32;
        if self.len == 1 {
            if !(-Self::STRIDE_BIAS..Self::STRIDE_BIAS).contains(&distance) {
                return false;
            }
            self.stride = distance;
        } else if distance != self.stride * self.len as i32 {
            return false;
        }
        self.len += 1;
        true
    }

    pub(super) fn len(&self) -> usize {
        self.len as usize
    }

    pub(super) fn pack(self) -> PublishedEdgeRange {
        let bits = self.payload();
        PublishedEdgeRange {
            start: bits as u32,
            len: (bits >> 32) as u32
                | (PublishedEdgeRange::RUN_TAG << PublishedEdgeRange::INLINE_LENGTH_SHIFT),
        }
    }

    pub(super) fn payload(&self) -> u64 {
        debug_assert!(self.valid());
        self.payload_with_end(self.len)
    }

    pub(super) fn segment_payload(&self, end: usize) -> u64 {
        debug_assert!(self.valid_segment() && (self.len()..=super::EDGE_LIMIT).contains(&end));
        self.payload_with_end(end as u32)
    }

    fn payload_with_end(&self, end: u32) -> u64 {
        u64::from(self.first)
            | (u64::from(self.import) << Self::IMPORT_SHIFT)
            | (((self.stride + Self::STRIDE_BIAS) as u64) << Self::STRIDE_SHIFT)
            | (u64::from(end) << Self::LEN_SHIFT)
    }

    pub(super) fn from_payload(payload: u64) -> Option<Self> {
        let run = Self::unpack(payload);
        run.valid().then_some(run)
    }

    pub(super) fn segment_end(payload: u64) -> usize {
        let mask = (1 << Self::PAYLOAD_BITS) - 1;
        ((payload & mask) >> Self::LEN_SHIFT) as usize
    }

    pub(super) fn from_segment(payload: u64, start: usize) -> Option<Self> {
        let mut run = Self::unpack(payload);
        run.len = run.len.checked_sub(start as u32)?;
        run.valid_segment().then_some(run)
    }

    fn unpack(bits: u64) -> Self {
        let payload = bits & ((1 << Self::PAYLOAD_BITS) - 1);
        Self {
            first: payload as u16 as u32,
            import: ((payload >> Self::IMPORT_SHIFT) & ((1 << 17) - 1)) as u32,
            stride: ((payload >> Self::STRIDE_SHIFT) & 127) as i32 - Self::STRIDE_BIAS,
            len: (payload >> Self::LEN_SHIFT) as u32,
        }
    }

    fn valid(&self) -> bool {
        self.len() >= 2 && self.valid_segment()
    }

    fn valid_segment(&self) -> bool {
        (1..=super::EDGE_LIMIT).contains(&self.len())
            && (self.first as usize) < NODE_LIMIT
            && self.import as usize <= NODE_LIMIT
            && (0..NODE_LIMIT as i32).contains(&self.node(self.len() - 1))
    }

    fn node(&self, index: usize) -> i32 {
        self.first as i32 + self.stride * index as i32
    }

    pub(super) fn edge(&self, index: usize) -> PublishedEdge {
        PublishedEdge::from_coordinates(PublishedNodeId(self.node(index) as u32), self.import)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = PublishedEdge> + '_ {
        (0..self.len()).map(|index| self.edge(index))
    }
}

const _: () = assert!(NODE_LIMIT == 1 << EdgeRun::IMPORT_SHIFT);
const _: () = assert!(super::EDGE_LIMIT < 1 << (EdgeRun::PAYLOAD_BITS - EdgeRun::LEN_SHIFT));
