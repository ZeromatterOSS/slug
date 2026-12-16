//! Bounded producer membership over the exact generated-input ordinals.

use std::fmt::Write as _;
use std::mem::size_of;

use sha2::Digest;
use sha2::Sha256;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;

const WORK: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Visits);
const BYTES: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Bytes);
const ROWS: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Rows);
const BINDING: GraphReceiptError = GraphReceiptError::Unsupported("prerequisite producer binding");
const FAMILY: GraphReceiptError = GraphReceiptError::Unsupported("prerequisite execution family");
const CYCLE: GraphReceiptError = GraphReceiptError::Unsupported("generated prerequisite cycle");

type Budget = (usize, usize);
type Result<T> = std::result::Result<T, GraphReceiptError>;
const UNSUPPORTED: u16 = u16::MAX;
const VISIT_WORD_BITS: usize = u64::BITS as usize;
const EDGE_PAGE_CELLS: usize = 4096;

pub(super) enum Admission {
    Execute { deferred: Option<usize> },
    Equivalent { representative: usize },
    Unsupported,
}

#[derive(Clone, Copy)]
struct Row {
    end: u32,
    representative: u16,
    deferred: u16, // One-based. Zero carries no deferred publication root.
}

pub(super) struct PrerequisiteGraph {
    rows: Vec<Row>,
    edges: EdgePages,
    action_count: usize,
    seen: Vec<u16>,
    generation: u16,
}

pub(super) fn charge(budget: &mut Budget, work: usize, bytes: usize) -> Result<()> {
    let visits = budget.0.checked_sub(work).ok_or(WORK)?;
    let bytes = budget.1.checked_sub(bytes).ok_or(BYTES)?;
    *budget = (visits, bytes);
    Ok(())
}

fn reserve<T>(values: &mut Vec<T>, capacity: usize, budget: &mut Budget) -> Result<()> {
    // The old allocation can remain alive during replacement. Price the full
    // new capacity and copy work without refunding the already paid old buffer.
    let bytes = capacity.checked_mul(size_of::<T>()).ok_or(BYTES)?;
    charge(budget, values.len().checked_add(1).ok_or(WORK)?, bytes)?;
    values
        .try_reserve_exact(capacity - values.len())
        .map_err(|_| BYTES)
}

struct EdgePages {
    pages: Vec<Vec<u16>>,
    len: usize,
    limit: usize,
}

impl EdgePages {
    fn new(limit: usize, budget: &mut Budget) -> Result<Self> {
        let mut pages = Vec::new();
        reserve(&mut pages, limit.div_ceil(EDGE_PAGE_CELLS), budget)?;
        Ok(Self {
            pages,
            len: 0,
            limit,
        })
    }

    fn push(&mut self, producer: u16, budget: &mut Budget) -> Result<()> {
        if self.len == self.limit {
            return Err(ROWS);
        }
        let page = self.len / EDGE_PAGE_CELLS;
        if page == self.pages.len() {
            let mut values = Vec::new();
            let capacity = (self.limit - self.len).min(EDGE_PAGE_CELLS);
            reserve(&mut values, capacity, budget)?;
            self.pages.push(values);
        }
        self.pages[page].push(producer);
        self.len += 1;
        Ok(())
    }

    fn at(&self, index: usize) -> u16 {
        self.pages[index / EDGE_PAGE_CELLS][index % EDGE_PAGE_CELLS]
    }

    fn truncate(&mut self, len: usize) {
        self.pages.truncate(len.div_ceil(EDGE_PAGE_CELLS));
        if let Some(tail) = self.pages.last_mut() {
            let remainder = len % EDGE_PAGE_CELLS;
            if remainder != 0 {
                tail.truncate(remainder);
            }
        }
        self.len = len;
    }
}

impl PrerequisiteGraph {
    pub(super) fn new(action_count: usize, edge_limit: usize, budget: &mut Budget) -> Result<Self> {
        if action_count == 0
            || action_count >= UNSUPPORTED as usize
            || u32::try_from(edge_limit).is_err()
        {
            return Err(ROWS);
        }
        let mut rows = Vec::new();
        reserve(&mut rows, action_count, budget)?;
        let mut seen = Vec::new();
        reserve(&mut seen, action_count, budget)?;
        charge(budget, action_count, 0)?;
        seen.resize(action_count, 0);
        let edges = EdgePages::new(edge_limit, budget)?;
        Ok(Self {
            rows,
            edges,
            action_count,
            seen,
            generation: 0,
        })
    }

    fn ordinal(&self, action: usize) -> Result<u16> {
        if action >= self.action_count {
            return Err(BINDING);
        }
        Ok(action as u16)
    }

    /// Keep the optional graph row provisional until the ordinary declaration
    /// writer accepts its complete input sequence.
    pub(super) fn begin(
        &mut self,
        admission: Admission,
        budget: &mut Budget,
    ) -> Result<RecordingRow<'_>> {
        let ordinal = self.ordinal(self.rows.len())?;
        charge(budget, 1, 0)?;
        let (representative, deferred) = match admission {
            Admission::Execute { deferred } => (
                ordinal,
                deferred
                    .map(|id| self.ordinal(id).map(|id| id + 1))
                    .transpose()?
                    .unwrap_or(0),
            ),
            Admission::Equivalent { representative } => {
                let representative = self.ordinal(representative)?;
                if representative >= ordinal {
                    return Err(BINDING);
                }
                match self.rows[representative as usize].representative {
                    UNSUPPORTED => (UNSUPPORTED, 0),
                    exact if exact == representative => (representative, 0),
                    _ => return Err(BINDING),
                }
            }
            Admission::Unsupported => (UNSUPPORTED, 0),
        };
        // A refused row retires its generation along with its edges. Reusing
        // committed row ordinals here would lose edges during a retry.
        if self.generation == u16::MAX {
            charge(budget, self.seen.len(), 0)?;
            self.seen.fill(0);
            self.generation = 0;
        }
        self.generation += 1;
        let start = self.edges.len;
        Ok(RecordingRow {
            graph: self,
            start,
            row: Row {
                end: 0,
                representative,
                deferred,
            },
            refused: None,
            committed: false,
        })
    }

    #[cfg(test)]
    fn record(
        &mut self,
        admission: Admission,
        budget: &mut Budget,
        emit: impl FnOnce(&mut dyn FnMut(usize) -> Result<()>) -> Result<()>,
    ) -> Result<()> {
        let mut row = self.begin(admission, budget)?;
        emit(&mut |action| row.edge(action, budget))?;
        row.finish()
    }

    pub(super) fn check_complete(&self) -> Result<()> {
        if self.rows.len() != self.action_count {
            return Err(BINDING);
        }
        Ok(())
    }

    fn push_edge(&mut self, action: usize, budget: &mut Budget) -> Result<()> {
        let producer = self.ordinal(action)?;
        charge(budget, 1, 0)?;
        let slot = &mut self.seen[producer as usize];
        if *slot != self.generation {
            self.edges.push(producer, budget)?;
            *slot = self.generation;
        }
        Ok(())
    }

    fn walk_visit_bound(&self) -> Result<usize> {
        let words = self.action_count.div_ceil(VISIT_WORD_BITS);
        // Each committed edge pays one read and at most one incomplete/alias
        // dispatch. Each declaration can complete once and enqueue at most one
        // deferred root (read plus dispatch). The distinct ordinary root set
        // has at most one valid root per declaration (read plus dispatch).
        // The fixed tail covers both word passes, three empty reservations and
        // the terminal ordinary-root read.
        self.edges
            .len
            .checked_mul(2)
            .zip(self.action_count.checked_mul(5))
            .and_then(|(edges, rows)| edges.checked_add(rows))
            .zip(words.checked_mul(2))
            .and_then(|(work, words)| work.checked_add(words))
            .and_then(|work| work.checked_add(4))
            .ok_or(WORK)
    }

    pub(super) fn select_receipt(
        &self,
        roots: &super::PendingActions,
        shared: &mut Budget,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        walk_work: &mut Option<[usize; 2]>,
    ) -> Result<(Membership, StructuralVisits)> {
        // The bitset iterator yields each raw ordinal once in ascending order.
        // Only a completed walk can pass its remaining structural visits to
        // the deterministic continuation. Arbitrary iterators use select.
        let visits = self.walk_visit_bound()?;
        let mut budget = (visits, shared.1);
        let result = self.select(roots.ordinals(), &mut budget);
        shared.1 = budget.1;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        {
            *walk_work = Some([visits, visits - budget.0]);
        }
        result.map(|membership| (membership, StructuralVisits(budget.0)))
    }

    fn select(
        &self,
        roots: impl IntoIterator<Item = usize>,
        budget: &mut Budget,
    ) -> Result<Membership> {
        self.check_complete()?;
        let mut walk = Walk {
            graph: self,
            state: Vec::new(),
            pending: Vec::new(),
            deferred: Vec::new(),
            complete: 0,
        };
        let state_words = self.action_count.div_ceil(VISIT_WORD_BITS);
        reserve(&mut walk.state, state_words, budget)?;
        reserve(&mut walk.pending, self.action_count, budget)?;
        reserve(&mut walk.deferred, self.action_count, budget)?;
        charge(budget, state_words, 0)?;
        walk.state.resize_with(state_words, VisitWord::default);
        let mut roots = roots.into_iter();
        loop {
            charge(budget, 1, 0)?;
            let Some(root) = roots.next() else {
                break;
            };
            walk.visit(self.ordinal(root)?, budget)?;
        }
        // Deferred edges are demand completion only. Traverse them after the
        // active direct-input path so tree -> public MANIFEST stays legal.
        while !walk.deferred.is_empty() {
            charge(budget, 1, 0)?;
            let root = walk.deferred.pop().expect("nonempty deferred worklist");
            walk.visit(root, budget)?;
        }
        charge(budget, state_words, 0)?;
        Ok(Membership {
            state: walk.state,
            count: walk.complete,
        })
    }
}

pub(super) struct RecordingRow<'a> {
    graph: &'a mut PrerequisiteGraph,
    start: usize,
    row: Row,
    refused: Option<GraphReceiptError>,
    committed: bool,
}

impl RecordingRow<'_> {
    pub(super) fn edge(&mut self, producer: usize, budget: &mut Budget) -> Result<()> {
        if let Some(error) = self.refused {
            return Err(error);
        }
        if self.row.representative as usize != self.graph.rows.len() {
            return Ok(());
        }
        let result = self.graph.push_edge(producer, budget);
        self.refused = result.as_ref().err().copied();
        result
    }

    pub(super) fn unsupported_source(&mut self) {
        self.graph.edges.truncate(self.start);
        self.row.representative = UNSUPPORTED;
        self.row.deferred = 0;
    }

    pub(super) fn finish(mut self) -> Result<()> {
        if let Some(error) = self.refused {
            return Err(error);
        }
        self.row.end = self.graph.edges.len as u32;
        self.graph.rows.push(self.row);
        self.committed = true;
        Ok(())
    }
}

impl Drop for RecordingRow<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.graph.edges.truncate(self.start);
        }
    }
}

#[derive(Default)]
struct VisitWord {
    active: u64,
    complete: u64,
}

fn visit_bit(action: u16) -> (usize, u64) {
    let action = action as usize;
    (action / VISIT_WORD_BITS, 1 << (action % VISIT_WORD_BITS))
}

pub(super) struct Membership {
    state: Vec<VisitWord>,
    count: usize,
}

impl Membership {
    pub(super) fn into_actions(self) -> impl Iterator<Item = usize> {
        self.state.into_iter().enumerate().flat_map(|(index, word)| {
            let mut bits = word.complete;
            std::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let offset = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                Some(index * VISIT_WORD_BITS + offset)
            })
        })
    }
}

struct Frame {
    action: u16,
    edges: std::ops::Range<u32>,
}

struct Walk<'a> {
    graph: &'a PrerequisiteGraph,
    state: Vec<VisitWord>,
    pending: Vec<Frame>,
    deferred: Vec<u16>,
    complete: usize,
}

impl Walk<'_> {
    fn enter(&mut self, raw: u16, budget: &mut Budget) -> Result<()> {
        charge(budget, 1, 0)?;
        let action = self.graph.rows[raw as usize].representative;
        if action == UNSUPPORTED {
            return Err(FAMILY);
        }
        let (word, bit) = visit_bit(action);
        let word = &mut self.state[word];
        if word.active & bit != 0 {
            return Err(CYCLE);
        }
        if word.complete & bit != 0 {
            return Ok(());
        }
        let index = action as usize;
        let row = self.graph.rows[index];
        let start = index
            .checked_sub(1)
            .map_or(0, |previous| self.graph.rows[previous].end);
        word.active |= bit;
        self.pending.push(Frame {
            action,
            edges: start..row.end,
        });
        if let Some(root) = row.deferred.checked_sub(1) {
            self.deferred.push(root);
        }
        Ok(())
    }

    fn visit(&mut self, root: u16, budget: &mut Budget) -> Result<()> {
        self.enter(root, budget)?;
        while let Some(frame) = self.pending.last_mut() {
            charge(budget, 1, 0)?;
            if let Some(edge) = frame.edges.next() {
                let producer = self.graph.edges.at(edge as usize);
                let (word, bit) = visit_bit(producer);
                // Only exact execution representatives receive completion bits.
                // A completed raw coordinate needs no second row/alias lookup.
                if self.state[word].complete & bit == 0 {
                    self.enter(producer, budget)?;
                }
            } else {
                let (word, bit) = visit_bit(frame.action);
                self.state[word].active &= !bit;
                self.state[word].complete |= bit;
                self.complete += 1;
                self.pending.pop();
            }
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Commitment {
    pub(super) count: usize,
    pub(super) digest: [u8; 32],
}

const DOMAIN: &[u8] = b"slug.bootstrap-prerequisite-membership\0\x01";
const _: () = assert!(super::super::MAX_BOOTSTRAP_ACTIONS <= u16::MAX as usize);

/// Unspent visits from one completed structural walk. Bytes and semantic
/// validation remain on the shared allowance.
pub(super) struct StructuralVisits(usize);

impl StructuralVisits {
    pub(super) fn visit_declarations(&mut self, shared: &mut Budget, visits: usize) -> Result<()> {
        let structural = self.0.min(visits);
        charge(shared, visits - structural, 0)?;
        self.0 -= structural;
        Ok(())
    }

    fn with_budget<T>(
        &mut self,
        shared: &mut Budget,
        operation: impl FnOnce(&mut Budget) -> Result<T>,
    ) -> Result<T> {
        let offered = self.0.checked_add(shared.0).ok_or(WORK)?;
        let mut budget = (offered, shared.1);
        let result = operation(&mut budget);
        // Keep every settled debit, including work before a later refusal.
        let spent = offered - budget.0;
        let structural = self.0.min(spent);
        self.0 -= structural;
        *shared = (shared.0 - (spent - structural), budget.1);
        result
    }

    pub(super) fn finish_commitment(
        mut self,
        values: &mut [[u8; 32]],
        shared: &mut Budget,
    ) -> Result<Commitment> {
        self.with_budget(shared, |budget| Commitment::from_fingerprints(values, budget))
    }
}

impl Commitment {
    pub(super) fn fingerprint_membership(
        membership: Membership,
        shared: &mut Budget,
        structural: &mut StructuralVisits,
        mut fingerprint: impl FnMut(usize, &mut Budget, &mut StructuralVisits) -> Result<[u8; 32]>,
    ) -> Result<Vec<[u8; 32]>> {
        let count = membership.count;
        if !(1..=super::super::MAX_BOOTSTRAP_ACTIONS).contains(&count) {
            return Err(ROWS);
        }
        let mut members = Vec::new();
        structural.with_budget(shared, |budget| reserve(&mut members, count, budget))?;
        for action in membership.into_actions() {
            structural.visit_declarations(shared, 1)?;
            members.push(fingerprint(action, shared, structural)?);
        }
        Ok(members)
    }

    pub(super) fn from_fingerprints(values: &mut [[u8; 32]], budget: &mut Budget) -> Result<Self> {
        let count = values.len();
        if !(1..=super::super::MAX_BOOTSTRAP_ACTIONS).contains(&count) {
            return Err(ROWS);
        }
        sort_fingerprints(values, budget)?;
        charge(budget, count, DOMAIN.len() + 8 + count * 32)?;
        let mut hash = Sha256::new();
        hash.update(DOMAIN);
        hash.update((count as u64).to_be_bytes());
        let mut previous = None;
        for digest in values.iter() {
            if previous == Some(digest) {
                return Err(BINDING);
            }
            hash.update(digest);
            previous = Some(digest);
        }
        Ok(Self {
            count,
            digest: hash.finalize().into(),
        })
    }

    pub(super) fn append_terminal(self, anchor: &[u8; 32], output: &mut String) {
        writeln!(
            output,
            r#"{{"slug_aquery_prerequisites":{{"version":1,"declarations_sha256":"{}","count":{},"sha256":"{}"}}}}"#,
            hex::encode(anchor),
            self.count,
            hex::encode(self.digest),
        ).unwrap();
    }
}

fn sort_fingerprints(values: &mut [[u8; 32]], budget: &mut Budget) -> Result<()> {
    let bits = match values.len() {
        0..=255 => return heap_sort(values, budget),
        256..=1_023 => 8,
        _ => 10,
    };
    let buckets = 1 << bits;
    let bucket = |digest: &[u8; 32]| {
        usize::from(u16::from_be_bytes([digest[0], digest[1]]) >> (u16::BITS - bits))
    };

    // Pays one exact table, its initialization and one histogram read per
    // digest. Each row holds its exclusive end and next unfilled position.
    let mut ranges = Vec::new();
    reserve(&mut ranges, buckets, budget)?;
    charge(budget, buckets + values.len(), 0)?;
    ranges.resize(buckets, [0u16; 2]);
    for digest in values.iter() {
        ranges[bucket(digest)][0] += 1;
    }
    charge(budget, buckets, 0)?;
    let mut end = 0;
    let mut largest = 0;
    for [count, next] in &mut ranges {
        largest = largest.max(*count);
        *next = end;
        end += *count;
        *count = end;
    }
    if usize::from(largest) == values.len() {
        return heap_sort(values, budget);
    }

    charge(budget, buckets, 0)?;
    let mut start = 0;
    for index in 0..buckets {
        let end = ranges[index][0];
        while ranges[index][1] < end {
            charge(budget, 1, 0)?;
            let source = usize::from(ranges[index][1]);
            let dest = bucket(&values[source]);
            if dest != index {
                charge(budget, 1, 0)?;
                let next = ranges[dest][1];
                debug_assert!(next < ranges[dest][0]);
                values.swap(source, usize::from(next));
            }
            ranges[dest][1] += 1;
        }
        // Once filled, no later partition places a digest in this range.
        // The old exact comparator still orders every full digest within it.
        heap_sort(&mut values[usize::from(start)..usize::from(end)], budget)?;
        start = end;
    }
    Ok(())
}

fn heap_sort(values: &mut [[u8; 32]], budget: &mut Budget) -> Result<()> {
    let count = values.len();
    for parent in (0..count / 2).rev() {
        sift(values, parent, count, budget)?;
    }
    for last in (1..count).rev() {
        charge(budget, 1, 0)?;
        values.swap(0, last);
        sift(values, 0, last, budget)?;
    }
    Ok(())
}

fn sift(values: &mut [[u8; 32]], mut parent: usize, end: usize, budget: &mut Budget) -> Result<()> {
    while 2 * parent + 1 < end {
        let mut child = 2 * parent + 1;
        if child + 1 < end {
            charge(budget, 1, 0)?;
            if values[child] < values[child + 1] {
                child += 1;
            }
        }
        charge(budget, 1, 0)?;
        if values[parent] >= values[child] {
            break;
        }
        charge(budget, 1, 0)?;
        values.swap(parent, child);
        parent = child;
    }
    Ok(())
}

#[test]
fn prerequisite_fingerprint_radix_preserves_sha_and_exact_admission() {
    for (count, buckets, clustered, duplicate) in [
        (512, 256, false, false),
        (2_571, 1_024, false, false),
        (2_571, 1_024, true, false),
        (512, 256, false, true),
    ] {
        let mut digests = (0..count)
            .map(|index| {
                let ordinal = (index * 73 % count) as u16;
                let mut digest = [0; 32];
                let prefix = if clustered {
                    0
                } else {
                    ordinal.wrapping_mul(41_119)
                };
                digest[..2].copy_from_slice(&prefix.to_be_bytes());
                digest[30..].copy_from_slice(&ordinal.to_be_bytes());
                digest
            })
            .collect::<Vec<_>>();
        if duplicate {
            digests[411] = digests[3];
        }
        let mut expected = digests.clone();
        expected.sort_unstable();
        let mut hash = Sha256::new();
        hash.update(DOMAIN);
        hash.update((count as u64).to_be_bytes());
        for digest in &expected {
            hash.update(digest);
        }
        let expected_commitment = if duplicate {
            Err(BINDING)
        } else {
            Ok(Commitment {
                count,
                digest: hash.finalize().into(),
            })
        };
        let bytes = buckets * size_of::<[u16; 2]>() + DOMAIN.len() + 8 + count * 32;
        let initial_work = 200_000;
        let mut budget = (initial_work, bytes);
        let mut replay = digests.clone();
        assert_eq!(
            Commitment::from_fingerprints(&mut replay, &mut budget),
            expected_commitment,
        );
        assert_eq!(replay, expected);
        assert_eq!(budget.1, 0);

        let visits = initial_work - budget.0;
        if !clustered && count == 2_571 {
            assert!(visits < 25_000);
        }
        let mut exact = (visits, bytes);
        assert_eq!(
            Commitment::from_fingerprints(&mut digests.clone(), &mut exact),
            expected_commitment,
        );
        assert_eq!(exact, (0, 0));

        let structural = visits / 2;
        let shared_visits = visits - structural;
        let mut shared = (shared_visits, bytes);
        assert_eq!(
            StructuralVisits(structural).finish_commitment(&mut digests.clone(), &mut shared),
            expected_commitment,
        );
        assert_eq!(shared, (0, 0));
        assert_eq!(
            StructuralVisits(structural)
                .finish_commitment(&mut digests.clone(), &mut (shared_visits - 1, bytes)),
            Err(WORK),
        );
        assert_eq!(
            StructuralVisits(structural)
                .finish_commitment(&mut digests.clone(), &mut (shared_visits, bytes - 1)),
            Err(BYTES),
        );

        assert_eq!(
            Commitment::from_fingerprints(&mut digests.clone(), &mut (visits - 1, bytes)),
            Err(WORK),
        );
        assert_eq!(
            Commitment::from_fingerprints(&mut digests, &mut (visits, bytes - 1)),
            Err(BYTES),
        );
    }
}

#[test]
fn prerequisite_commitment_preserves_exact_set_and_budget() {
    let mut raised = [[2; 32], [3; 32], [1; 32]];
    let initial = (500, 500);
    let mut budget = initial;
    let exact = Commitment::from_fingerprints(&mut raised, &mut budget).unwrap();
    assert_eq!(
        hex::encode(exact.digest),
        "43d2b95840e02c85d8425a244c6690b4e626320ef36f9bd5fadd367890e8ddf4"
    );
    let mut reordered = [[1; 32], [3; 32], [2; 32]];
    assert_eq!(
        Commitment::from_fingerprints(&mut reordered, &mut (500, 500)).unwrap(),
        exact,
    );
    let mut same_count_replacement = [[2; 32], [4; 32], [1; 32]];
    assert_ne!(
        Commitment::from_fingerprints(&mut same_count_replacement, &mut (500, 500)).unwrap(),
        exact,
    );
    let mut replay = [[2; 32], [3; 32], [1; 32]];
    let work = initial.0 - budget.0;
    let bytes = initial.1 - budget.1;
    assert_eq!(
        Commitment::from_fingerprints(&mut replay, &mut (work, bytes)).unwrap(),
        exact,
    );
    let mut replay = [[2; 32], [3; 32], [1; 32]];
    assert_eq!(
        Commitment::from_fingerprints(&mut replay, &mut (work - 1, bytes)),
        Err(WORK),
    );
}

#[test]
fn deferred_runfiles_is_distinct_from_direct_cycle_and_alias_use() {
    let mut budget = (1_000, 8_192);
    let mut graph = PrerequisiteGraph::new(6, 6, &mut budget).unwrap();
    graph
        .record(Admission::Execute { deferred: None }, &mut budget, |_| {
            Ok(())
        })
        .unwrap();
    graph
        .record(
            Admission::Equivalent { representative: 0 },
            &mut budget,
            |_| Ok(()),
        )
        .unwrap();
    graph
        .record(
            Admission::Execute { deferred: Some(3) },
            &mut budget,
            |edge| edge(1),
        )
        .unwrap();
    graph
        .record(Admission::Execute { deferred: None }, &mut budget, |edge| {
            edge(2)
        })
        .unwrap();
    graph
        .record(Admission::Unsupported, &mut budget, |_| Ok(()))
        .unwrap();
    graph
        .record(Admission::Execute { deferred: None }, &mut budget, |edge| {
            edge(5)
        })
        .unwrap();
    let starting_budget = budget;
    let membership = graph.select([2], &mut budget).unwrap();
    assert_eq!(membership.into_actions().collect::<Vec<_>>(), [0, 2, 3]);
    let exact = (starting_budget.0 - budget.0, starting_budget.1 - budget.1);
    let mut repeat = exact;
    assert_eq!(
        graph
            .select([2], &mut repeat)
            .unwrap()
            .into_actions()
            .collect::<Vec<_>>(),
        [0, 2, 3]
    );
    assert!(matches!(
        graph.select([2], &mut (exact.0 - 1, exact.1)),
        Err(WORK)
    ));
    assert!(matches!(
        graph.select([2], &mut (exact.0, exact.1 - 1)),
        Err(BYTES)
    ));
    assert!(matches!(graph.select([4], &mut budget), Err(FAMILY)));
    assert!(matches!(graph.select([5], &mut budget), Err(CYCLE)));
}

#[test]
fn prerequisite_dedup_reuses_ordinals_only_within_one_attempt() {
    let mut budget = (1_000, 8_192);
    let mut graph = PrerequisiteGraph::new(3, 2, &mut budget).unwrap();
    graph
        .record(Admission::Execute { deferred: None }, &mut budget, |_| {
            Ok(())
        })
        .unwrap();
    assert_eq!(
        graph.record(Admission::Execute { deferred: None }, &mut budget, |edge| {
            edge(0)?;
            edge(3)
        }),
        Err(BINDING),
    );
    graph
        .record(Admission::Execute { deferred: None }, &mut budget, |edge| {
            edge(0)?;
            edge(0)
        })
        .unwrap();
    graph
        .record(Admission::Execute { deferred: None }, &mut budget, |edge| {
            edge(0)?;
            edge(0)
        })
        .unwrap();
    assert_eq!(graph.edges.len, 2);
    assert_eq!(
        graph
            .select([1], &mut budget)
            .unwrap()
            .into_actions()
            .collect::<Vec<_>>(),
        [0, 1]
    );
    assert_eq!(
        graph
            .select([2], &mut budget)
            .unwrap()
            .into_actions()
            .collect::<Vec<_>>(),
        [0, 2]
    );
}

#[test]
fn prerequisite_walk_reuses_completed_producers_across_distinct_rows() {
    const LEAVES: usize = VISIT_WORD_BITS;
    const CONSUMERS: usize = 8;
    const ACTIONS: usize = LEAVES + CONSUMERS;
    const EDGES: usize = LEAVES * CONSUMERS;
    let mut budget = (2_000, 32_768);
    let mut graph = PrerequisiteGraph::new(ACTIONS, EDGES, &mut budget).unwrap();
    for _ in 0..LEAVES {
        graph.record(Admission::Execute { deferred: None }, &mut budget, |_| Ok(()))
            .unwrap();
    }
    for _ in 0..CONSUMERS {
        graph.record(Admission::Execute { deferred: None }, &mut budget, |edge| {
            for leaf in 0..LEAVES {
                edge(leaf)?;
            }
            Ok(())
        }).unwrap();
    }
    assert_eq!(graph.edges.len, EDGES);
    let state_words = ACTIONS.div_ceil(VISIT_WORD_BITS);
    // Prepaid allocations, initialization, roots, each stored edge, only
    // fresh leaf entry, completed action pop, and ordered state-word scan.
    let exact_work = 3 + 2 * state_words + 2 * CONSUMERS + 1 + EDGES + LEAVES + ACTIONS;
    let bytes = state_words * size_of::<VisitWord>()
        + ACTIONS * (size_of::<Frame>() + size_of::<u16>());
    let mut exact = (exact_work, bytes);
    assert!(graph.select(LEAVES..ACTIONS, &mut exact).unwrap().into_actions().eq(0..ACTIONS));
    assert_eq!(exact, (0, 0));
    assert!(matches!(graph.select(LEAVES..ACTIONS, &mut (exact_work - 1, bytes)), Err(WORK)));

    let mut seeds = super::PendingActions::default();
    for ordinal in LEAVES..ACTIONS {
        seeds.insert(ordinal as u32);
        seeds.insert(ordinal as u32);
    }
    let quote = 2 * EDGES + 5 * ACTIONS + 2 * state_words + 4;
    assert_eq!(graph.walk_visit_bound(), Ok(quote));
    #[cfg(feature = "installed-cquery-diagnostic")]
    let mut observed = None;
    let mut shared = (1, bytes);
    let (membership, structural) = graph
        .select_receipt(
            &seeds,
            &mut shared,
            #[cfg(feature = "installed-cquery-diagnostic")]
            &mut observed,
        )
        .unwrap();
    assert!(membership.into_actions().eq(0..ACTIONS));
    assert_eq!(shared, (1, 0));
    assert_eq!(structural.0, quote - exact_work);
    #[cfg(feature = "installed-cquery-diagnostic")]
    assert_eq!(observed, Some([quote, exact_work]));

    let fingerprint_bytes = ACTIONS * size_of::<[u8; 32]>();
    let mut shared = (0, bytes + fingerprint_bytes);
    let (membership, mut structural) = graph
        .select_receipt(
            &seeds,
            &mut shared,
            #[cfg(feature = "installed-cquery-diagnostic")]
            &mut None,
        )
        .unwrap();
    let mut provider_checks = 0;
    let result = Commitment::fingerprint_membership(
        membership,
        &mut shared,
        &mut structural,
        |_, shared, structural| {
            structural.visit_declarations(shared, 2)?;
            provider_checks += 1;
            charge(shared, 1, 0)?;
            Ok([0; 32])
        },
    );
    assert_eq!(result, Err(WORK));
    assert_eq!(provider_checks, 1);
    assert_eq!(shared, (0, 0));
    assert_eq!(structural.0, quote - exact_work - 4);
    assert!(matches!(
        graph.select_receipt(
            &seeds,
            &mut (1, bytes - 1),
            #[cfg(feature = "installed-cquery-diagnostic")]
            &mut None,
        ),
        Err(BYTES)
    ));
    seeds.insert(ACTIONS as u32);
    assert!(matches!(
        graph.select_receipt(
            &seeds,
            &mut (1, bytes),
            #[cfg(feature = "installed-cquery-diagnostic")]
            &mut None,
        ),
        Err(BINDING)
    ));
}

#[test]
fn unselected_alias_of_unsupported_producer_does_not_abort_capture() {
    let mut budget = (1_000, 8_192);
    let mut graph = PrerequisiteGraph::new(3, 0, &mut budget).unwrap();
    graph
        .record(Admission::Unsupported, &mut budget, |_| Ok(()))
        .unwrap();
    graph
        .record(
            Admission::Equivalent { representative: 0 },
            &mut budget,
            |_| Ok(()),
        )
        .unwrap();
    graph
        .record(Admission::Execute { deferred: None }, &mut budget, |_| {
            Ok(())
        })
        .unwrap();
    assert_eq!(
        graph
            .select([2], &mut budget)
            .unwrap()
            .into_actions()
            .collect::<Vec<_>>(),
        [2]
    );
    assert!(matches!(graph.select([1], &mut budget), Err(FAMILY)));
}

#[test]
fn prerequisite_edge_pages_preflight_partial_final_page() {
    let mut budget = (
        100,
        2 * size_of::<Vec<u16>>() + (EDGE_PAGE_CELLS + 1) * size_of::<u16>(),
    );
    let mut edges = EdgePages::new(EDGE_PAGE_CELLS + 1, &mut budget).unwrap();
    for index in 0..EDGE_PAGE_CELLS {
        edges.push(index as u16, &mut budget).unwrap();
    }
    let mut short = (budget.0, budget.1 - 1);
    assert_eq!(edges.push(17, &mut short), Err(BYTES));
    assert_eq!(edges.len, EDGE_PAGE_CELLS);
    assert_eq!(edges.at(EDGE_PAGE_CELLS - 1), (EDGE_PAGE_CELLS - 1) as u16);
    edges.push(17, &mut budget).unwrap();
    assert_eq!(edges.len, EDGE_PAGE_CELLS + 1);
    assert_eq!(edges.at(EDGE_PAGE_CELLS), 17);
}

#[test]
fn refused_member_does_not_attach_a_partial_row() {
    let mut budget = (1_000, 8_192);
    let mut graph = PrerequisiteGraph::new(3, 4, &mut budget).unwrap();
    graph
        .record(Admission::Execute { deferred: None }, &mut budget, |_| {
            Ok(())
        })
        .unwrap();
    graph
        .record(Admission::Execute { deferred: None }, &mut budget, |edge| {
            edge(0)
        })
        .unwrap();
    let row = Admission::Execute { deferred: None };
    assert_eq!(
        graph.record(row, &mut budget, |edge| {
            edge(1)?;
            let _ = edge(3);
            Ok(())
        }),
        Err(BINDING)
    );
    assert!(matches!(graph.select([2], &mut budget), Err(BINDING)));
    graph
        .record(Admission::Execute { deferred: None }, &mut budget, |_| {
            Ok(())
        })
        .unwrap();
    assert_eq!(
        graph
            .select([2], &mut budget)
            .unwrap()
            .into_actions()
            .collect::<Vec<_>>(),
        [2]
    );
}
