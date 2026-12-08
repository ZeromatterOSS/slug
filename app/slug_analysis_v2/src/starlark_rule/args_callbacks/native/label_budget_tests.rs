use std::sync::Arc;

use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
use slug_identity_v2::ApparentLabel;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::RepositoryMapping;
use slug_identity_v2::RepositoryMappingId;
use starlark::environment::Module;
use starlark::values::Value;

use super::pure_candidate;

fn labels() -> (CanonicalLabel, CanonicalLabel, usize) {
    let id = "complete-copy-provenance".repeat(64);
    let mapping = RepositoryMapping::new(RepositoryMappingId::new(&id).unwrap());
    (
        CanonicalLabel::parse("@@//pkg:leaf").unwrap(),
        ApparentLabel::parse("//pkg:leaf")
            .unwrap()
            .resolve(&mapping),
        mapping.id().retained_capacity_bytes(),
    )
}
fn value<'v>(module: &'v Module, label: CanonicalLabel, route: usize, path: &str) -> Value<'v> {
    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::ActionOutputKind;
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    if route == 0 {
        return slug_loading_v2::provider::alloc_starlark_label(module.heap(), label);
    }
    let artifact = if route == 1 {
        AnalysisArtifact::Source(label)
    } else {
        let owner = if route == 2 {
            AnalysisConfiguredTargetKey::new(label, b"cfg".as_slice())
        } else {
            AnalysisConfiguredTargetKey::new(
                CanonicalLabel::parse("@@//pkg:owner").unwrap(),
                b"cfg".as_slice(),
            )
            .with_toolchain_execution_platform(Arc::new(label))
        };
        AnalysisArtifact::Derived {
            owner,
            output: ActionOutput::new(
                crate::analysis_value::test_artifact_root(),
                path,
                ActionOutputKind::File,
            ),
        }
    };
    module
        .heap()
        .alloc_simple(slug_loading_v2::subrule_invocation::AnalysisArtifactValue::new(artifact))
}
fn bytes<'v>(module: &'v Module, value: Value<'v>) -> usize {
    let mut builder = PublishedValueArenaBuilder::new();
    let mut remaining = 65536;
    assert!(pure_candidate(module, &mut builder, &mut remaining, value, 0).unwrap());
    builder.charged_bytes()
}
fn file_retention_pays_label_and_output_bytes<'v>(
    module: &'v Module,
    plain: Value<'v>,
    expanded: Value<'v>,
    added: usize,
) {
    use slug_loading_v2::subrule_invocation::AnalysisArtifactValue;

    assert_eq!(bytes(module, plain), bytes(module, expanded));
    let plain = AnalysisArtifactValue::from_starlark(plain)
        .unwrap()
        .analysis_value();
    let expanded = AnalysisArtifactValue::from_starlark(expanded)
        .unwrap()
        .analysis_value();
    pays_at_retention(plain, expanded, added);
}

fn pays_at_retention(
    plain: &slug_build_api_v2::AnalysisValue,
    expanded: &slug_build_api_v2::AnalysisValue,
    added: usize,
) {
    let retained_bytes = |value| {
        let mut builder = PublishedValueArenaBuilder::new();
        builder.native_atom_borrowed(value).unwrap();
        builder.charged_bytes()
    };
    let baseline = retained_bytes(plain);
    assert_eq!(retained_bytes(expanded) - baseline, added);
    for (value, succeeds) in [(plain, true), (expanded, false)] {
        let mut builder = PublishedValueArenaBuilder::new();
        builder
            .charge_bytes(slug_build_api_v2::published_value::BYTE_LIMIT - baseline - added / 2)
            .unwrap();
        assert_eq!(builder.native_atom_borrowed(value).is_ok(), succeeds);
    }
}

#[test]
fn labels_and_files_pay_complete_mapping_ids_at_retention() {
    let module = Module::new();
    let (plain, mapped, added) = labels();
    assert_eq!(
        bytes(&module, value(&module, plain.clone(), 0, "pkg/output")),
        bytes(&module, value(&module, mapped.clone(), 0, "pkg/output"))
    );
    let mapping_record = added + std::mem::size_of::<compact_str::CompactString>();
    pays_at_retention(
        &slug_build_api_v2::AnalysisValue::label(plain.clone()),
        &slug_build_api_v2::AnalysisValue::label(mapped.clone()),
        mapping_record,
    );
    for route in 1..4 {
        file_retention_pays_label_and_output_bytes(
            &module,
            value(&module, plain.clone(), route, "pkg/output"),
            value(&module, mapped.clone(), route, "pkg/output"),
            mapping_record,
        );
    }
}

#[test]
fn shared_derived_file_pays_its_full_output_path_at_retention() {
    let module = Module::new();
    let (label, _, _) = labels();
    let long_path = "pkg/".to_owned() + &"output".repeat(128);
    file_retention_pays_label_and_output_bytes(
        &module,
        value(&module, label.clone(), 2, "pkg/output"),
        value(&module, label, 2, &long_path),
        long_path.len() - "pkg/output".len(),
    );
}
