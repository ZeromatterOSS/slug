//! Shared guarded occurrence coordinates and ordered native File slots.

use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValueKind;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use starlark_map::small_map::SmallMap;

pub(super) type FileOccurrenceOrdinals = SmallMap<AnalysisDepsetOccurrence, ()>;

/// The same guarded occurrence is used by a native DAG and its published
/// descriptor. Neither physical node identity nor File content is this key.
pub(super) fn file_occurrence_ordinal(
    ordinals: &mut FileOccurrenceOrdinals,
    limit: usize,
    occurrence: AnalysisDepsetOccurrence,
    reserve: impl FnOnce(&mut FileOccurrenceOrdinals) -> Result<(), GraphReceiptError>,
) -> Result<u32, GraphReceiptError> {
    if let Some(index) = ordinals.get_index_of(&occurrence) {
        return u32::try_from(index).map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows));
    }
    let index = ordinals.len();
    if index >= limit {
        return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
    }
    let ordinal =
        u32::try_from(index).map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
    reserve(ordinals)?;
    ordinals.insert(occurrence, ());
    Ok(ordinal)
}

pub(super) enum NativeFileSlot<'a> {
    Direct(&'a AnalysisArtifact),
    Transitive(AnalysisDepset),
}

/// Read one ordered successor. Callers separately admit File kind, provenance
/// and root custody as required by their own receipt.
pub(super) fn native_file_slot<'a>(
    slot: AnalysisDepsetSuccessor<'a>,
    refusal: &'static str,
) -> Result<NativeFileSlot<'a>, GraphReceiptError> {
    match slot {
        AnalysisDepsetSuccessor::Direct(value) => match value.kind() {
            AnalysisValueKind::Artifact(file) => Ok(NativeFileSlot::Direct(file)),
            _ => Err(GraphReceiptError::Unsupported(refusal)),
        },
        AnalysisDepsetSuccessor::Transitive(child) => Ok(NativeFileSlot::Transitive(child)),
    }
}

#[test]
fn file_occurrence_domain_joins_native_and_sealed_without_equating_slots() {
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisValueType;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::published_value::*;

    // The ordinal domain under test is the depset occurrence, with two
    // separate original slots and no frozen anchor proof.
    #[derive(Debug)]
    struct TestOriginalSlots;
    impl PublishedOriginalBinding for TestOriginalSlots {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn root_count(&self) -> usize {
            2
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
    }

    let native = AnalysisDepset::empty(DepsetOrder::Postorder);
    let mut builder = PublishedValueArenaBuilder::new();
    let same = builder.reserve().unwrap();
    let independent = builder.reserve().unwrap();
    for (id, occurrence) in [
        (same, native.occurrence()),
        (independent, AnalysisDepsetOccurrence::new()),
    ] {
        builder
            .set_depset(
                id,
                DepsetOrder::Postorder,
                AnalysisValueType::Empty,
                0,
                occurrence,
                &[],
            )
            .unwrap();
        builder
            .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
    }
    let arena = builder.seal(Arc::new(TestOriginalSlots)).unwrap();
    assert_ne!(arena.original_slot(same), arena.original_slot(independent));
    let (PublishedNode::Depset(same), PublishedNode::Depset(independent)) =
        (arena.node(same).unwrap(), arena.node(independent).unwrap())
    else {
        panic!("expected exact descriptor rows");
    };
    assert_eq!(same.order, independent.order);
    assert_eq!(same.element_type, independent.element_type);
    let mut ids = FileOccurrenceOrdinals::with_capacity(2);
    assert_eq!(
        file_occurrence_ordinal(&mut ids, 2, native.occurrence(), |_| Ok(())),
        Ok(0)
    );
    assert_eq!(
        file_occurrence_ordinal(&mut ids, 2, same.occurrence.clone(), |_| unreachable!()),
        Ok(0)
    );
    let unavailable = GraphReceiptError::Limit(GraphReceiptLimit::Visits);
    assert_eq!(
        file_occurrence_ordinal(&mut ids, 2, independent.occurrence.clone(), |_| Err(
            unavailable
        )),
        Err(unavailable)
    );
    assert_eq!(ids.len(), 1);
    assert_eq!(
        file_occurrence_ordinal(&mut ids, 2, independent.occurrence.clone(), |_| Ok(())),
        Ok(1)
    );
    assert_eq!(
        file_occurrence_ordinal(
            &mut ids,
            2,
            AnalysisDepsetOccurrence::new(),
            |_| unreachable!()
        ),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows)),
    );
}
