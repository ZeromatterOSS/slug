//! Ordered, exact literal pages. Coordinates and original slots belong to the arena.

use std::hash::Hash;
use std::hash::Hasher;
use std::mem::size_of;

use super::packed_rows::RowSpan;
use super::shared_slices::SharedSlices;
use super::*;

pub(super) const GROUPS: usize = 4;

#[derive(Debug, Allocative)]
pub(super) struct LiteralPage {
    pub(super) rows: Arc<[PublishedNode]>,
    bytes: usize,
}

impl LiteralPage {
    pub(super) fn backing(&self) -> (usize, usize, usize) {
        (self.rows.as_ptr() as usize, self.rows.len(), self.bytes)
    }
}

pub(super) struct LiteralDraft {
    groups: [Vec<u16>; GROUPS],
    pub(super) bytes: usize,
}

pub(super) struct SelectedLiterals {
    pub(super) codes: Box<[u32]>,
    pub(super) pages: Box<[LiteralPage]>,
    pub(super) packed: usize,
    pub(super) span: RowSpan,
    pub(super) unique: usize,
    pub(super) bytes: usize,
}

impl LiteralDraft {
    pub(super) fn scratch_bytes(rows: usize, literals: usize) -> usize {
        rows * size_of::<u32>() + GROUPS * literals * size_of::<u16>()
    }

    pub(super) fn work(rows: usize, literals: usize) -> usize {
        // Scan the row array twice, and allow one hash and one sorted lookup
        // per literal on each pass. Reserve a read and comparison for each
        // descriptor when hashing, matching or constructing a page.
        let probes = (usize::BITS - literals.leading_zeros()) as usize + 1;
        2 * rows + literals * (2 * probes + 7)
    }

    pub(super) fn inspect(rows: &[Option<PublishedNode>], literals: usize) -> Self {
        let mut groups = std::array::from_fn(|_| Vec::with_capacity(literals));
        for (index, row) in rows.iter().enumerate() {
            let Some(text) = row.as_ref().and_then(literal) else {
                continue;
            };
            let group = &mut groups[group_of(text)];
            if let Err(position) = lookup(group, rows, text) {
                group.insert(position, u16::try_from(index).expect("checked literal row"));
            }
        }
        let bytes = groups
            .iter()
            .filter(|group| !group.is_empty())
            .map(|group| page_bytes(group, rows) + size_of::<LiteralPage>())
            .sum();
        Self { groups, bytes }
    }

    pub(super) fn seal(
        self,
        rows: &[Option<PublishedNode>],
        storage: &SharedSlices<PublishedNode>,
    ) -> Option<SelectedLiterals> {
        let mut accepted: [Option<LiteralPage>; GROUPS] = std::array::from_fn(|_| None);
        let mut offsets = [None; GROUPS];
        let mut unique = 0;
        let mut bytes = 0;
        let mut page_count = 0;
        for (index, group) in self.groups.iter().enumerate() {
            if group.is_empty() {
                continue;
            }
            let texts = || group.iter().map(|&index| text_at(rows, index));
            let create = || {
                group
                    .iter()
                    .map(|&index| rows[usize::from(index)].as_ref().unwrap().clone())
                    .collect::<Arc<[_]>>()
            };
            let mut hash = fxhash::FxHasher64::default();
            group.len().hash(&mut hash);
            for text in texts() {
                text.hash(&mut hash);
            }
            let page_bytes = page_bytes(group, rows);
            let prior = storage.share(
                hash.finish(),
                page_bytes,
                |nodes| {
                    nodes.len() == group.len()
                        && nodes
                            .iter()
                            .filter_map(literal)
                            .map(|text| text.as_str())
                            .eq(texts())
                },
                create,
            );
            if let Some(page) = prior {
                offsets[index] = Some(unique);
                unique += page.len();
                page_count += 1;
                bytes += page_bytes + size_of::<LiteralPage>();
                accepted[index] = Some(LiteralPage {
                    rows: page,
                    bytes: page_bytes,
                });
            }
        }
        if page_count == 0 {
            return None;
        }
        let mut packed = 0;
        let mut span = RowSpan::default();
        let codes = rows
            .iter()
            .enumerate()
            .map(|(row_index, row)| {
                let Some(text) = row.as_ref().and_then(literal) else {
                    return 0;
                };
                let group = group_of(text);
                let Some(offset) = offsets[group] else {
                    return 0;
                };
                let index =
                    lookup(&self.groups[group], rows, text).expect("checked literal lookup");
                packed += 1;
                span.observe(row_index);
                (offset + index + 1) as u32
            })
            .collect();
        let mut pages = Vec::with_capacity(page_count);
        pages.extend(accepted.into_iter().flatten());
        Some(SelectedLiterals {
            codes,
            pages: pages.into_boxed_slice(),
            packed,
            span,
            unique,
            bytes,
        })
    }
}

fn literal(row: &PublishedNode) -> Option<&compact_str::CompactString> {
    match row {
        PublishedNode::Leaf(leaf) => leaf.literal(),
        _ => None,
    }
}

fn group_of(text: &str) -> usize {
    fxhash::hash64(text.as_bytes()) as usize & (GROUPS - 1)
}

fn text_at(rows: &[Option<PublishedNode>], index: u16) -> &str {
    rows[usize::from(index)]
        .as_ref()
        .and_then(literal)
        .expect("checked literal row")
        .as_str()
}

fn lookup(group: &[u16], rows: &[Option<PublishedNode>], text: &str) -> Result<usize, usize> {
    group.binary_search_by(|&index| text_at(rows, index).cmp(text))
}

fn page_bytes(group: &[u16], rows: &[Option<PublishedNode>]) -> usize {
    2 * size_of::<usize>()
        + group.len() * size_of::<PublishedNode>()
        + group
            .iter()
            .filter_map(|&index| rows[usize::from(index)].as_ref().and_then(literal))
            .filter(|text| text.is_heap_allocated())
            .map(|text| text.capacity())
            .sum::<usize>()
}
