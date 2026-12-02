use slug_identity_v2::CanonicalLabel;

use super::super::import_accounting::tests::finish;
use super::*;
use crate::AnalysisArtifact;
use crate::AnalysisDepset;
use crate::AnalysisValue;
use crate::DefaultInfo;
use crate::DepsetOrder;
use crate::RunfilesOccurrence;

fn files() -> AnalysisDepset {
    AnalysisDepset::new(
        DepsetOrder::Default,
        vec![AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse("@@//pkg:file").unwrap(),
        ))],
        Vec::new(),
    )
    .unwrap()
}

fn row(builder: &mut PublishedValueArenaBuilder, node: PublishedNode) -> PublishedNodeId {
    let id = builder.reserve().unwrap();
    builder.set_node(id, node).unwrap();
    builder
        .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
        .unwrap();
    id
}

fn hidden_files(
    builder: &mut PublishedValueArenaBuilder,
    files: PurePublishedFilesToRun,
) -> PublishedNodeId {
    let values = builder.append_edges(&[]).unwrap();
    row(
        builder,
        PublishedNode::Provider(PublishedProvider {
            identity: crate::ProviderIdentity::builtin("DefaultInfo"),
            has_schema: false,
            names: Arc::from([]),
            values,
            files_to_run: Some(files),
        }),
    )
}

#[test]
fn sealed_file_backings_pay_every_reference_and_only_share_exact_stores() {
    let shared = files();
    let distinct = files();
    assert_eq!(shared.to_list(), distinct.to_list());
    assert!(!shared.shares_store_with(&distinct));
    let mut producer = PublishedValueArenaBuilder::new();
    let certify = |b: &mut PublishedValueArenaBuilder, files| {
        b.files_to_run_atom(DefaultInfo::from_files(files).unwrap().files_to_run)
            .unwrap()
    };
    let hidden = certify(&mut producer, shared.clone());
    let unrelated = certify(&mut producer, distinct);
    let body = hidden.retained_visits() - 2; // One wrapper and one store reference.
    assert!(body > 1);
    assert_eq!(hidden.retained_visits(), unrelated.retained_visits());
    drop(producer);

    let mut a = PublishedValueArenaBuilder::new();
    hidden_files(&mut a, hidden.clone());
    hidden_files(&mut a, hidden.clone());
    let a = finish(a).unwrap();
    assert_eq!(a.0.file_backings.stores.len(), 1);
    assert_eq!(a.0.file_backings.repeated_visits, body);
    assert_eq!(a.shape().visits + body, a.0.local_shape.visits);

    let mut b = PublishedValueArenaBuilder::new();
    let view = hidden_files(&mut b, unrelated);
    let provider = b
        .provider_value_atom(ProviderValue::FilesToRunProvider(
            DefaultInfo::from_files(shared).unwrap().files_to_run,
        ))
        .unwrap();
    row(
        &mut b,
        PublishedNode::ConfiguredTarget {
            identity: crate::AnalysisTargetIdentity::null(
                CanonicalLabel::parse("@@//pkg:target").unwrap(),
            ),
            providers: Arc::from([PublishedTargetProvider::Native {
                provider,
                view: PublishedEdge::Local(view),
            }]),
        },
    );
    let b = finish(b).unwrap();
    assert_eq!(b.0.file_backings.stores.len(), 2);
    assert_eq!(b.shape().visits, b.0.local_shape.visits);

    let mut importer = PublishedValueArenaBuilder::new();
    importer.import(a.clone()).unwrap();
    importer.import(b.clone()).unwrap();
    let raw_imports = a.0.local_shape.visits + b.0.local_shape.visits;
    assert_eq!(
        importer.cached_import_visits(),
        Some(raw_imports - 2 * body)
    );
    hidden_files(&mut importer, hidden);
    let complete = finish(importer).unwrap();
    assert_eq!(
        complete.shape().visits,
        raw_imports + complete.0.local_shape.visits - 3 * body
    );
}

#[test]
fn standalone_native_rows_share_closed_store_bodies_with_hidden_providers() {
    let shared = files();
    let mut a = PublishedValueArenaBuilder::new();
    let depset = a
        .native_atom(AnalysisValue::depset(shared.clone()))
        .unwrap();
    let body = shared.file_body_visits() as usize;
    assert!(body > 1);
    row(&mut a, PublishedNode::Native(depset));
    let runfiles = RetainedRunfiles {
        files: shared.clone(),
        ..RetainedRunfiles::empty()
    };
    let runfiles = a
        .native_atom(AnalysisValue::runfiles(runfiles, RunfilesOccurrence::new()))
        .unwrap();
    row(&mut a, PublishedNode::Native(runfiles));
    let a = finish(a).unwrap();
    assert_eq!(a.0.file_backings.repeated_visits, body);
    assert_eq!(a.shape().visits + body, a.0.local_shape.visits);

    let mut b = PublishedValueArenaBuilder::new();
    let distinct = files();
    assert!(!shared.shares_store_with(&distinct));
    assert_eq!(shared.to_list(), distinct.to_list());
    let depset = b.native_atom(AnalysisValue::depset(distinct)).unwrap();
    row(&mut b, PublishedNode::Native(depset));
    let provider = b
        .files_to_run_atom(DefaultInfo::from_files(shared).unwrap().files_to_run)
        .unwrap();
    hidden_files(&mut b, provider);
    let b = finish(b).unwrap();
    assert_eq!(b.shape().visits, b.0.local_shape.visits);

    for (first, second) in [(&a, &b), (&b, &a)] {
        let mut importer = PublishedValueArenaBuilder::new();
        importer.import(first.clone()).unwrap();
        importer.import(second.clone()).unwrap();
        assert_eq!(
            importer.cached_import_visits(),
            Some(a.0.local_shape.visits + b.0.local_shape.visits - 2 * body)
        );
    }
}
