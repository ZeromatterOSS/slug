//! Real observed certificates exercise the private registration merge owner.
use slug_workspace_v2::PathObservationEpochError;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;

use super::*;

#[test]
fn registration_label_merge_keeps_complete_mapping_identity() {
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;

    let mapping = RepositoryMapping::new(RepositoryMappingId::new("root-map").unwrap());
    let mapped = slug_identity_v2::ApparentLabel::parse("//pkg:platform")
        .unwrap()
        .resolve(&mapping);
    let plain = CanonicalLabel::parse("@@//pkg:platform").unwrap();
    assert_eq!(mapped.to_string(), plain.to_string());
    assert_ne!(mapped, plain);

    let source = |label| ModuleRegistrationExpansion {
        labels: Ok(Arc::from([label])),
        ambiguities: Arc::from([]),
    };
    let preferred = source(mapped.clone());
    let fallback = source(plain.clone());
    assert_eq!(
        preferred.merge_labels(&fallback).unwrap().as_ref(),
        &[mapped, plain],
    );
}

fn scratch() -> ExpansionScratch {
    ExpansionScratch::new(
        NormalizedAbsolutePath::new("/workspace").unwrap(),
        ModuleRegistrationFamily::Toolchains,
        ObservationMode::Observed,
    )
}
fn reference(
    left: &PathObservationEpoch,
    right: &PathObservationEpoch,
) -> Result<PathObservationEpoch, PathObservationEpochError> {
    PathObservationEpoch::from_shared(
        left.observations()
            .iter()
            .chain(right.observations())
            .map(|(demand, result)| (demand.dupe(), result.dupe())),
    )
}
fn full_facts(actual: &PathObservationEpoch, expected: &PathObservationEpoch) {
    assert_eq!(actual, expected);
    assert_eq!(actual.observations().len(), expected.observations().len());
    for (demand, result) in expected.observations() {
        assert!(Arc::ptr_eq(actual.get(demand).unwrap(), result));
    }
}
fn merge(scratch: &mut ExpansionScratch, incoming: &PathObservationEpoch) {
    assert!(scratch.merge(incoming).is_ok());
}

fn finish(scratch: ExpansionScratch) -> PathObservationEpoch {
    let SourcePreparationOutcome::Complete(Ok((_, observations))) = scratch.finish(None) else {
        panic!("successful expansion publishes observations");
    };
    observations
}

#[tokio::test]
async fn observed_certificate_noop_merges_retain_registration_map_owner() {
    let certificate =
        crate::registration_expansion_tests::observed_certificate_for_merge_test().await;
    let foreign = PathObservationEpoch::from_shared(
        certificate
            .observations()
            .iter()
            .map(|(demand, result)| (demand.dupe(), Arc::new(result.as_ref().clone()))),
    )
    .unwrap();
    let subset = PathObservationEpoch::from_shared(
        foreign
            .observations()
            .iter()
            .take(1)
            .map(|(demand, result)| (demand.dupe(), result.dupe())),
    )
    .unwrap();
    let empty = PathObservationEpoch::empty();
    for incoming in [&certificate, &empty, &foreign, &subset] {
        let expected = reference(&certificate, incoming).unwrap();
        let mut scratch = scratch();
        merge(&mut scratch, &certificate);
        merge(&mut scratch, incoming);
        let observations = finish(scratch);
        full_facts(&observations, &expected);
        assert!(std::ptr::eq(
            observations.observations(),
            certificate.observations()
        ));
    }
}

#[tokio::test]
async fn observed_certificate_superset_growth_reuses_complete_right_map() {
    let certificate =
        crate::registration_expansion_tests::observed_certificate_for_merge_test().await;
    assert!(certificate.observations().len() > 1);
    let subset = PathObservationEpoch::from_shared(
        certificate
            .observations()
            .iter()
            .take(1)
            .map(|(demand, result)| (demand.dupe(), result.dupe())),
    )
    .unwrap();
    let expected = reference(&subset, &certificate).unwrap();
    let mut scratch = scratch();
    merge(&mut scratch, &subset);
    merge(&mut scratch, &certificate);
    let observations = finish(scratch);
    full_facts(&observations, &expected);
    full_facts(&observations, &certificate);
    assert!(std::ptr::eq(
        observations.observations(),
        certificate.observations()
    ));
}

#[tokio::test]
async fn observed_certificate_growth_and_sorted_conflict_match_constructor() {
    let certificate =
        crate::registration_expansion_tests::observed_certificate_for_merge_test().await;
    let middle = certificate.observations().len() / 2;
    let left = PathObservationEpoch::from_shared(
        certificate
            .observations()
            .iter()
            .take(middle)
            .map(|(d, r)| (d.dupe(), r.dupe())),
    )
    .unwrap();
    let right = PathObservationEpoch::from_shared(
        certificate
            .observations()
            .iter()
            .skip(middle)
            .chain(left.observations().iter().take(1))
            .map(|(d, r)| (d.dupe(), r.dupe())),
    )
    .unwrap();
    let mut scratch = scratch();
    merge(&mut scratch, &left);
    let expected = reference(&left, &right).unwrap();
    full_facts(&expected, &certificate);
    merge(&mut scratch, &right);

    let demands = certificate
        .observations()
        .iter()
        .filter(|(demand, result)| {
            demand.operation() == PathObservationOperation::Lstat
                && matches!(
                    result.as_ref(),
                    PathObservationResult::Lstat(PathOperationResult::Present(_))
                )
        })
        .take(2)
        .map(|(demand, _)| demand.dupe())
        .collect::<Vec<_>>();
    assert_eq!(demands.len(), 2);
    // Valid individual facts deliberately disagree with two retained facts.
    // Reverse input order to discriminate sorted conflict selection.
    let conflicts = PathObservationEpoch::from_shared(demands.iter().rev().map(|demand| {
        (
            demand.dupe(),
            Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing)),
        )
    }))
    .unwrap();
    let conflict = reference(&expected, &conflicts).unwrap_err();
    assert_eq!(
        conflict,
        PathObservationEpochError::ConflictingDemand(demands[0].dupe())
    );
    let Err(DriverBreak::Outer(ModuleRegistrationExpansionObservationError::Frontier(actual))) =
        scratch.merge(&conflicts)
    else {
        panic!("conflict must retain the registration frontier error")
    };
    assert_eq!(actual, ObservedPathFrontierError::Epoch(conflict));
    full_facts(&finish(scratch), &expected);
}

#[tokio::test]
async fn observed_certificate_unique_disjoint_growth_retains_left_controller() {
    let certificate =
        crate::registration_expansion_tests::observed_certificate_for_merge_test().await;
    let middle = certificate.observations().len() / 2;
    assert!(middle > 0);
    let left = PathObservationEpoch::from_shared(
        certificate
            .observations()
            .iter()
            .take(middle)
            .map(|(demand, result)| (demand.dupe(), result.dupe())),
    )
    .unwrap();
    let right = PathObservationEpoch::from_shared(
        certificate
            .observations()
            .iter()
            .skip(middle)
            .map(|(demand, result)| (demand.dupe(), result.dupe())),
    )
    .unwrap();
    assert!(!right.observations().is_empty());
    assert!(
        left.observations()
            .keys()
            .all(|key| right.get(key).is_none())
    );
    let expected = reference(&left, &right).unwrap();
    let mut scratch = scratch();
    merge(&mut scratch, &left);
    // The certificate/reference retain rows, not this subset's map controller.
    // Do not clone the scratch epoch or create a Weak controller observer.
    let old_controller = std::ptr::from_ref(left.observations());
    drop(left);
    merge(&mut scratch, &right);
    let observations = finish(scratch);
    full_facts(&observations, &expected);
    full_facts(&observations, &certificate);
    // This genuine fixture contains ordinary path keys. Establish their exact
    // original shared path buffers and result owners before testing map work.
    for ((actual_key, actual_result), (original_key, original_result)) in observations
        .observations()
        .iter()
        .zip(certificate.observations())
    {
        assert_eq!(actual_key, original_key);
        assert!(actual_key.image_path().is_none());
        assert!(actual_key.windows_long_path_input().is_none());
        assert!(std::ptr::eq(
            actual_key.path().as_path(),
            original_key.path().as_path(),
        ));
        assert!(Arc::ptr_eq(actual_result, original_result));
    }
    assert!(std::ptr::eq(old_controller, observations.observations()));
}
