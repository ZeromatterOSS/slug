//! Exact sealed descriptor pages. Coordinates and original slots belong to the arena.

use std::hash::Hash;
use std::hash::Hasher;
use std::mem::size_of;

use super::packed_rows::RowSpan;
use super::shared_slices::SharedSlices;
use super::*;

const STRING_GROUPS: usize = 4;
const TEMPLATE_GROUPS: usize = 4;
const GROUPS: usize = STRING_GROUPS + TEMPLATE_GROUPS;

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
    offered: [usize; GROUPS],
    pub(super) bytes: usize,
    pub(super) shift_work: usize,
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
    pub(super) fn group_limit(templates: usize) -> usize {
        STRING_GROUPS + TEMPLATE_GROUPS * usize::from(templates != 0)
    }

    pub(super) fn scratch_bytes(rows: usize, strings: usize, templates: usize) -> usize {
        rows * size_of::<u32>()
            + (STRING_GROUPS * strings + TEMPLATE_GROUPS * templates) * size_of::<u16>()
    }

    pub(super) fn work(rows: usize, descriptors: usize) -> usize {
        // Scan every row on both passes. Each candidate pays for sorted lookup,
        // hashing and the exact page comparison or its construction.
        let probes = (usize::BITS - descriptors.leading_zeros()) as usize + 1;
        2 * rows + descriptors * (2 * probes + 7)
    }

    pub(super) fn inspect(
        rows: &[Option<PublishedNode>],
        strings: usize,
        templates: usize,
        shift_limit: usize,
    ) -> Self {
        let mut groups = std::array::from_fn(|i| {
            Vec::with_capacity(if i < STRING_GROUPS {
                strings
            } else {
                templates
            })
        });
        let mut offered = [0; GROUPS];
        let mut declined = [false; TEMPLATE_GROUPS];
        let mut shift_work = 0;
        for (index, row) in rows.iter().enumerate() {
            let Some(key) = row.as_ref().and_then(|row| descriptor(row, templates != 0)) else {
                continue;
            };
            let lane = key.group();
            let template = lane.checked_sub(STRING_GROUPS);
            if template.is_some_and(|i| declined[i]) {
                continue;
            }
            offered[lane] += 1;
            let group = &mut groups[lane];
            if let Err(position) = lookup(group, rows, key) {
                if let Some(template) = template {
                    // Insertion shifts the packed ordinals. Pay this separately
                    // so accepting template pages cannot exhaust the seal bank.
                    let shifts =
                        (group.len() - position).div_ceil(size_of::<u64>() / size_of::<u16>());
                    if shifts > shift_limit - shift_work {
                        declined[template] = true;
                        group.clear();
                        continue;
                    }
                    shift_work += shifts;
                }
                group.insert(
                    position,
                    u16::try_from(index).expect("checked descriptor row"),
                );
            }
        }
        let bytes = groups
            .iter()
            .filter(|group| !group.is_empty())
            .map(|group| page_bytes(group, rows) + size_of::<LiteralPage>())
            .sum();
        Self {
            groups,
            offered,
            bytes,
            shift_work,
        }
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
            let keys = || group.iter().map(|&index| key_at(rows, index));
            let create = || {
                group
                    .iter()
                    .map(|&index| rows[usize::from(index)].as_ref().unwrap().clone())
                    .collect::<Arc<[_]>>()
            };
            let mut hash = fxhash::FxHasher64::default();
            group.len().hash(&mut hash);
            for key in keys() {
                key.hash(&mut hash);
            }
            let page_bytes = page_bytes(group, rows);
            let hash = hash.finish();
            let equal = |nodes: &[PublishedNode]| {
                nodes.len() == group.len()
                    && nodes
                        .iter()
                        .zip(keys())
                        .all(|(row, key)| descriptor(row, true) == Some(key))
            };
            let prior = if index >= STRING_GROUPS && group.len() == self.offered[index] {
                // A page of unique templates earns its code lane only when a
                // sealed producer already owns the exact body.
                storage.find(hash, equal)
            } else {
                storage.share(hash, page_bytes, equal, create)
            };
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
                let Some(key) = row.as_ref().and_then(|row| descriptor(row, true)) else {
                    return 0;
                };
                let group = key.group();
                let Some(offset) = offsets[group] else {
                    return 0;
                };
                let index =
                    lookup(&self.groups[group], rows, key).expect("checked descriptor lookup");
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

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Descriptor<'a> {
    String(&'a str),
    Container(u8, u32, u32),
}

impl Descriptor<'_> {
    fn group(self) -> usize {
        match self {
            Self::String(text) => fxhash::hash64(text.as_bytes()) as usize & (STRING_GROUPS - 1),
            Self::Container(..) => {
                STRING_GROUPS + (fxhash::hash64(&self) as usize & (TEMPLATE_GROUPS - 1))
            }
        }
    }
}

pub(super) fn container_template(row: &PublishedNode) -> Option<(u8, u32, u32)> {
    let (kind, range) = match row {
        PublishedNode::List(range) => (0, range),
        PublishedNode::Tuple(range) => (1, range),
        PublishedNode::Set(range) => (2, range),
        PublishedNode::Dictionary(range) => (3, range),
        _ => return None,
    };
    // Empty containers already use allocation-free fixed tags. A template
    // keeps the checked range word unchanged in each arena's own coordinates.
    (range.len != 0).then_some((kind, range.start, range.len))
}

fn descriptor(row: &PublishedNode, templates: bool) -> Option<Descriptor<'_>> {
    if let Some(text) = literal(row) {
        return Some(Descriptor::String(text));
    }
    if templates {
        let (kind, start, len) = container_template(row)?;
        return Some(Descriptor::Container(kind, start, len));
    }
    None
}

fn key_at(rows: &[Option<PublishedNode>], index: u16) -> Descriptor<'_> {
    rows[usize::from(index)]
        .as_ref()
        .and_then(|row| descriptor(row, true))
        .expect("checked descriptor row")
}

fn lookup(
    group: &[u16],
    rows: &[Option<PublishedNode>],
    key: Descriptor<'_>,
) -> Result<usize, usize> {
    group.binary_search_by(|&index| key_at(rows, index).cmp(&key))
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
