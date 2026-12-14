//! Transactional ordered definitions for the phase after the baseline index freezes.

use std::cell::Cell;

use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use starlark_map::Hashed;
use starlark_map::reversible_index::Entry;
use starlark_map::reversible_index::ReversibleIndex;

use super::Node;
use super::take_work;

type Index = ReversibleIndex<Node, 4>;
pub(super) type Probe<'a> = Entry<'a, Node, 4>;
pub(super) const MAX_CAPACITY: usize = Index::MAX_CAPACITY;

pub(super) struct LateDefinitions {
    index: Index,
    probe_work: Cell<usize>,
}

impl LateDefinitions {
    pub(super) fn storage_bytes(capacity: usize) -> Option<usize> {
        Index::quote(capacity).map(|(_, bytes)| bytes)
    }

    pub(super) fn new(capacity: usize) -> Result<Self, GraphReceiptError> {
        let index = Index::try_new(capacity)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Self { index, probe_work: Cell::new(0) })
    }

    pub(super) fn probe_work(&self) -> usize {
        self.probe_work.get()
    }

    pub(super) fn len(&self) -> usize {
        self.index.len()
    }

    pub(super) fn node(&self, index: usize) -> Option<&Node> {
        self.index.key(index)
    }

    fn charge<'a>(
        work: &'a Cell<usize>,
        probe_work: &'a Cell<usize>,
    ) -> impl FnMut() -> Result<(), &'static str> + use<'a> {
        let mut first = true;
        move || {
            // Preserve the existing definition visit's first group allowance.
            if std::mem::take(&mut first) {
                return Ok(());
            }
            take_work(work, 1)?;
            probe_work.set(probe_work.get() + 1);
            Ok(())
        }
    }

    pub(super) fn find(
        &self,
        key: Hashed<&Node>,
        work: &Cell<usize>,
    ) -> Result<Option<usize>, &'static str> {
        self.index.find(key, Self::charge(work, &self.probe_work))
    }

    pub(super) fn entry(
        &mut self,
        key: Hashed<Node>,
        work: &Cell<usize>,
    ) -> Result<Probe<'_>, &'static str> {
        self.index.entry(key, Self::charge(work, &self.probe_work))
    }

    pub(super) fn truncate(&mut self, len: usize) {
        self.index.truncate(len);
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
        let Probe::Vacant(entry) = index.entry(node, &work).unwrap() else {
            panic!("independent header must get its own definition");
        };
        entry.insert(|| Ok::<_, &'static str>(())).unwrap().unwrap();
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
            index.find(Hashed::new_unchecked(hash, &header()), &Cell::new(0)).is_err()
        );
        index.truncate(2);
        assert!(matches!(
            index.find(Hashed::new_unchecked(hash, &second), &Cell::new(0)),
            Ok(Some(1))
        ));
    }
    assert!(matches!(
        index.find(Hashed::new_unchecked(hash, &first), &Cell::new(0)),
        Ok(Some(0))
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
        assert_eq!(index.index.capacity(), rows);
        let (buckets, bytes) = Index::quote(rows).unwrap();
        assert_eq!(buckets, if rows == 0 { 0 } else { (4 * rows).next_power_of_two() });
        assert_eq!(LateDefinitions::storage_bytes(rows), Some(bytes));
    }
    assert!(definition_scratch(MAX_NODES, capacity).unwrap() <= MAX_SCRATCH);
}
