//! Exact sealed descriptor pages. Coordinates and original slots belong to the arena.

use std::cmp::Ordering;
use std::hash::Hash;
use std::hash::Hasher;
use std::mem::size_of;

use super::packed_rows::RowSpan;
use super::shared_slices::PackingWork;
use super::shared_slices::SharedSlices;
use super::*;

const STRING_GROUPS: usize = 4;
const TEMPLATE_GROUPS: usize = 4;
const GROUPS: usize = STRING_GROUPS + TEMPLATE_GROUPS;
const DERIVED_OUTPUTS_PER_PAGE: u32 = 32;

const _: () = assert!(BYTE_LIMIT <= u32::MAX as usize);
const _: () = assert!(NODE_LIMIT <= 1 << u16::BITS);

#[derive(Debug, Clone, Copy, Allocative)]
enum PageKind {
    Literal,
    DerivedFile,
}

#[derive(Debug, Allocative)]
pub(super) struct LiteralPage {
    pub(super) rows: Arc<[PublishedNode]>,
    pub(super) first: u16,
    kind: PageKind,
    bytes: u32,
}

const _: () = assert!(size_of::<LiteralPage>() == size_of::<(Arc<[PublishedNode]>, u32, u32)>());

impl LiteralPage {
    pub(super) fn backing(&self) -> (usize, usize, usize) {
        (
            self.rows.as_ptr() as usize,
            self.rows.len(),
            self.bytes as usize,
        )
    }

    pub(super) fn is_derived_file(&self) -> bool {
        matches!(self.kind, PageKind::DerivedFile)
    }
}

pub(super) struct LiteralDraft {
    groups: [LiteralGroup; GROUPS],
    files: Vec<FileRow>,
    codes: Box<[LiteralCode]>,
    pub(super) bytes: usize,
    pub(super) page_bound: usize,
}

pub(super) struct SelectedLiterals {
    pub(super) codes: Box<[LiteralCode]>,
    pub(super) pages: Vec<LiteralPage>,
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

    fn link(codes: &mut [Self], leader: usize, row: usize) {
        codes[row] = std::mem::replace(&mut codes[leader], Self(Self::LINK | row as u32));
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

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct FileKey {
    output: u32,
    allocation: usize,
    certificate: NativeCertificate,
}

impl FileKey {
    fn of(row: &PublishedNode) -> Option<Self> {
        let PublishedNode::Native(atom) = row else {
            return None;
        };
        Some(Self {
            output: file_ordinal(atom)?,
            allocation: atom.value().storage_address(),
            certificate: atom.1,
        })
    }

    fn page(self) -> u32 {
        self.output / DERIVED_OUTPUTS_PER_PAGE
    }
}

// Keep each arena's file keys in one short scratch vector. The sealed page
// owns its AnalysisValues, so the allocation keys stay guarded on every hit.
struct FileRow {
    key: FileKey,
    leader: u32,
    offered: u32,
}

fn file_ordinal(atom: &PurePublishedAtom) -> Option<u32> {
    let crate::AnalysisValueKind::Artifact(crate::AnalysisArtifact::Derived { output, .. }) =
        atom.value().kind()
    else {
        return None;
    };
    Some(output.backing_ordinal()?.get())
}

pub(super) fn derived_file_ordinal(row: &PublishedNode) -> Option<u32> {
    match row {
        PublishedNode::Native(atom) => file_ordinal(atom),
        _ => None,
    }
}

fn file_groups(files: &[FileRow]) -> impl Iterator<Item = &[FileRow]> {
    files
        .chunk_by(|left, right| left.key.page() == right.key.page())
        // One exact descriptor can serve several logical rows. Each selected
        // page still needs at least two offered rows for the scratch bound.
        .filter(|group| group.len() > 1 || group[0].offered > 1)
}

fn insert_file(
    files: &mut Vec<FileRow>,
    codes: &mut [LiteralCode],
    key: FileKey,
    row: usize,
    work: &PackingWork,
) -> Option<()> {
    work.pay(1 + probe_bound(files.len()))?;
    match files.binary_search_by_key(&key, |file| file.key) {
        Ok(index) => {
            let file = &mut files[index];
            LiteralCode::link(codes, file.leader as usize, row);
            file.offered += 1;
        }
        Err(index) => {
            let shifts = (files.len() - index) * size_of::<FileRow>();
            work.pay(shifts.div_ceil(size_of::<u64>()))?;
            files.insert(
                index,
                FileRow {
                    key,
                    leader: row as u32,
                    offered: 1,
                },
            );
        }
    }
    Some(())
}

fn probe_bound(len: usize) -> usize {
    (usize::BITS - len.leading_zeros()) as usize + 1
}

fn file_page(
    group: &[FileRow],
    rows: &[Option<PublishedNode>],
    storage: &SharedSlices<PublishedNode>,
    bytes: usize,
    work: &PackingWork,
) -> Option<Arc<[PublishedNode]>> {
    work.pay(2 + group.len())?;
    let mut hash = fxhash::FxHasher64::default();
    (DERIVED_OUTPUTS_PER_PAGE, group.len()).hash(&mut hash);
    for file in group {
        file.key.hash(&mut hash);
    }
    storage.try_share(
        hash.finish(),
        bytes,
        |prior| {
            prior.len() == group.len()
                && prior
                    .iter()
                    .zip(group)
                    .all(|(row, file)| work.pay(1).is_some() && FileKey::of(row) == Some(file.key))
        },
        || {
            work.pay(group.len())?;
            Some(
                group
                    .iter()
                    .map(|file| rows[file.leader as usize].as_ref().unwrap().clone())
                    .collect(),
            )
        },
    )
}

impl LiteralDraft {
    pub(super) fn group_limit(strings: usize, templates: usize) -> usize {
        STRING_GROUPS * usize::from(strings != 0) + TEMPLATE_GROUPS * usize::from(templates != 0)
    }

    pub(super) fn scratch_bytes(
        rows: usize,
        strings: usize,
        templates: usize,
        files: usize,
    ) -> usize {
        rows * size_of::<LiteralCode>()
            + (STRING_GROUPS * strings + TEMPLATE_GROUPS * templates) * size_of::<Representative>()
            + files * size_of::<FileRow>()
            + (Self::group_limit(strings, templates) + files / 2) * size_of::<LiteralPage>()
    }

    pub(super) fn attempt_work(rows: usize, descriptors: usize, files: usize) -> usize {
        // Screen optional attempts with the descriptor forecast. Individual
        // operations debit the bank as they execute.
        2 * rows
            + descriptors * (2 * probe_bound(descriptors) + 7)
            + files * (probe_bound(files) + 7)
    }

    pub(super) fn inspect(
        rows: &[Option<PublishedNode>],
        strings: usize,
        templates: usize,
        files: usize,
        work: &PackingWork,
    ) -> Option<Self> {
        work.pay(
            rows.len()
                .div_ceil(size_of::<u64>() / size_of::<LiteralCode>()),
        )?;
        let mut codes = vec![LiteralCode::UNSELECTED; rows.len()].into_boxed_slice();
        let mut file_rows = Vec::with_capacity(files);
        let mut collect_files = files != 0;
        let mut groups = std::array::from_fn(|index| {
            LiteralGroup::new(if index < STRING_GROUPS {
                strings
            } else {
                templates
            })
        });
        for (index, row) in rows.iter().enumerate() {
            work.pay(1)?;
            if collect_files && let Some(key) = row.as_ref().and_then(FileKey::of) {
                if insert_file(&mut file_rows, &mut codes, key, index, work).is_none() {
                    file_rows.clear();
                    collect_files = false;
                }
                continue;
            }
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
                    LiteralCode::link(&mut codes, leader, index);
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
        let mut bytes = 0;
        let mut page_bound = 0;
        for group in &groups {
            if !group.representatives.is_empty() {
                bytes += group.bytes + size_of::<LiteralPage>();
                page_bound += 1;
            }
        }
        if work.pay(2 * file_rows.len()).is_some() {
            for group in file_groups(&file_rows) {
                bytes += file_page_bytes(group.len()) + size_of::<LiteralPage>();
                page_bound += 1;
            }
        } else {
            file_rows.clear();
        }
        Some(Self {
            groups,
            files: file_rows,
            codes,
            bytes,
            page_bound,
        })
    }

    pub(super) fn seal(
        self,
        rows: &[Option<PublishedNode>],
        storage: &SharedSlices<PublishedNode>,
        work: &PackingWork,
    ) -> Option<SelectedLiterals> {
        let mut selected = SelectedLiterals {
            codes: self.codes,
            pages: Vec::with_capacity(self.page_bound),
            packed: 0,
            span: RowSpan::default(),
            unique: 0,
            bytes: 0,
        };
        for (index, group) in self.groups.iter().enumerate() {
            let Some(page) = group.page(rows, storage, index >= STRING_GROUPS, work) else {
                continue;
            };
            selected.push(
                page,
                PageKind::Literal,
                group.bytes,
                group.offered,
                group.representatives.iter().map(|row| row.row()),
                work,
            );
        }
        for group in file_groups(&self.files) {
            let bytes = file_page_bytes(group.len());
            if let Some(page) = file_page(group, rows, storage, bytes, work) {
                let offered = group.iter().map(|file| file.offered as usize).sum();
                selected.push(
                    page,
                    PageKind::DerivedFile,
                    bytes,
                    offered,
                    group.iter().map(|file| file.leader as usize),
                    work,
                );
            }
        }
        (!selected.pages.is_empty()).then_some(selected)
    }
}

fn file_page_bytes(rows: usize) -> usize {
    2 * size_of::<usize>() + rows * size_of::<PublishedNode>()
}

impl SelectedLiterals {
    fn push(
        &mut self,
        page: Arc<[PublishedNode]>,
        kind: PageKind,
        bytes: usize,
        offered: usize,
        representatives: impl Iterator<Item = usize>,
        work: &PackingWork,
    ) {
        if work.pay(offered).is_none() {
            return;
        }
        for (offset, head) in representatives.enumerate() {
            let code = LiteralCode((self.unique + offset) as u32);
            let mut next = Some(head);
            while let Some(row) = next {
                self.span.observe(row);
                next = std::mem::replace(&mut self.codes[row], code).next();
            }
        }
        let first = u16::try_from(self.unique).expect("first checked page ordinal");
        self.packed += offered;
        self.unique += page.len();
        self.bytes += bytes + size_of::<LiteralPage>();
        self.pages.push(LiteralPage {
            rows: page,
            first,
            kind,
            bytes: bytes as u32,
        });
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
    let draft = LiteralDraft::inspect(&rows, rows.len(), 0, 0, &PackingWork::new(100)).unwrap();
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
