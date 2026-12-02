//! Ordered depset successor ranges with inline and dense local encodings.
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

    pub fn is_transitive(self) -> bool {
        self.0 & Self::TRANSITIVE != 0
    }

    pub(super) fn is_local(self) -> bool {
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

/// A single descriptor supports both inline successors and ranges in the same
/// dense word array. Stored ranges start at word boundaries.
#[derive(Debug, Clone, Copy, Allocative)]
pub(super) struct PublishedDepsetRange(u64);

impl PublishedDepsetRange {
    const TAG_SHIFT: u32 = 60;
    const PAYLOAD_MASK: u64 = (1 << Self::TAG_SHIFT) - 1;
    const STORED: u64 = 0;
    const PACKED: u64 = 1;
    const INLINE_SINGLE: u64 = 2;
    const INLINE_LAST: u64 = 4;
    const LOCAL_PER_WORD: usize = 3;

    pub(super) fn stored(start: u32, len: u32) -> Self {
        Self(u64::from(start) | (u64::from(len) << 32))
    }

    pub(super) fn new(start: usize, inputs: &[PublishedDepsetInput], all_local: bool) -> Self {
        match inputs {
            [] => Self::stored(start as u32, 0),
            [input] => Self((Self::INLINE_SINGLE << Self::TAG_SHIFT) | input.0),
            _ if all_local && inputs.len() <= Self::LOCAL_PER_WORD => {
                let tag = Self::INLINE_SINGLE + inputs.len() as u64 - 1;
                Self((tag << Self::TAG_SHIFT) | PublishedDepsetInput::pack_local(inputs))
            }
            _ => {
                let span = Self::stored(start as u32, inputs.len() as u32);
                let tag = if all_local {
                    Self::PACKED
                } else {
                    Self::STORED
                };
                Self(span.0 | (tag << Self::TAG_SHIFT))
            }
        }
    }

    fn tag(self) -> u64 {
        self.0 >> Self::TAG_SHIFT
    }

    fn stored_len(self) -> usize {
        ((self.0 & Self::PAYLOAD_MASK) >> 32) as usize
    }

    pub(super) fn record_count(self) -> usize {
        match self.tag() {
            Self::STORED => self.stored_len(),
            Self::PACKED => self.stored_len().div_ceil(Self::LOCAL_PER_WORD),
            _ => 0,
        }
    }

    pub(super) fn append(self, inputs: &[PublishedDepsetInput], words: &mut Vec<u64>) {
        match self.tag() {
            Self::STORED => words.extend(inputs.iter().map(|input| input.0)),
            Self::PACKED => words.extend(
                inputs
                    .chunks(Self::LOCAL_PER_WORD)
                    .map(PublishedDepsetInput::pack_local),
            ),
            _ => {}
        }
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
        let start = self.0 as u32 as usize;
        let stored = start
            .checked_add(self.record_count())
            .and_then(|end| words.get(start..end))
            .ok_or(PublishedValueError::Invalid("depset range"))?;
        let storage = match tag {
            Self::STORED => InputStorage::Stored(stored),
            Self::PACKED => InputStorage::Packed {
                words: stored,
                len: self.stored_len(),
            },
            _ => return Err(PublishedValueError::Invalid("depset range tag")),
        };
        Ok(PublishedDepsetInputs(storage))
    }
}

const _: () = assert!(EDGE_LIMIT < 1 << (PublishedDepsetRange::TAG_SHIFT - 32));

#[derive(Debug)]
enum InputStorage<'a> {
    Inline { word: u64, len: usize },
    Stored(&'a [u64]),
    Packed { words: &'a [u64], len: usize },
}

/// Borrowed logical successors in their original order.
#[derive(Debug)]
pub struct PublishedDepsetInputs<'a>(InputStorage<'a>);

impl PublishedDepsetInputs<'_> {
    pub fn len(&self) -> usize {
        match self.0 {
            InputStorage::Inline { len, .. } | InputStorage::Packed { len, .. } => len,
            InputStorage::Stored(words) => words.len(),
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
            InputStorage::Packed { words, .. } => {
                let group = PublishedDepsetRange::LOCAL_PER_WORD;
                PublishedDepsetInput::unpack_local(words[index / group], index % group)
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
    fn packed_successors_preserve_order_relations_and_full_ids() {
        let local = PublishedEdge::Local(PublishedNodeId(u16::MAX.into()));
        let imported = PublishedEdge::Imported {
            arena: PublishedImportId(u16::MAX.into()),
            node: PublishedNodeId(u16::MAX.into()),
        };
        let direct = PublishedDepsetInput::direct(local);
        let transitive = PublishedDepsetInput::transitive(local);
        let foreign = PublishedDepsetInput::transitive(imported);
        let mut words = Vec::new();
        for (inputs, records) in [
            (&[][..], 0),
            (&[foreign][..], 0),
            (&[direct, transitive, direct][..], 0),
            (&[transitive, direct, transitive, direct][..], 2),
            (&[direct, foreign, transitive][..], 3),
        ] {
            let start = words.len();
            let range =
                PublishedDepsetRange::new(start, inputs, inputs.iter().all(|i| i.is_local()));
            assert_eq!(range.record_count(), records);
            range.append(inputs, &mut words);
            assert_eq!(words.len() - start, records);
            let resolved = range.resolve(&words).unwrap();
            assert!(resolved.iter().eq(inputs.iter().copied()));
            assert_eq!(resolved.get(inputs.len()), None);
            if records != 0 {
                assert!(range.resolve(&words[..words.len() - 1]).is_err());
            }
        }
    }
}
