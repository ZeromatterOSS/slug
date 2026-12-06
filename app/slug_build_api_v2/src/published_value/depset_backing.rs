//! Ordered depset successor ranges with inline and dense encodings.
use super::edge_backing::EdgeOrdinals;
use super::edge_backing::PackedEdgeWords;
use super::ids::EdgeRun;
use super::*;

/// One successor with its destination and direct or transitive relation.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub struct PublishedDepsetInput(u64);

impl PublishedDepsetInput {
    const NODE_MASK: u64 = u16::MAX as u64;
    const IMPORTED: u64 = 1 << 32;
    const TRANSITIVE: u64 = 1 << 33;
    const LOCAL_BITS: u32 = 17;
    const LOCAL_MASK: u64 = (1 << Self::LOCAL_BITS) - 1;

    pub fn direct(edge: PublishedEdge) -> Self {
        const { assert!(NODE_LIMIT <= 1 << 16) };
        Self(match edge {
            PublishedEdge::Local(node) => u64::from(node.0),
            PublishedEdge::Imported { arena, node } => {
                Self::IMPORTED | (u64::from(arena.0) << 16) | u64::from(node.0)
            }
        })
    }

    pub fn transitive(edge: PublishedEdge) -> Self {
        Self(Self::TRANSITIVE | Self::direct(edge).0)
    }

    pub(super) fn with_relation(edge: PublishedEdge, transitive: bool) -> Self {
        if transitive {
            Self::transitive(edge)
        } else {
            Self::direct(edge)
        }
    }

    pub fn is_transitive(self) -> bool {
        self.0 & Self::TRANSITIVE != 0
    }

    fn is_local(self) -> bool {
        self.0 & Self::IMPORTED == 0
    }

    pub fn edge(self) -> PublishedEdge {
        let node = PublishedNodeId((self.0 & Self::NODE_MASK) as u32);
        if self.is_local() {
            PublishedEdge::Local(node)
        } else {
            PublishedEdge::Imported {
                arena: PublishedImportId(((self.0 >> 16) & Self::NODE_MASK) as u32),
                node,
            }
        }
    }

    #[cfg(test)]
    pub(super) fn stored_word(self) -> u64 {
        self.0
    }

    fn pack_local(inputs: &[Self]) -> u64 {
        let mut word = 0;
        for (index, input) in inputs.iter().enumerate() {
            debug_assert!(input.is_local());
            let bits = (input.0 & Self::NODE_MASK) | (u64::from(input.is_transitive()) << 16);
            word |= bits << (index as u32 * Self::LOCAL_BITS);
        }
        word
    }

    fn unpack_local(word: u64, index: usize) -> Self {
        let bits = (word >> (index as u32 * Self::LOCAL_BITS)) & Self::LOCAL_MASK;
        Self((bits & Self::NODE_MASK) | ((bits >> 16) * Self::TRANSITIVE))
    }
}

/// Inline successors or a range in the arena's shared bit stream.
#[derive(Debug, Clone, Copy, Allocative)]
pub(super) struct PublishedDepsetRange(u64);

/// Observed during the existing successor validation or relocation pass.
#[derive(Default)]
pub(super) struct SuccessorSummary {
    ordinals: EdgeOrdinals,
    relation: SuccessorRelation,
    run: Option<EdgeRun>,
    preceding_runs: usize,
}

#[derive(Default)]
enum SuccessorRelation {
    #[default]
    Empty,
    Uniform(bool),
    Mixed,
}

impl SuccessorSummary {
    pub(super) fn observe(&mut self, edge: PublishedEdge, transitive: bool) {
        self.ordinals.observe(edge);
        match self.relation {
            SuccessorRelation::Empty => {
                self.relation = SuccessorRelation::Uniform(transitive);
                self.run = Some(EdgeRun::new(edge));
            }
            SuccessorRelation::Uniform(first) if first != transitive => {
                self.relation = SuccessorRelation::Mixed;
                self.run = None;
            }
            SuccessorRelation::Uniform(_) => {
                if let Some(run) = &mut self.run
                    && !run.push(edge)
                {
                    self.preceding_runs += 1;
                    if self.preceding_runs == PublishedDepsetRange::MAX_SEGMENTS {
                        self.run = None;
                    } else {
                        *run = EdgeRun::new(edge);
                    }
                }
            }
            SuccessorRelation::Mixed => {}
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct SuccessorLanes {
    node_bits: u8,
    import_bits: u8,
    relation: Option<bool>,
}

impl SuccessorLanes {
    fn width(self) -> u8 {
        self.node_bits + self.import_bits + u8::from(self.relation.is_none())
    }

    fn encode(self, input: PublishedDepsetInput) -> u64 {
        let (node, import) = match input.edge() {
            PublishedEdge::Local(node) => (node, 0),
            PublishedEdge::Imported { arena, node } => (node, arena.0 + 1),
        };
        let destination = u64::from(node.0) | (u64::from(import) << self.node_bits);
        if self.relation.is_some() {
            destination
        } else {
            (destination << 1) | u64::from(input.is_transitive())
        }
    }

    fn decode(self, value: u64) -> PublishedDepsetInput {
        let (destination, transitive) = match self.relation {
            Some(transitive) => (value, transitive),
            None => (value >> 1, value & 1 != 0),
        };
        let node = PublishedNodeId((destination & ((1 << self.node_bits) - 1)) as u32);
        let edge = match ((destination >> self.node_bits) as u32).checked_sub(1) {
            Some(arena) => PublishedEdge::Imported {
                arena: PublishedImportId(arena),
                node,
            },
            None => PublishedEdge::Local(node),
        };
        PublishedDepsetInput::with_relation(edge, transitive)
    }
}

impl PublishedDepsetRange {
    const TAG_SHIFT: u32 = 60;
    const PAYLOAD_MASK: u64 = (1 << Self::TAG_SHIFT) - 1;
    const STORED: u64 = 0;
    const INLINE_SINGLE: u64 = 2;
    const INLINE_LAST: u64 = 4;
    const INLINE_DENSE: u64 = 5;
    const STORED_DENSE: u64 = 6;
    const DIRECT_RUN: u64 = 7;
    const TRANSITIVE_RUN: u64 = 8;
    const DIRECT_SEGMENTS: u64 = 9;
    const TRANSITIVE_SEGMENTS: u64 = 10;
    // A random access examines at most this many segment headers. Longer
    // mixed runs use the ordinary lanes and their constant-time offsets.
    const MAX_SEGMENTS: usize = 8;
    // The dense forms share five bits per destination width. The remaining
    // payload holds either inline successors or a bit offset and length.
    const INLINE_DENSE_LEN_SHIFT: u32 = 45;
    const DENSE_NODE_SHIFT: u32 = 50;
    const DENSE_IMPORT_SHIFT: u32 = 55;
    const DENSE_RANGE_BITS: u32 = 20;
    const DENSE_RANGE_MASK: u64 = (1 << Self::DENSE_RANGE_BITS) - 1;
    const DENSE_OFFSET_BITS: u32 = 25;
    const DENSE_OFFSET_MASK: u64 = (1 << Self::DENSE_OFFSET_BITS) - 1;
    const STORED_RELATION_SHIFT: u32 = Self::DENSE_OFFSET_BITS + Self::DENSE_RANGE_BITS;
    const STORED_RELATION_MASK: u64 = 3;
    const DENSE_WIDTH_MASK: u64 = 31;
    const LOCAL_PER_WORD: usize = 3;

    pub(super) fn stored(start: u32, len: u32) -> Self {
        Self(u64::from(start) | (u64::from(len) << 32))
    }

    pub(super) fn new(
        bit_offset: usize,
        inputs: &[PublishedDepsetInput],
        summary: SuccessorSummary,
    ) -> Self {
        let (node_bits, import_bits) = summary.ordinals.interleaved_widths();
        let all_local = import_bits == 0;
        match inputs {
            [] => Self::stored(0, 0),
            [input] => Self((Self::INLINE_SINGLE << Self::TAG_SHIFT) | input.0),
            _ if all_local && inputs.len() <= Self::LOCAL_PER_WORD => {
                let tag = Self::INLINE_SINGLE + inputs.len() as u64 - 1;
                Self((tag << Self::TAG_SHIFT) | PublishedDepsetInput::pack_local(inputs))
            }
            _ => {
                let lanes = SuccessorLanes {
                    node_bits,
                    import_bits,
                    relation: None,
                };
                let count = inputs.len();
                let widths = (u64::from(node_bits) << Self::DENSE_NODE_SHIFT)
                    | (u64::from(import_bits) << Self::DENSE_IMPORT_SHIFT);
                let bits = lanes.width();
                if count * usize::from(bits) <= Self::INLINE_DENSE_LEN_SHIFT as usize {
                    let mut payload = 0;
                    for (index, &input) in inputs.iter().enumerate() {
                        payload |= lanes.encode(input) << (index * usize::from(bits));
                    }
                    return Self(
                        (Self::INLINE_DENSE << Self::TAG_SHIFT)
                            | widths
                            | ((count as u64) << Self::INLINE_DENSE_LEN_SHIFT)
                            | payload,
                    );
                }
                let mut relation = 0;
                if let SuccessorRelation::Uniform(transitive) = summary.relation {
                    if summary.preceding_runs == 0
                        && let Some(run) = summary.run
                    {
                        let tag = if transitive {
                            Self::TRANSITIVE_RUN
                        } else {
                            Self::DIRECT_RUN
                        };
                        return Self((tag << Self::TAG_SHIFT) | run.payload());
                    }
                    let segments = summary.preceding_runs + 1;
                    let start = bit_offset.div_ceil(64);
                    let dense_end = bit_offset + count * usize::from(bits - 1);
                    if segments <= Self::MAX_SEGMENTS && segments < dense_end.div_ceil(64) - start {
                        let tag = if transitive {
                            Self::TRANSITIVE_SEGMENTS
                        } else {
                            Self::DIRECT_SEGMENTS
                        };
                        return Self(
                            (tag << Self::TAG_SHIFT) | ((segments as u64) << 32) | start as u64,
                        );
                    }
                    relation = u64::from(transitive) + 1;
                }
                debug_assert!(bit_offset as u64 <= Self::DENSE_OFFSET_MASK);
                Self(
                    (Self::STORED_DENSE << Self::TAG_SHIFT)
                        | widths
                        | (relation << Self::STORED_RELATION_SHIFT)
                        | ((count as u64) << Self::DENSE_OFFSET_BITS)
                        | bit_offset as u64,
                )
            }
        }
    }

    fn tag(self) -> u64 {
        self.0 >> Self::TAG_SHIFT
    }

    fn stored_len(self) -> usize {
        ((self.0 & Self::PAYLOAD_MASK) >> 32) as usize
    }

    fn dense_lanes(self) -> SuccessorLanes {
        let relation = if self.tag() == Self::STORED_DENSE {
            match (self.0 >> Self::STORED_RELATION_SHIFT) & Self::STORED_RELATION_MASK {
                1 => Some(false),
                2 => Some(true),
                _ => None,
            }
        } else {
            None
        };
        SuccessorLanes {
            node_bits: ((self.0 >> Self::DENSE_NODE_SHIFT) & Self::DENSE_WIDTH_MASK) as u8,
            import_bits: ((self.0 >> Self::DENSE_IMPORT_SHIFT) & Self::DENSE_WIDTH_MASK) as u8,
            relation,
        }
    }

    fn dense_count(self) -> usize {
        ((self.0 >> Self::DENSE_OFFSET_BITS) & Self::DENSE_RANGE_MASK) as usize
    }

    fn dense_start(self) -> usize {
        (self.0 & Self::DENSE_OFFSET_MASK) as usize
    }

    fn dense_end(self) -> usize {
        self.dense_start() + self.dense_count() * usize::from(self.dense_lanes().width())
    }

    pub(super) fn record_count(self) -> usize {
        match self.tag() {
            Self::STORED | Self::DIRECT_SEGMENTS | Self::TRANSITIVE_SEGMENTS => self.stored_len(),
            Self::STORED_DENSE => {
                // An earlier range owns the existing partial word.
                self.dense_end().div_ceil(64) - self.dense_start().div_ceil(64)
            }
            _ => 0,
        }
    }

    pub(super) fn append(
        self,
        inputs: &[PublishedDepsetInput],
        words: &mut Vec<u64>,
        bit_len: &mut usize,
    ) {
        if matches!(
            self.tag(),
            Self::DIRECT_SEGMENTS | Self::TRANSITIVE_SEGMENTS
        ) {
            let start = self.0 as u32 as usize;
            debug_assert_eq!(words.len(), start);
            let Some(first) = inputs.first() else {
                unreachable!("segmented depset has successors");
            };
            let mut run = EdgeRun::new(first.edge());
            for (index, input) in inputs.iter().enumerate().skip(1) {
                let edge = input.edge();
                if !run.push(edge) {
                    words.push(run.segment_payload(index));
                    run = EdgeRun::new(edge);
                }
            }
            words.push(run.segment_payload(inputs.len()));
            debug_assert_eq!(words.len() - start, self.stored_len());
            *bit_len = words.len() * u64::BITS as usize;
            return;
        }
        if self.tag() != Self::STORED_DENSE {
            return;
        }
        debug_assert_eq!(self.dense_start(), *bit_len);
        let lanes = self.dense_lanes();
        let end = self.dense_end();
        words.resize(end.div_ceil(64), 0);
        for (index, &input) in inputs.iter().enumerate() {
            let offset = *bit_len + index * usize::from(lanes.width());
            PackedEdgeWords::write_bits(words, offset, lanes.width(), lanes.encode(input));
        }
        *bit_len = end;
    }

    pub(super) fn resolve(
        self,
        words: &[u64],
    ) -> Result<PublishedDepsetInputs<'_>, PublishedValueError> {
        let tag = self.tag();
        if (Self::INLINE_SINGLE..=Self::INLINE_LAST).contains(&tag) {
            return Ok(PublishedDepsetInputs(InputStorage::Inline {
                word: self.0 & Self::PAYLOAD_MASK,
                len: (tag - Self::INLINE_SINGLE + 1) as usize,
            }));
        }
        if tag == Self::INLINE_DENSE {
            let len = ((self.0 >> Self::INLINE_DENSE_LEN_SHIFT) & Self::DENSE_WIDTH_MASK) as usize;
            let word = self.0 & ((1 << Self::INLINE_DENSE_LEN_SHIFT) - 1);
            return Ok(PublishedDepsetInputs(InputStorage::DenseInline {
                word,
                len,
                lanes: self.dense_lanes(),
            }));
        }
        if tag == Self::STORED_DENSE {
            let start = self.dense_start();
            let stored = words
                .get(start / 64..self.dense_end().div_ceil(64))
                .ok_or(PublishedValueError::Invalid("dense depset range"))?;
            return Ok(PublishedDepsetInputs(InputStorage::Dense {
                words: stored,
                len: self.dense_count(),
                leading_bits: (start % 64) as u8,
                lanes: self.dense_lanes(),
            }));
        }
        if matches!(tag, Self::DIRECT_RUN | Self::TRANSITIVE_RUN) {
            let edges = EdgeRun::from_payload(self.0)
                .ok_or(PublishedValueError::Invalid("depset successor run"))?;
            return Ok(PublishedDepsetInputs(InputStorage::Run {
                edges,
                transitive: tag == Self::TRANSITIVE_RUN,
            }));
        }
        let start = self.0 as u32 as usize;
        let stored = start
            .checked_add(self.record_count())
            .and_then(|end| words.get(start..end))
            .ok_or(PublishedValueError::Invalid("depset range"))?;
        let storage = match tag {
            Self::STORED => InputStorage::Stored(stored),
            Self::DIRECT_SEGMENTS | Self::TRANSITIVE_SEGMENTS => {
                let len = stored.last().copied().map_or(0, EdgeRun::segment_end);
                if !(2..=Self::MAX_SEGMENTS).contains(&stored.len())
                    || !(stored.len()..=EDGE_LIMIT).contains(&len)
                {
                    return Err(PublishedValueError::Invalid("depset successor segments"));
                }
                InputStorage::Segments {
                    words: stored,
                    len,
                    transitive: tag == Self::TRANSITIVE_SEGMENTS,
                }
            }
            _ => return Err(PublishedValueError::Invalid("depset range tag")),
        };
        Ok(PublishedDepsetInputs(storage))
    }
}

const _: () = assert!(EDGE_LIMIT < 1 << (PublishedDepsetRange::TAG_SHIFT - 32));
const _: () = assert!(EDGE_LIMIT < 1 << PublishedDepsetRange::DENSE_RANGE_BITS);
const _: () = assert!(
    EDGE_LIMIT * (2 * u16::BITS as usize + 2) < 1 << PublishedDepsetRange::DENSE_OFFSET_BITS
);

#[derive(Debug)]
enum InputStorage<'a> {
    Inline {
        word: u64,
        len: usize,
    },
    Stored(&'a [u64]),
    Run {
        edges: EdgeRun,
        transitive: bool,
    },
    Segments {
        words: &'a [u64],
        len: usize,
        transitive: bool,
    },
    DenseInline {
        word: u64,
        len: usize,
        lanes: SuccessorLanes,
    },
    Dense {
        words: &'a [u64],
        len: usize,
        leading_bits: u8,
        lanes: SuccessorLanes,
    },
}

/// Borrowed logical successors in their original order.
#[derive(Debug)]
pub struct PublishedDepsetInputs<'a>(InputStorage<'a>);

impl PublishedDepsetInputs<'_> {
    pub fn len(&self) -> usize {
        match self.0 {
            InputStorage::Inline { len, .. }
            | InputStorage::DenseInline { len, .. }
            | InputStorage::Segments { len, .. }
            | InputStorage::Dense { len, .. } => len,
            InputStorage::Stored(words) => words.len(),
            InputStorage::Run { ref edges, .. } => edges.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, index: usize) -> Option<PublishedDepsetInput> {
        if index >= self.len() {
            return None;
        }
        let value = match self.0 {
            InputStorage::Inline { word, len: 1 } => PublishedDepsetInput(word),
            InputStorage::Inline { word, .. } => PublishedDepsetInput::unpack_local(word, index),
            InputStorage::Stored(words) => PublishedDepsetInput(words[index]),
            InputStorage::Run {
                ref edges,
                transitive,
            } => PublishedDepsetInput::with_relation(edges.edge(index), transitive),
            InputStorage::Segments {
                words, transitive, ..
            } => {
                let segment = words.partition_point(|word| EdgeRun::segment_end(*word) <= index);
                let start = segment
                    .checked_sub(1)
                    .map_or(0, |prior| EdgeRun::segment_end(words[prior]));
                let edges = EdgeRun::from_segment(*words.get(segment)?, start)?;
                PublishedDepsetInput::with_relation(edges.edge(index - start), transitive)
            }
            InputStorage::DenseInline { word, lanes, .. } => lanes.decode(
                PackedEdgeWords::read_lane(std::slice::from_ref(&word), index, lanes.width()),
            ),
            InputStorage::Dense {
                words,
                leading_bits,
                lanes,
                ..
            } => {
                let offset = usize::from(leading_bits) + index * usize::from(lanes.width());
                lanes.decode(PackedEdgeWords::read_bits(words, offset, lanes.width()))
            }
        };
        Some(value)
    }

    pub fn iter(
        &self,
    ) -> impl ExactSizeIterator<Item = PublishedDepsetInput> + DoubleEndedIterator + '_ {
        (0..self.len()).map(|index| self.get(index).expect("checked depset successor offset"))
    }
}

impl PartialEq for PublishedDepsetInputs<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Eq for PublishedDepsetInputs<'_> {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_successor_runs_across_regions_and_keeps_the_dense_prefix() {
        let edges = (1..=68)
            .map(|node| PublishedEdge::Local(PublishedNodeId(node)))
            .chain(std::iter::once(PublishedEdge::Imported {
                arena: PublishedImportId(2),
                node: PublishedNodeId(4),
            }))
            .chain((0..33).rev().map(|node| PublishedEdge::Imported {
                arena: PublishedImportId(3),
                node: PublishedNodeId(node),
            }));
        for transitive in [false, true] {
            let mut summary = SuccessorSummary::default();
            let inputs: Vec<_> = edges
                .clone()
                .map(|edge| {
                    summary.observe(edge, transitive);
                    PublishedDepsetInput::with_relation(edge, transitive)
                })
                .collect();
            let mut bit_len = 13;
            let mut words = vec![0x1234];
            let range = PublishedDepsetRange::new(bit_len, &inputs, summary);
            assert_eq!(range.record_count(), 3);
            range.append(&inputs, &mut words, &mut bit_len);
            assert_eq!(words[0], 0x1234);
            assert_eq!(bit_len, 4 * u64::BITS as usize);
            let decoded = range.resolve(&words).unwrap();
            assert!(decoded.iter().eq(inputs.iter().copied()));
            assert!(decoded.iter().rev().eq(inputs.iter().rev().copied()));
            assert_eq!(decoded.get(inputs.len()), None);
        }
    }

    #[test]
    fn packed_successors_preserve_order_relations_and_full_ids() {
        let local = PublishedEdge::Local(PublishedNodeId(u16::MAX.into()));
        let imported = PublishedEdge::Imported {
            arena: PublishedImportId(u16::MAX.into()),
            node: PublishedNodeId(u16::MAX.into()),
        };
        let direct = PublishedDepsetInput::direct(local);
        let transitive = PublishedDepsetInput::transitive(local);
        let foreign = PublishedDepsetInput::transitive(imported);
        let small_local = PublishedDepsetInput::direct(PublishedEdge::Local(PublishedNodeId(3)));
        let small_foreign = PublishedDepsetInput::transitive(PublishedEdge::Imported {
            arena: PublishedImportId(2),
            node: PublishedNodeId(8),
        });
        let mixed = [small_foreign, small_local].repeat(11);
        let mut words = Vec::new();
        let mut bit_len = 0;
        for (inputs, records) in [
            (&[][..], 0),
            (&[foreign][..], 0),
            (&[direct, transitive, direct][..], 0),
            (&[transitive, direct, transitive, direct][..], 2),
            (&[direct, foreign, transitive][..], 1),
            (&[small_local, small_foreign, small_local][..], 0),
            (&mixed[..], 3),
            (&mixed[..8], 0),
        ] {
            let start = words.len();
            let mut summary = SuccessorSummary::default();
            for input in inputs {
                summary.observe(input.edge(), input.is_transitive());
            }
            let range = PublishedDepsetRange::new(bit_len, inputs, summary);
            assert_eq!(range.record_count(), records);
            range.append(inputs, &mut words, &mut bit_len);
            assert_eq!(words.len() - start, records);
            let resolved = range.resolve(&words).unwrap();
            assert!(resolved.iter().eq(inputs.iter().copied()));
            assert_eq!(resolved.get(inputs.len()), None);
            if range.tag() == PublishedDepsetRange::STORED_DENSE {
                assert!(range.resolve(&words[..words.len() - 1]).is_err());
            }
        }
    }

    #[test]
    fn uniform_successors_share_relation_and_inline_regular_runs() {
        let repeated = [0, 1, 2, 1].repeat(32);
        let arena = PublishedImportId(u16::MAX.into());
        for transitive in [false, true] {
            let stored = repeated
                .iter()
                .copied()
                .map(|node| {
                    PublishedDepsetInput::with_relation(
                        PublishedEdge::Local(PublishedNodeId(node)),
                        transitive,
                    )
                })
                .collect::<Vec<_>>();
            let regular = (0..16)
                .map(|index| {
                    PublishedDepsetInput::with_relation(
                        PublishedEdge::Imported {
                            arena,
                            node: PublishedNodeId(u32::from(u16::MAX) - 17 * index),
                        },
                        transitive,
                    )
                })
                .collect::<Vec<_>>();
            let mut words = vec![0];
            let mut bit_len = 37;
            let mut expected_bits = bit_len;
            for (inputs, stored_bits) in [(&stored, 2 * repeated.len()), (&regular, 0)] {
                let mut summary = SuccessorSummary::default();
                for input in inputs {
                    summary.observe(input.edge(), input.is_transitive());
                }
                let range = PublishedDepsetRange::new(bit_len, inputs, summary);
                let start = words.len();
                range.append(inputs, &mut words, &mut bit_len);
                expected_bits += stored_bits;
                assert_eq!(bit_len, expected_bits);
                assert_eq!(range.record_count(), words.len() - start);
                let decoded = range.resolve(&words).unwrap();
                assert!(decoded.iter().rev().eq(inputs.iter().rev().copied()));
                assert_eq!(decoded.get(inputs.len()), None);
            }
        }
    }
}
