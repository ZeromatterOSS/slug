//! Exact sealed descriptor pages. Coordinates and original slots belong to the arena.

use std::cmp::Ordering;
use std::mem::size_of;

use super::packed_rows::RowSpan;
use super::shared_slices::PackingWork;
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
    groups: [LiteralGroup; GROUPS],
    codes: Box<[LiteralCode]>,
    pub(super) bytes: usize,
}

pub(super) struct SelectedLiterals {
    pub(super) codes: Box<[LiteralCode]>,
    pub(super) pages: Box<[LiteralPage]>,
    pub(super) packed: usize,
    pub(super) span: RowSpan,
    pub(super) unique: usize,
    pub(super) bytes: usize,
}

// During inspection a representative links to its duplicates. Sealing a page
// replaces the complete chain with its ordinal in the same buffer.
#[derive(Clone, Copy)]
pub(super) struct LiteralCode(u32);

impl LiteralCode {
    const LINK: u32 = 1 << 31;
    const UNSELECTED: Self = Self(u32::MAX);

    pub(super) fn ordinal(self) -> Option<u32> {
        (self.0 < Self::LINK).then_some(self.0)
    }

    fn next(self) -> Option<usize> {
        (self.0 != Self::UNSELECTED.0).then_some((self.0 & !Self::LINK) as usize)
    }
}

struct LiteralGroup {
    representatives: Vec<Representative>,
    hash_sum: u64,
    hash_xor: u64,
    offered: usize,
    bytes: usize,
    copy_work: usize,
    declined: bool,
}

// The high half routes sorted probes before reading the exact descriptor.
// The low half indexes its checked row for every potential match.
#[derive(Clone, Copy)]
struct Representative(u32);

impl Representative {
    fn new(fingerprint: u16, row: u16) -> Self {
        Self((u32::from(fingerprint) << u16::BITS) | u32::from(row))
    }

    fn row(self) -> usize {
        usize::from(self.0 as u16)
    }

    fn fingerprint(self) -> u16 {
        (self.0 >> u16::BITS) as u16
    }
}

impl LiteralGroup {
    fn new(capacity: usize) -> Self {
        Self {
            representatives: Vec::with_capacity(capacity),
            hash_sum: 0,
            hash_xor: 0,
            offered: 0,
            bytes: 2 * size_of::<usize>(),
            copy_work: 0,
            declined: false,
        }
    }

    fn page(
        &self,
        rows: &[Option<PublishedNode>],
        storage: &SharedSlices<PublishedNode>,
        templates: bool,
        work: &PackingWork,
    ) -> Option<Arc<[PublishedNode]>> {
        let group = &self.representatives;
        if group.is_empty() || self.offered > work.remaining() {
            return None;
        }
        // Equal descriptor sets have the same sorted page and digest,
        // irrespective of their encounter order or duplicate counts.
        work.pay(2)?;
        let hash = fxhash::hash64(&(templates, group.len(), self.hash_sum, self.hash_xor));
        let keys = || {
            group
                .iter()
                .map(|representative| key_at(rows, representative.row()))
        };
        let equal = |nodes: &[PublishedNode]| {
            nodes.len() == group.len()
                && nodes.iter().zip(keys()).all(|(row, key)| {
                    descriptor(row, true).and_then(|prior| prior.compare(key, work))
                        == Some(Ordering::Equal)
                })
        };
        if templates && group.len() == self.offered {
            // Unique templates can cite a previously sealed exact body.
            storage.find(hash, equal)
        } else {
            storage.try_share(hash, self.bytes, equal, || {
                work.pay(self.copy_work)?;
                Some(
                    group
                        .iter()
                        .map(|representative| rows[representative.row()].as_ref().unwrap().clone())
                        .collect(),
                )
            })
        }
    }
}

impl LiteralDraft {
    pub(super) fn group_limit(templates: usize) -> usize {
        STRING_GROUPS + TEMPLATE_GROUPS * usize::from(templates != 0)
    }

    pub(super) fn scratch_bytes(rows: usize, strings: usize, templates: usize) -> usize {
        rows * size_of::<LiteralCode>()
            + (STRING_GROUPS * strings + TEMPLATE_GROUPS * templates) * size_of::<Representative>()
    }

    pub(super) fn attempt_work(rows: usize, descriptors: usize) -> usize {
        // Screen optional attempts with the descriptor forecast. Individual
        // operations debit the bank as they execute.
        let probes = (usize::BITS - descriptors.leading_zeros()) as usize + 1;
        2 * rows + descriptors * (2 * probes + 7)
    }

    pub(super) fn inspect(
        rows: &[Option<PublishedNode>],
        strings: usize,
        templates: usize,
        work: &PackingWork,
    ) -> Option<Self> {
        work.pay(
            rows.len()
                .div_ceil(size_of::<u64>() / size_of::<LiteralCode>()),
        )?;
        let mut codes = vec![LiteralCode::UNSELECTED; rows.len()].into_boxed_slice();
        let mut groups = std::array::from_fn(|index| {
            LiteralGroup::new(if index < STRING_GROUPS {
                strings
            } else {
                templates
            })
        });
        for (index, row) in rows.iter().enumerate() {
            work.pay(1)?;
            let Some(key) = row.as_ref().and_then(|row| descriptor(row, templates != 0)) else {
                continue;
            };
            work.pay(key.content_work())?;
            let hash = key.bucket_hash();
            let fingerprint = (hash >> 2) as u16;
            let group = &mut groups[key.group(hash)];
            if group.declined {
                continue;
            }
            let representatives = &mut group.representatives;
            match lookup(representatives, rows, key, fingerprint, work)? {
                Ok(position) => {
                    work.pay(1)?;
                    let leader = representatives[position].row();
                    codes[index] = std::mem::replace(
                        &mut codes[leader],
                        LiteralCode(LiteralCode::LINK | index as u32),
                    );
                }
                Err(position) => {
                    let shifts = (representatives.len() - position)
                        .div_ceil(size_of::<u64>() / size_of::<Representative>());
                    if work.pay(1 + shifts).is_none() {
                        group.declined = true;
                        representatives.clear();
                        continue;
                    }
                    representatives.insert(
                        position,
                        Representative::new(
                            fingerprint,
                            u16::try_from(index).expect("checked descriptor row"),
                        ),
                    );
                    group.bytes += size_of::<PublishedNode>()
                        + row
                            .as_ref()
                            .and_then(literal)
                            .filter(|text| text.is_heap_allocated())
                            .map_or(0, |text| text.capacity());
                    group.hash_sum = group.hash_sum.wrapping_add(hash);
                    group.hash_xor ^= hash;
                    group.copy_work += key.content_work();
                }
            }
            group.offered += 1;
        }
        let bytes = groups
            .iter()
            .filter(|group| !group.representatives.is_empty())
            .map(|group| group.bytes + size_of::<LiteralPage>())
            .sum();
        Some(Self {
            groups,
            codes,
            bytes,
        })
    }

    pub(super) fn seal(
        mut self,
        rows: &[Option<PublishedNode>],
        storage: &SharedSlices<PublishedNode>,
        work: &PackingWork,
    ) -> Option<SelectedLiterals> {
        let mut accepted: [Option<LiteralPage>; GROUPS] = std::array::from_fn(|_| None);
        let mut unique = 0;
        let mut bytes = 0;
        let mut page_count = 0;
        let mut packed = 0;
        let mut span = RowSpan::default();
        for (index, group) in self.groups.iter().enumerate() {
            let Some(page) = group.page(rows, storage, index >= STRING_GROUPS, work) else {
                continue;
            };
            if work.pay(group.offered).is_none() {
                continue;
            }
            for (offset, head) in group.representatives.iter().enumerate() {
                let code = LiteralCode((unique + offset) as u32);
                let mut next = Some(head.row());
                while let Some(row) = next {
                    span.observe(row);
                    next = std::mem::replace(&mut self.codes[row], code).next();
                }
            }
            packed += group.offered;
            unique += page.len();
            page_count += 1;
            bytes += group.bytes + size_of::<LiteralPage>();
            accepted[index] = Some(LiteralPage {
                rows: page,
                bytes: group.bytes,
            });
        }
        if page_count == 0 {
            return None;
        }
        let mut pages = Vec::with_capacity(page_count);
        pages.extend(accepted.into_iter().flatten());
        Some(SelectedLiterals {
            codes: self.codes,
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
    fn content_work(self) -> usize {
        match self {
            Self::String(text) => text.len().div_ceil(size_of::<u64>()).max(1),
            Self::Container(..) => 1,
        }
    }

    fn compare(self, other: Self, work: &PackingWork) -> Option<Ordering> {
        let visits = match (self, other) {
            (Self::String(left), Self::String(right)) => {
                if std::ptr::eq(left, right) {
                    work.pay(1)?;
                    return Some(Ordering::Equal);
                }
                left.len()
                    .min(right.len())
                    .div_ceil(size_of::<u64>())
                    .max(1)
            }
            _ => 1,
        };
        work.pay(visits)?;
        Some(self.cmp(&other))
    }

    fn bucket_hash(self) -> u64 {
        match self {
            Self::String(text) => fxhash::hash64(text.as_bytes()),
            Self::Container(..) => fxhash::hash64(&self),
        }
    }

    fn group(self, hash: u64) -> usize {
        match self {
            Self::String(_) => hash as usize & (STRING_GROUPS - 1),
            Self::Container(..) => STRING_GROUPS + (hash as usize & (TEMPLATE_GROUPS - 1)),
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

fn key_at(rows: &[Option<PublishedNode>], index: usize) -> Descriptor<'_> {
    rows[index]
        .as_ref()
        .and_then(|row| descriptor(row, true))
        .expect("checked descriptor row")
}

fn lookup(
    group: &[Representative],
    rows: &[Option<PublishedNode>],
    key: Descriptor<'_>,
    fingerprint: u16,
    work: &PackingWork,
) -> Option<Result<usize, usize>> {
    let mut start = 0;
    let mut end = group.len();
    while start < end {
        let mid = start + (end - start) / 2;
        work.pay(1)?;
        let representative = group[mid];
        let order = match representative.fingerprint().cmp(&fingerprint) {
            Ordering::Equal => key_at(rows, representative.row()).compare(key, work)?,
            order => order,
        };
        match order {
            Ordering::Less => start = mid + 1,
            Ordering::Equal => return Some(Ok(mid)),
            Ordering::Greater => end = mid,
        }
    }
    Some(Err(start))
}

#[test]
fn sealing_one_page_keeps_other_duplicate_chains_unselected() {
    let bucket = |text| {
        let descriptor = Descriptor::String(text);
        descriptor.group(descriptor.bucket_hash())
    };
    let first = bucket("a");
    let other = ["b", "c", "d", "e"]
        .into_iter()
        .find(|text| bucket(text) != first)
        .unwrap();
    let rows = ["a", other, "a", other, "a", other]
        .map(|text| Some(PublishedScalar::String(text).into_node()));
    let draft = LiteralDraft::inspect(&rows, rows.len(), 0, &PackingWork::new(100)).unwrap();
    // One digest, lookup and copy followed by three ordinal writes.
    let work = PackingWork::new(6);
    let selected = draft.seal(&rows, &SharedSlices::new(4096), &work).unwrap();
    assert_eq!(work.remaining(), 0);
    assert_eq!(selected.packed, 3);
    assert_eq!(selected.unique, 1);
    let a = (first < bucket(other)).then_some(0);
    let b = a.is_none().then_some(0);
    assert_eq!(
        selected
            .codes
            .iter()
            .map(|code| code.ordinal())
            .collect::<Vec<_>>(),
        [a, b, a, b, a, b]
    );
}

#[test]
fn matching_fingerprints_still_require_equal_descriptors() {
    let rows = ["alpha", "omega"].map(|text| Some(PublishedScalar::String(text).into_node()));
    let group = [Representative::new(19, 0), Representative::new(19, 1)];
    let work = PackingWork::new(20);
    assert_eq!(
        lookup(&group, &rows, Descriptor::String("omega"), 19, &work),
        Some(Ok(1))
    );
    assert_eq!(
        lookup(&group, &rows, Descriptor::String("between"), 19, &work),
        Some(Err(1))
    );
}
