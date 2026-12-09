//! Full optional label provenance is forecast before native retention.
use slug_identity_v2::ApparentLabel;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::RepositoryMapping;
use slug_identity_v2::RepositoryMappingId;

use super::*;

fn labels() -> (CanonicalLabel, CanonicalLabel, usize) {
    let id = "retained-mapping-identity-".repeat(64);
    let mapping = RepositoryMapping::new(RepositoryMappingId::new(id).unwrap());
    let mapped = ApparentLabel::parse("//pkg:leaf")
        .unwrap()
        .resolve(&mapping);
    let plain = CanonicalLabel::parse("@@//pkg:leaf").unwrap();
    assert_eq!(mapped.package(), plain.package());
    assert_eq!(mapped.target(), plain.target());
    (plain, mapped, mapping.id().retained_capacity_bytes())
}

fn shape(value: &AnalysisValue) -> PublicationShape {
    let mut builder = PublishedValueArenaBuilder::new();
    builder.audit_native(value).unwrap();
    builder.local_shape()
}

#[test]
fn optional_label_mapping_identity_charges_full_bytes_and_one_text_visit_edge() {
    let (plain, mapped, length) = labels();
    let plain = AnalysisValue::label(plain);
    let mapped = AnalysisValue::label(mapped);
    let before = shape(&plain);
    let after = shape(&mapped);
    assert_eq!(
        after.bytes - before.bytes,
        length + std::mem::size_of::<compact_str::CompactString>()
    );
    assert_eq!(after.visits - before.visits, 1);
    assert_eq!(after.edges - before.edges, 1);
    assert_eq!(after.nodes, before.nodes);
    assert_eq!(after.depth, before.depth);
    assert_ne!(plain, mapped); // Complete native label identity remains unchanged.
}

fn derived_root() -> crate::DerivedArtifactRoot {
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_configuration_v2::native::host::HostPathFlavor;
    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let configuration = slug_configuration_v2::SlugConfiguration::default_target(&host).unwrap();
    crate::DerivedArtifactRoot::bin(configuration).unwrap()
}

fn derived(label: CanonicalLabel) -> AnalysisValue {
    AnalysisValue::artifact(AnalysisArtifact::Derived {
        owner: crate::AnalysisConfiguredTargetKey::new(label, b"cfg".as_slice()),
        output: crate::ActionOutput::new(
            derived_root(),
            "pkg/result",
            crate::ActionOutputKind::File,
        ),
    })
}

#[test]
fn derived_file_reuses_only_the_exact_owner_configuration_audit() {
    let label = CanonicalLabel::parse("@@//pkg:target").unwrap();
    let output =
        crate::ActionOutput::new(derived_root(), "pkg/result", crate::ActionOutputKind::File);
    let shared = output.root().configuration().shared_canonical_bytes();
    let separate: Arc<[u8]> = Arc::from(shared.as_ref());
    assert!(!Arc::ptr_eq(&shared, &separate));
    let file = |configuration| {
        AnalysisValue::artifact(AnalysisArtifact::Derived {
            owner: crate::AnalysisConfiguredTargetKey::new(label.clone(), configuration),
            output: output.clone(),
        })
    };
    let common = file(shared.clone());
    let foreign = file(separate.clone());
    assert_eq!(common, foreign);

    let audit = |value: &AnalysisValue, warm| {
        let mut b = PublishedValueArenaBuilder::new();
        if warm {
            for configuration in [&shared, &separate] {
                b.audit_configuration_backing(configuration, false).unwrap();
            }
        }
        let before = b.charged_visits();
        let atom = b.native_atom_borrowed(value).unwrap();
        (
            b.charged_visits() - before,
            b.local_shape(),
            (atom.retained_visits(), atom.ordinary_depth()),
        )
    };
    let (shared_work, shared_shape, shared_facts) = audit(&common, true);
    let (foreign_work, foreign_shape, foreign_facts) = audit(&foreign, true);
    assert_eq!(foreign_work, shared_work + 1);
    assert_eq!(foreign_facts, shared_facts);
    assert_eq!(foreign_shape.bytes, shared_shape.bytes);
    assert_eq!(foreign_shape.edges, shared_shape.edges);
    assert_eq!(foreign_shape.nodes, shared_shape.nodes);

    let (_, shared_cold, _) = audit(&common, false);
    let (_, foreign_cold, _) = audit(&foreign, false);
    assert_eq!(foreign_cold.bytes, shared_cold.bytes + shared.len());
}

fn nested_source(label: CanonicalLabel) -> AnalysisValue {
    AnalysisValue::depset(
        crate::AnalysisDepset::new(
            crate::DepsetOrder::Default,
            vec![AnalysisValue::artifact(AnalysisArtifact::Source(label))],
            vec![],
        )
        .unwrap(),
    )
}

#[test]
fn label_source_derived_and_nested_artifact_ids_refuse_before_native_retention() {
    let constructors: [fn(CanonicalLabel) -> AnalysisValue; 4] = [
        AnalysisValue::label,
        |label| AnalysisValue::artifact(AnalysisArtifact::Source(label)),
        derived,
        nested_source,
    ];
    for construct in constructors {
        let (plain, mapped, length) = labels();
        let plain = construct(plain);
        let mapped = construct(mapped);
        let baseline = shape(&plain);
        let complete = shape(&mapped);
        assert_eq!(
            complete.bytes - baseline.bytes,
            length + std::mem::size_of::<compact_str::CompactString>()
        );
        // The small fixture leaves room for the complete spelling and only half
        // its separate mapping ID; no large allocation is needed to hit the cap.
        let remaining = baseline.bytes + length / 2;
        let mut control = PublishedValueArenaBuilder::new();
        control.charge_bytes(BYTE_LIMIT - remaining).unwrap();
        assert!(control.native_atom_borrowed(&plain).is_ok());
        let mut limited = PublishedValueArenaBuilder::new();
        limited.charge_bytes(BYTE_LIMIT - remaining).unwrap();
        assert!(matches!(
            limited.native_atom_borrowed(&mapped),
            Err(PublishedValueError::ByteBudget(refusal))
            if !refusal.prior_poisoned()
                && refusal.limit_bytes() == BYTE_LIMIT
                && refusal.checked_total_bytes().is_some_and(|total| total > BYTE_LIMIT)
        ));
        assert!(limited.charged_bytes() <= BYTE_LIMIT);
        assert_eq!(limited.local_shape().nodes, baseline.nodes);
        assert!(limited.charge_bytes(0).is_err()); // Refusal poisons reuse.
    }
}
