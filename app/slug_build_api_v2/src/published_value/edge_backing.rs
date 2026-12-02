//! Ordered arena backing with one word per four local destinations.
use std::ops::Range;

use super::*;

pub(super) const LOCAL_EDGES_PER_WORD: usize = 4;
const _: () = assert!(NODE_LIMIT <= 1 << u16::BITS);

#[derive(Debug, Allocative)]
pub(super) struct LocalEdgeWords {
    pub(super) words: Box<[u64]>,
    pub(super) len: usize,
}

#[derive(Debug, Allocative)]
pub(super) enum ArenaEdges {
    Stored(Box<[PublishedEdge]>),
    Local(LocalEdgeWords),
}

impl ArenaEdges {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Stored(edges) => edges.len(),
            Self::Local(edges) => edges.len,
        }
    }

    pub(super) fn resolve(&self, range: PublishedEdgeRange) -> Option<PublishedEdges<'_>> {
        match self {
            Self::Stored(edges) => range.resolve(edges),
            Self::Local(edges) => {
                if let Some(inline) = range.inline() {
                    return Some(inline);
                }
                let span = range.bounds()?;
                (span.end <= edges.len).then(|| {
                    PublishedEdges(EdgeStorage::Local {
                        words: &edges.words,
                        span,
                    })
                })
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
    Local {
        words: &'a [u64],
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
            EdgeStorage::Local { span, .. } => span.len(),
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
            EdgeStorage::Local { words, span } => (index < span.len()).then(|| {
                let index = span.start + index;
                let word = words[index / LOCAL_EDGES_PER_WORD];
                let shift = (index % LOCAL_EDGES_PER_WORD) as u32 * u16::BITS;
                PublishedEdge::Local(PublishedNodeId((word >> shift) as u16 as u32))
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
