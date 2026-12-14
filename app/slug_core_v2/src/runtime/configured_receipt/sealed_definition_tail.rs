//! Transactional ordered definitions for the phase after the baseline index freezes.

use std::cell::Cell;
use std::mem::size_of;

use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use starlark_map::Hashed;

use super::Node;
use super::take_work;

pub(super) enum Probe {
    Found(usize),
    Empty(usize),
}

struct Row {
    key: Hashed<Node>,
    bucket: u16,
}

pub(super) struct LateDefinitions {
    rows: Vec<Row>,
    buckets: Vec<u16>,
    probe_work: Cell<usize>,
}

const BYTES: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Bytes);
const PROBES_PER_UNIT: usize = 4;
const BUCKETS_PER_ROW: usize = 4;
pub(super) const MAX_CAPACITY: usize = (u16::MAX as usize + 1) / BUCKETS_PER_ROW;

fn bucket_count(capacity: usize) -> Option<usize> {
    if capacity == 0 {
        return Some(0);
    }
    // Short sparse probe sequences and a permanently available vacant slot.
    capacity
        .checked_mul(BUCKETS_PER_ROW)?
        .checked_next_power_of_two()
        .filter(|&count| count <= usize::from(u16::MAX) + 1)
}

fn reserve_exact<T>(capacity: usize) -> Result<Vec<T>, GraphReceiptError> {
    let mut values = Vec::new();
    values.try_reserve_exact(capacity).map_err(|_| BYTES)?;
    if values.capacity() != capacity {
        return Err(BYTES);
    }
    Ok(values)
}

impl LateDefinitions {
    pub(super) fn storage_bytes(capacity: usize) -> Option<usize> {
        capacity.checked_mul(size_of::<Row>())?
            .checked_add(bucket_count(capacity)?.checked_mul(size_of::<u16>())?)
    }

    pub(super) fn new(capacity: usize) -> Result<Self, GraphReceiptError> {
        let count = bucket_count(capacity).ok_or(BYTES)?;
        let mut buckets = reserve_exact(count)?;
        buckets.resize(count, 0);
        Ok(Self {
            rows: reserve_exact(capacity)?,
            buckets,
            probe_work: Cell::new(0),
        })
    }

    pub(super) fn probe_work(&self) -> usize {
        self.probe_work.get()
    }

    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn node(&self, index: usize) -> Option<&Node> {
        self.rows.get(index).map(|row| row.key.key())
    }

    pub(super) fn probe(
        &self,
        key: Hashed<&Node>,
        work: &Cell<usize>,
    ) -> Result<Probe, &'static str> {
        if self.buckets.is_empty() {
            return Ok(Probe::Empty(0));
        }
        let hash = key.hash().promote();
        let mask = self.buckets.len() - 1;
        let mut bucket = hash as usize & mask;
        let step = (hash >> 32) as usize | 1;
        for probe in 0..self.buckets.len() {
            if probe != 0 && probe % PROBES_PER_UNIT == 0 {
                take_work(work, 1)?;
                self.probe_work.set(self.probe_work.get() + 1);
            }
            let entry = self.buckets[bucket];
            if entry == 0 {
                return Ok(Probe::Empty(bucket));
            }
            let index = usize::from(entry - 1);
            let row = &self.rows[index];
            if row.key.hash() == key.hash() && row.key.key() == *key.key() {
                return Ok(Probe::Found(index));
            }
            bucket = bucket.wrapping_add(step) & mask;
        }
        unreachable!("reserved sparse index always has an empty bucket")
    }

    pub(super) fn append(&mut self, bucket: usize, key: Hashed<Node>) {
        assert!(self.rows.len() < self.rows.capacity());
        assert_eq!(self.buckets[bucket], 0);
        self.rows.push(Row {
            key,
            // bucket_count carries at most u16::MAX + 1 slots.
            bucket: bucket as u16,
        });
        // At most one quarter of the buckets can hold a live row.
        self.buckets[bucket] = self.rows.len() as u16;
    }

    pub(super) fn truncate(&mut self, len: usize) {
        // An append occupied the first vacant slot on its probe sequence.
        // Reverse order removes each new slot after every dependent append.
        while self.rows.len() > len {
            let row = self.rows.pop().unwrap();
            self.buckets[usize::from(row.bucket)] = 0;
        }
    }
}

#[cfg(test)]
#[test]
fn collision_chains_keep_their_exact_prefix_after_repeated_rollback() {
    use slug_build_api_v2::CcHeaderInfo;
    use starlark_map::StarlarkHashValue;

    let mut index = LateDefinitions::new(10).unwrap();
    let hash = StarlarkHashValue::new_unchecked(71);
    let header = || Node::Header(CcHeaderInfo::create(Default::default(), false, &[]).unwrap());
    let work = Cell::new(super::MAX_WORK);
    let append = |index: &mut LateDefinitions, key: Node| {
        let node = Hashed::new_unchecked(hash, key);
        let Probe::Empty(bucket) = index.probe(node.as_ref(), &work).unwrap() else {
            panic!("independent header must get its own definition");
        };
        index.append(bucket, node);
    };
    let first = header();
    let second = header();
    append(&mut index, first.clone());
    append(&mut index, second.clone());
    for _ in 0..100 {
        for _ in 0..8 {
            append(&mut index, header());
        }
        assert!(
            index.probe(Hashed::new_unchecked(hash, &header()), &Cell::new(0)).is_err()
        );
        index.truncate(2);
        assert!(matches!(
            index.probe(Hashed::new_unchecked(hash, &second), &Cell::new(0)),
            Ok(Probe::Found(1))
        ));
    }
    assert!(matches!(
        index.probe(Hashed::new_unchecked(hash, &first), &Cell::new(0)),
        Ok(Probe::Found(0))
    ));
    assert_eq!(index.probe_work(), 800);
    assert_eq!(super::MAX_WORK - work.get(), index.probe_work());
}

#[cfg(test)]
#[test]
fn underfilled_baseline_keeps_its_whole_allocation_in_the_peak_quote() {
    use super::CcInfos;
    use super::LEGACY_LATE_DEFINITIONS;
    use super::MAX_NODES;
    use super::MAX_SCRATCH;
    use super::definition_scratch;

    let mut joint = CcInfos::with_reserved_rust_definitions().unwrap();
    assert_eq!(joint.nodes.capacity(), MAX_NODES);
    assert_eq!(joint.nodes.len(), 0);
    joint.open_rust_definition_suffix().unwrap();
    let capacity = joint.ordinals.capacity();
    for (index, rows) in [
        (joint.late.as_ref().unwrap(), LEGACY_LATE_DEFINITIONS),
        (joint.final_late.as_ref().unwrap(), capacity - LEGACY_LATE_DEFINITIONS),
    ] {
        assert_eq!(index.rows.capacity(), rows);
        assert_eq!(index.buckets.capacity(), bucket_count(rows).unwrap());
        let actual = index.rows.capacity() * size_of::<Row>()
            + index.buckets.capacity() * size_of::<u16>();
        assert_eq!(LateDefinitions::storage_bytes(rows), Some(actual));
    }
    assert!(definition_scratch(MAX_NODES, capacity).unwrap() <= MAX_SCRATCH);
}
