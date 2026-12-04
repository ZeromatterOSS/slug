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

fn file_store_backings(backings: &RowBackings) -> usize {
    backings
        .entries
        .iter()
        .filter(|entry| entry.body.kind == RowBackingKind::FileStore)
        .count()
}

#[test]
fn sealed_providers_share_the_descriptor_and_keep_each_row_paid() {
    let mut b = PublishedValueArenaBuilder::new();
    let new_identity =
        || crate::ProviderIdentity::user(crate::ProviderId::new("//pkg:defs.bzl", "Info").unwrap());
    let identity = new_identity();
    for (identity, has_schema) in [
        (identity.clone(), false),
        (identity, true),
        (new_identity(), false),
    ] {
        let values = b.append_edges(&[]).unwrap();
        row(
            &mut b,
            PublishedNode::Provider(PublishedProvider {
                identity: identity.into(),
                has_schema,
                names: Arc::from([]),
                values,
                files_to_run: None,
            }),
        );
    }
    let arena = finish(b).unwrap();
    let [
        PublishedNode::Provider(first),
        PublishedNode::Provider(second),
        PublishedNode::Provider(other),
    ] = [0, 1, 2].map(|index| arena.node(PublishedNodeId::new(index).unwrap()).unwrap())
    else {
        panic!("expected the three installed provider rows");
    };
    assert_eq!(first.identity, second.identity);
    assert_eq!(first.identity, other.identity);
    assert_ne!(first.has_schema, second.has_schema);
    assert_eq!(arena.0.local_shape.visits - arena.shape().visits, 1);
    assert_eq!(arena.0.row_backings.entries.len(), 2);
}

#[test]
fn fixed_builtin_provider_retains_its_identity_in_the_row() {
    let add_provider = |b: &mut PublishedValueArenaBuilder, identity| {
        let values = b.append_edges(&[]).unwrap();
        row(
            b,
            PublishedNode::Provider(PublishedProvider {
                identity,
                has_schema: false,
                names: Arc::from([]),
                values,
                files_to_run: None,
            }),
        )
    };
    let mut b = PublishedValueArenaBuilder::new();
    let compact = add_provider(
        &mut b,
        PublishedProviderIdentity::Builtin(PublishedBuiltinProviderId::DefaultInfo),
    );
    let arena = finish(b).unwrap();
    assert!(arena.0.row_backings.is_empty());
    assert_eq!(arena.shape().visits, arena.0.local_shape.visits);

    let mut other = PublishedValueArenaBuilder::new();
    let same = add_provider(
        &mut other,
        crate::ProviderIdentity::builtin("DefaultInfo").into(),
    );
    let different = add_provider(
        &mut other,
        PublishedProviderIdentity::Builtin(PublishedBuiltinProviderId::PlatformInfo),
    );
    let other = finish(other).unwrap();
    let compact = arena.value(compact).unwrap();
    assert!(compact.publication_eq(&other.value(same).unwrap()));
    assert!(!compact.publication_eq(&other.value(different).unwrap()));
}

#[test]
fn fixed_provider_names_keep_field_edges_and_omit_name_body() {
    let id = PublishedBuiltinProviderId::DefaultInfo;
    let names = id.fixed_names().unwrap();
    let publish = |names: Arc<[_]>| {
        let mut b = PublishedValueArenaBuilder::new();
        let leaf = b.none_leaf().unwrap();
        let leaf = row(&mut b, leaf);
        let values = b.append_edges(&[PublishedEdge::Local(leaf); 4]).unwrap();
        let root = row(
            &mut b,
            PublishedNode::Provider(PublishedProvider {
                identity: PublishedProviderIdentity::Builtin(id),
                has_schema: false,
                names,
                values,
                files_to_run: None,
            }),
        );
        let arena = finish(b).unwrap();
        (arena.shape().visits, arena.value(root).unwrap())
    };
    let (fixed, compact) = publish(names.clone());
    let (copied, ordinary) = publish(Arc::from(names.as_ref()));
    assert!(compact.publication_eq(&ordinary));
    assert_eq!(copied - fixed, names.len());

    let mut b = PublishedValueArenaBuilder::new();
    let root = b.reserve().unwrap();
    let values = b.append_edges(&[]).unwrap();
    let malformed = PublishedNode::Provider(PublishedProvider {
        identity: PublishedProviderIdentity::Builtin(id),
        has_schema: false,
        names: names.clone(),
        values,
        files_to_run: None,
    });
    assert_eq!(
        b.set_node(root, malformed),
        Err(PublishedValueError::Invalid("field count"))
    );
}

#[test]
fn shared_header_dependency_slices_keep_each_incoming_reference_paid() {
    let header = |deps: Vec<CcHeaderInfo>| {
        CcHeaderInfo::create(
            crate::CcHeaderInfoInput {
                deps: deps.into(),
                ..Default::default()
            },
            false,
            &[],
        )
        .unwrap()
    };
    let publish = |child: CcHeaderInfo| {
        let value = AnalysisValue::cc_header_info(header(vec![child.clone(), child]));
        // Checked atoms can be admitted by a different arena than the draft
        // that produced them. The proof is derived from the installed value.
        let atom = PublishedValueArenaBuilder::new()
            .native_atom(value)
            .unwrap();
        assert_eq!(atom.retained_visits(), 10);
        let mut builder = PublishedValueArenaBuilder::new();
        row(&mut builder, PublishedNode::Native(atom));
        let arena = finish(builder).unwrap();
        assert_eq!(arena.0.local_shape.visits - arena.shape().visits, 3);
        assert_eq!(arena.0.row_backings.entries.len(), 2);
        assert_eq!(
            arena
                .0
                .row_backings
                .entries
                .iter()
                .map(|row| row.body.visits)
                .sum::<u32>(),
            5,
        );
        arena
    };

    let shared = header(vec![header(Vec::new()); 3]);
    let first = publish(shared.clone());
    let aliased = publish(shared);
    let distinct = publish(header(vec![header(Vec::new()); 3]));
    for (second, repeated) in [(aliased, 3), (distinct, 0)] {
        let from_imports = first.shape().visits + second.shape().visits;
        let mut b = PublishedValueArenaBuilder::new();
        b.import(first.clone()).unwrap();
        b.import(second).unwrap();
        let combined = finish(b).unwrap();
        assert_eq!(
            combined.shape().visits - combined.0.local_shape.visits,
            from_imports - repeated,
        );
    }
}

fn hidden_files(
    builder: &mut PublishedValueArenaBuilder,
    files: PurePublishedFilesToRun,
) -> PublishedNodeId {
    let values = builder.append_edges(&[]).unwrap();
    row(
        builder,
        PublishedNode::Provider(PublishedProvider {
            identity: crate::ProviderIdentity::builtin("DefaultInfo").into(),
            has_schema: false,
            names: Arc::from([]),
            values,
            files_to_run: Some(files),
        }),
    )
}

#[test]
fn final_row_merge_reuses_only_the_existing_external_index() {
    let certify = |value| {
        PublishedValueArenaBuilder::new()
            .files_to_run_atom(DefaultInfo::from_files(value).unwrap().into_files_to_run())
            .unwrap()
    };
    let first = certify(files());
    let separate = certify(files());
    let body = first.retained_visits() - 2;
    let mut producer = PublishedValueArenaBuilder::new();
    hidden_files(&mut producer, first.clone());
    let prior = finish(producer).unwrap();

    for imported in [false, true] {
        let mut builder = PublishedValueArenaBuilder::new();
        if imported {
            builder.import(prior.clone()).unwrap();
        }
        hidden_files(&mut builder, first.clone());
        hidden_files(&mut builder, first.clone());
        hidden_files(&mut builder, separate.clone());
        let rows = builder.finish_row_backings();
        assert_eq!(rows.entries.len(), 4);
        assert_eq!(file_store_backings(&rows), 2);
        assert_eq!(rows.repeated_visits, body);
        // Only the repetition summary and potentially overlapping lookups
        // need work at seal. Unique local rows stay in their original list.
        let needed = if imported { 5 } else { 1 };
        while builder.charged_visits() < NODE_LIMIT - needed {
            builder.charge_visit().unwrap();
        }
        let bytes = builder.charged_bytes();
        let (reuse, paid) = builder.count_local_backing_reuse(&[], &rows, &[]).unwrap();
        assert!(paid.is_empty());
        assert_eq!(builder.charged_visits(), NODE_LIMIT);
        assert_eq!(builder.charged_bytes(), bytes);
        assert_eq!(
            reuse.remove_from(2 * body),
            Some(if imported { 0 } else { body }),
        );
    }
}

#[test]
fn singleton_executable_reuses_the_file_payload_and_keeps_logical_equality() {
    assert!(
        std::mem::size_of::<FilesToRunProvider>()
            <= std::mem::size_of::<AnalysisDepset>() + 2 * std::mem::size_of::<usize>()
    );
    let label = CanonicalLabel::parse("@@//pkg:file").unwrap();
    let visits = super::super::super::native::label_visits(&label) as usize;
    let artifact = AnalysisArtifact::Source(label);
    let compact = FilesToRunProvider::single_executable_without_support(artifact.clone());
    let leaf = compact.files().singleton_value().unwrap();
    assert!(compact.executable_file().unwrap().shares_storage_with(leaf));
    let occurrence = compact.to_occurrence();
    assert!(
        occurrence
            .fields()
            .get("executable")
            .unwrap()
            .shares_storage_with(leaf)
    );

    let mut explicit = compact.clone();
    explicit.set_executable(Some(artifact));
    assert_eq!(compact, explicit);
    assert!(compact.publication_eq_with(
        &explicit,
        &mut crate::analysis_value::PublicationEqState::default()
    ));
    let audit = |value: &FilesToRunProvider| {
        PublishedValueArenaBuilder::new()
            .files_to_run_atom_borrowed(value)
            .unwrap()
            .retained_visits()
    };
    assert_eq!(audit(&explicit), audit(&compact) + 1 + visits);
}

fn install_file_default_view(
    b: &mut PublishedValueArenaBuilder,
    files_to_run: PurePublishedFilesToRun,
) -> PublishedNodeId {
    let atom = b.native_atom(AnalysisValue::none()).unwrap();
    let placeholder = row(b, PublishedNode::Native(atom));
    let values = b.append_edges(&[]).unwrap();
    let file_view = row(
        b,
        PublishedNode::Provider(PublishedProvider {
            identity: crate::ProviderIdentity::builtin("FilesToRunProvider").into(),
            names: Arc::from([]),
            values,
            has_schema: false,
            files_to_run: Some(files_to_run),
        }),
    );
    let values = b
        .append_edges(&[
            PublishedEdge::Local(placeholder),
            PublishedEdge::Local(placeholder),
            PublishedEdge::Local(placeholder),
            PublishedEdge::Local(file_view),
        ])
        .unwrap();
    row(
        b,
        PublishedNode::Provider(PublishedProvider {
            identity: crate::ProviderIdentity::builtin("DefaultInfo").into(),
            names: ["data_runfiles", "default_runfiles", "files", "files_to_run"]
                .map(Into::into)
                .into(),
            values,
            has_schema: false,
            files_to_run: None,
        }),
    )
}

#[test]
fn typed_default_uses_the_view_only_for_the_same_file_nodes() {
    let artifact = AnalysisArtifact::Source(CanonicalLabel::parse("@@//pkg:file").unwrap());
    let default = DefaultInfo::from_file_target(artifact.clone());
    let same_contents = DefaultInfo::from_file_target(artifact);
    assert!(!default.has_details());
    assert!(std::ptr::eq(
        default.files(),
        default.files_to_run().files()
    ));
    assert!(std::ptr::eq(
        default.default_runfiles(),
        default.data_runfiles()
    ));
    assert!(std::ptr::eq(
        default.executable().unwrap(),
        default.files_to_run().executable().unwrap(),
    ));
    let mut b = PublishedValueArenaBuilder::new();
    let files_to_run = b
        .files_to_run_atom_borrowed(default.files_to_run())
        .unwrap();
    let view = install_file_default_view(&mut b, files_to_run);
    let value = ProviderValue::DefaultInfo(default.clone());
    let compact = b.target_provider(&value, view).unwrap();
    let PublishedTargetProvider::FileDefault(descriptor) = compact else {
        panic!("the view has the complete typed file default");
    };
    assert!(matches!(
        b.target_provider(&ProviderValue::DefaultInfo(same_contents), view)
            .unwrap(),
        PublishedTargetProvider::Native { .. }
    ));
    let native = PublishedTargetProvider::Native {
        provider: b.provider_value_atom_borrowed(&value).unwrap(),
        view: PublishedEdge::Local(view),
    };
    let file_label = CanonicalLabel::parse("@@//pkg:file").unwrap();
    let identity = crate::AnalysisTargetIdentity::null(file_label.clone());
    let target = |provider| PublishedNode::ConfiguredTarget {
        identity: identity.clone(),
        providers: Arc::from([provider]),
    };
    let compact = b.file_target(&identity, descriptor).unwrap();
    let compact = row(&mut b, compact);
    let other_identity = crate::AnalysisTargetIdentity::null(
        slug_identity_v2::ApparentLabel::parse("//pkg:file")
            .unwrap()
            .resolve(&slug_identity_v2::RepositoryMapping::new(
                slug_identity_v2::RepositoryMappingId::new("another-mapping").unwrap(),
            )),
    );
    assert_eq!(
        identity.label().to_string(),
        other_identity.label().to_string()
    );
    let other = b.file_target(&other_identity, descriptor).unwrap();
    let other = row(&mut b, other);
    let expanded = row(&mut b, target(native));
    let arena = finish(b).unwrap();
    let ProviderValue::DefaultInfo(projected) = descriptor.project(&arena).unwrap() else {
        panic!("expected DefaultInfo");
    };
    assert!(projected.files().shares_node_with(default.files()));
    assert_eq!(projected, default);
    let compact = arena.value(compact).unwrap();
    let expanded = arena.value(expanded).unwrap();
    let other = arena.value(other).unwrap();
    let PublishedNode::FileTarget(compact_row) = compact.node() else {
        panic!("expected inline file default");
    };
    assert!(matches!(
        compact_row.identity(&arena).unwrap(),
        PublishedTargetIdentityRef::SourceFile(actual) if actual == &file_label
    ));
    let PublishedNode::FileTarget(other_row) = other.node() else {
        panic!("expected inline file default");
    };
    assert!(matches!(
        other_row.identity(&arena).unwrap(),
        PublishedTargetIdentityRef::Full(actual) if actual == &other_identity
    ));
    assert!(compact.publication_eq(&expanded));
    assert!(expanded.publication_eq(&compact));
    assert!(!compact.publication_eq(&other));
}

#[test]
fn source_target_requires_a_matching_same_builder_file_store_proof() {
    let label = CanonicalLabel::parse("@@//pkg:file").unwrap();
    let artifact = AnalysisArtifact::Source(label.clone());
    let default = DefaultInfo::from_file_target(artifact.clone());
    let target = |default, label| {
        crate::ConfiguredTargetValue::new(
            crate::AnalysisTargetIdentity::null(label),
            crate::ProviderCollection::new(vec![ProviderValue::DefaultInfo(default)]).unwrap(),
        )
    };
    let original = target(default.clone(), label.clone());
    let separate = target(DefaultInfo::from_file_target(artifact), label.clone());
    let different_label = target(
        default.clone(),
        CanonicalLabel::parse("@@//pkg:other").unwrap(),
    );
    let borrowed = SourceFileTarget::from_target(&original).unwrap();
    let mut builder = PublishedValueArenaBuilder::new();
    let files = builder
        .files_to_run_atom_borrowed(default.files_to_run())
        .unwrap();
    let mut foreign_builder = PublishedValueArenaBuilder::new();
    let foreign_view = install_file_default_view(&mut foreign_builder, files.clone());
    assert!(
        foreign_builder
            .reuse_source_file_target(&borrowed, foreign_view, 0)
            .unwrap()
            .is_none()
    );
    let view = install_file_default_view(&mut builder, files);
    for unmatched in [&separate, &different_label] {
        assert!(
            builder
                .reuse_source_file_target(
                    &SourceFileTarget::from_target(unmatched).unwrap(),
                    view,
                    0
                )
                .unwrap()
                .is_none()
        );
    }
    let mut reference = PublishedValueArenaBuilder::new();
    reference
        .audit_owner_configured_target_at_depth(&original, 0)
        .unwrap();
    let relative_depth = reference.local_shape().depth;
    let before = builder.charged_visits();
    let fast = builder
        .reuse_source_file_target(&borrowed, view, DEPTH_LIMIT - relative_depth)
        .unwrap()
        .unwrap();
    assert_eq!(builder.charged_visits() - before, 2);
    assert_eq!(builder.local_shape().depth, DEPTH_LIMIT);
    let PublishedNode::FileTarget(fast) = fast else {
        panic!("expected a source file target");
    };
    assert!(fast.identity.is_none());
    assert_eq!(fast.default_view().view(), PublishedEdge::Local(view));
    assert!(matches!(
        builder.reuse_source_file_target(&borrowed, view, DEPTH_LIMIT - relative_depth + 1),
        Err(PublishedValueError::Limit("depth"))
    ));
}

#[test]
fn sealed_row_backings_pay_every_reference_and_only_share_exact_stores() {
    let shared = files();
    let distinct = files();
    assert_eq!(shared.to_list(), distinct.to_list());
    assert!(!shared.shares_store_with(&distinct));
    let mut producer = PublishedValueArenaBuilder::new();
    let certify = |b: &mut PublishedValueArenaBuilder, files| {
        b.files_to_run_atom(DefaultInfo::from_files(files).unwrap().into_files_to_run())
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
    assert_eq!(file_store_backings(&a.0.row_backings), 1);
    assert_eq!(a.0.row_backings.repeated_visits, body);
    assert_eq!(a.shape().visits + body, a.0.local_shape.visits);

    let mut b = PublishedValueArenaBuilder::new();
    let view = hidden_files(&mut b, unrelated);
    let provider = b
        .provider_value_atom(ProviderValue::FilesToRunProvider(
            DefaultInfo::from_files(shared).unwrap().into_files_to_run(),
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
    assert_eq!(file_store_backings(&b.0.row_backings), 2);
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
    assert_eq!(a.0.row_backings.repeated_visits, body);
    assert_eq!(a.shape().visits + body, a.0.local_shape.visits);

    let mut b = PublishedValueArenaBuilder::new();
    let distinct = files();
    assert!(!shared.shares_store_with(&distinct));
    assert_eq!(shared.to_list(), distinct.to_list());
    let depset = b.native_atom(AnalysisValue::depset(distinct)).unwrap();
    row(&mut b, PublishedNode::Native(depset));
    let provider = b
        .files_to_run_atom(DefaultInfo::from_files(shared).unwrap().into_files_to_run())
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

#[test]
fn derived_artifacts_share_exact_owner_and_output_bodies_independently() {
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_configuration_v2::native::host::HostPathFlavor;
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let configuration = slug_configuration_v2::SlugConfiguration::default_target(&host).unwrap();
    let root = crate::DerivedArtifactRoot::bin(configuration).unwrap();
    let owner = || {
        let platform =
            ApparentLabel::parse("//platform:exec")
                .unwrap()
                .resolve(&RepositoryMapping::new(
                    RepositoryMappingId::new("platform-map").unwrap(),
                ));
        crate::AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//pkg:owner").unwrap(),
            b"cfg".as_slice(),
        )
        .with_toolchain_execution_platform(Arc::new(platform))
    };
    let output =
        || crate::ActionOutput::new(root.clone(), "pkg/result", crate::ActionOutputKind::File);
    let first_owner = owner();
    let first_output = output();
    let separate_owner = owner();
    let separate_output = output();
    assert_eq!(first_owner, separate_owner);
    assert_eq!(first_output, separate_output);
    let install = |b: &mut PublishedValueArenaBuilder,
                   owner: &crate::AnalysisConfiguredTargetKey,
                   output: &crate::ActionOutput| {
        let value = AnalysisValue::artifact(AnalysisArtifact::Derived {
            owner: owner.clone(),
            output: output.clone(),
        });
        let before = b.direct_visits();
        let atom = b.native_atom(value).unwrap();
        assert_eq!(b.direct_visits() - before, 5); // Both fixed label shapes are inspected once.
        assert_eq!(atom.retained_visits(), 10); // Wrapper, artifact, seven owner fields, output.
        row(b, PublishedNode::Native(atom));
    };
    let mut a = PublishedValueArenaBuilder::new();
    install(&mut a, &first_owner, &first_output);
    install(&mut a, &first_owner, &separate_output);
    let a = finish(a).unwrap();
    assert_eq!(a.0.row_backings.entries.len(), 4);
    assert_eq!(a.0.row_backings.repeated_visits, 7);
    assert_eq!(a.shape().visits + 7, a.0.local_shape.visits);

    // A configured owner's proof can guard the same label text as an artifact.
    // An independently allocated equal label still has its own text storage.
    let imported_facts = |label| {
        let mut draft = PublishedValueArenaBuilder::new();
        draft.audit_owner_shared_label(label).unwrap();
        let backings = draft.finish_owner_backings().unwrap();
        let mut importer = PublishedValueArenaBuilder::new();
        importer.count_root_owner_backing_reuse(&backings).unwrap();
        importer.import(a.clone()).unwrap();
        importer.cached_import_visits().unwrap()
    };
    assert_eq!(
        imported_facts(separate_owner.label_owner()) - imported_facts(first_owner.label_owner()),
        3
    );

    let mut b = PublishedValueArenaBuilder::new();
    install(&mut b, &separate_owner, &first_output);
    let b = finish(b).unwrap();
    assert_eq!(b.shape().visits, b.0.local_shape.visits);
    for (first, second) in [(&a, &b), (&b, &a)] {
        let mut importer = PublishedValueArenaBuilder::new();
        importer.import(first.clone()).unwrap();
        importer.import(second.clone()).unwrap();
        let raw = a.0.local_shape.visits + b.0.local_shape.visits;
        assert_eq!(importer.cached_import_visits(), Some(raw - 8));
        install(&mut importer, &first_owner, &first_output);
        let combined = finish(importer).unwrap();
        assert_eq!(combined.shape().nodes, 4);
        assert_eq!(
            combined.shape().visits,
            raw + combined.0.local_shape.visits - 16
        );
    }
}

#[test]
fn source_artifacts_share_the_complete_backing_across_seals_and_imports() {
    let label = CanonicalLabel::parse("@@//pkg:source").unwrap();
    let retained = AnalysisValue::artifact(AnalysisArtifact::Source(label.clone()));
    let separate = AnalysisValue::artifact(AnalysisArtifact::Source(label));
    assert_eq!(retained, separate);
    let install = |builder: &mut PublishedValueArenaBuilder, value: &AnalysisValue| {
        let atom = builder.native_atom_borrowed(value).unwrap();
        assert_eq!(atom.retained_visits(), 5);
        row(builder, PublishedNode::Native(atom));
    };
    let seal = |values: &[&AnalysisValue]| {
        let mut builder = PublishedValueArenaBuilder::new();
        for value in values {
            install(&mut builder, value);
        }
        finish(builder).unwrap()
    };
    let first = seal(&[&retained, &retained]);
    let second = seal(&[&retained, &separate]);
    assert_eq!(first.shape().visits + 5, first.0.local_shape.visits);
    assert_eq!(second.shape().visits, second.0.local_shape.visits);
    for (a, b) in [(&first, &second), (&second, &first)] {
        let mut importer = PublishedValueArenaBuilder::new();
        importer.import(a.clone()).unwrap();
        importer.import(b.clone()).unwrap();
        let raw = a.0.local_shape.visits + b.0.local_shape.visits;
        assert_eq!(importer.cached_import_visits(), Some(raw - 10));
        install(&mut importer, &retained);
        let combined = finish(importer).unwrap();
        assert_eq!(combined.shape().nodes, 5);
        assert_eq!(
            combined.shape().visits,
            raw + combined.0.local_shape.visits - 15
        );
    }
}

#[test]
fn indexed_source_artifacts_reuse_only_exact_backings_and_keep_row_identity() {
    let make = || {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse("@@//pkg:source").unwrap(),
        ))
    };
    let shared = make();
    let separate = make();
    let mut builder = PublishedValueArenaBuilder::new();
    let install = |builder: &mut PublishedValueArenaBuilder, value: &AnalysisValue| {
        let id = builder.reserve().unwrap();
        builder.set_source_artifact(id, value).unwrap();
        builder
            .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
        id
    };
    let first = install(&mut builder, &shared);
    let repeated = install(&mut builder, &shared);
    let distinct = install(&mut builder, &separate);
    let source = finish(builder).unwrap();
    let PublishedNode::SourceArtifact(backing) = source.node(repeated).unwrap() else {
        panic!("source artifact index");
    };
    assert!(matches!(backing.0, SourceArtifactStorage::Local(id) if id == first));
    for (id, original) in [(first, &shared), (distinct, &separate)] {
        assert!(matches!(source.node(id).unwrap(),
            PublishedNode::SourceArtifact(PublishedSourceArtifact(SourceArtifactStorage::Anchor { value, .. }))
                if value.shares_storage_with(original)));
    }
    assert!(
        source
            .source_artifact(backing)
            .unwrap()
            .shares_storage_with(&shared)
    );
    assert!(
        !source
            .value(first)
            .unwrap()
            .same_original(&source.value(repeated).unwrap())
    );
    assert!(
        source
            .value(first)
            .unwrap()
            .publication_eq(&source.value(repeated).unwrap())
    );
    let mut legacy = PublishedValueArenaBuilder::new();
    let atom = legacy.native_atom_borrowed(&shared).unwrap();
    let old = row(&mut legacy, PublishedNode::Native(atom));
    let legacy = finish(legacy).unwrap();
    assert!(
        legacy
            .value(old)
            .unwrap()
            .publication_eq(&source.value(first).unwrap())
    );
    assert!(
        source
            .value(first)
            .unwrap()
            .publication_eq(&legacy.value(old).unwrap())
    );
    let mut foreign = PublishedValueArenaBuilder::new();
    let id = foreign.reserve().unwrap();
    assert!(
        foreign
            .set_node(id, PublishedNode::SourceArtifact(backing.clone()))
            .is_err()
    );
}

#[test]
fn singleton_file_stores_share_artifact_backing_without_sharing_store_facts() {
    use crate::AnalysisDepsetGraphInput;
    use crate::AnalysisDepsetGraphNode;
    use crate::AnalysisDepsetGraphRow;
    use crate::AnalysisDepsetOccurrence;

    let label = CanonicalLabel::parse("@@//pkg:tool").unwrap();
    let source_visits = source_artifact_visits(&label) as usize;
    let files = FilesToRunProvider::single_executable_without_support(AnalysisArtifact::Source(
        label.clone(),
    ));
    let file = files.executable_file().unwrap();
    let distinct_file = AnalysisValue::artifact(AnalysisArtifact::Source(label));

    let mut a = PublishedValueArenaBuilder::new();
    let hidden = a.files_to_run_atom_borrowed(&files).unwrap();
    let body = files.files().file_body_visits() as usize;
    assert!(body > source_visits);
    hidden_files(&mut a, hidden.clone());
    hidden_files(&mut a, hidden);
    let visible = a.native_atom_borrowed(file).unwrap();
    row(&mut a, PublishedNode::Native(visible));
    let a = finish(a).unwrap();
    assert_eq!(
        a.shape().visits + body + source_visits,
        a.0.local_shape.visits
    );

    let mut b = PublishedValueArenaBuilder::new();
    let graph_row = |depth, successors| {
        AnalysisDepsetGraphNode::new(
            AnalysisDepsetOccurrence::new(),
            DepsetOrder::Default,
            depth,
            AnalysisDepsetGraphRow::Successors(successors),
        )
    };
    let roots = AnalysisDepset::from_local_graph(vec![
        graph_row(1, vec![AnalysisDepsetGraphInput::Direct(file.clone())]),
        graph_row(0, vec![]),
    ])
    .unwrap();
    assert!(roots[0].shares_store_with(&roots[1]));
    assert!(roots[1].is_empty());
    for root in &roots {
        let store = b.depset_atom_borrowed(root).unwrap();
        row(&mut b, PublishedNode::Native(store));
    }
    let graph_body = roots[0].file_body_visits() as usize;
    let visible = b.native_atom_borrowed(&distinct_file).unwrap();
    row(&mut b, PublishedNode::Native(visible));
    let b = finish(b).unwrap();
    assert_eq!(b.shape().visits + graph_body, b.0.local_shape.visits);

    for (first, second) in [(&a, &b), (&b, &a)] {
        let mut importer = PublishedValueArenaBuilder::new();
        importer.import(first.clone()).unwrap();
        importer.import(second.clone()).unwrap();
        let raw = a.0.local_shape.visits + b.0.local_shape.visits;
        assert_eq!(
            importer.cached_import_visits(),
            Some(raw - body - graph_body - 2 * source_visits)
        );
    }
}

#[test]
fn packed_source_aliases_preserve_logical_roots_and_storage_dependencies() {
    let label = CanonicalLabel::parse("@@//pkg:source").unwrap();
    let sources = [
        AnalysisValue::artifact(AnalysisArtifact::Source(label.clone())),
        AnalysisValue::artifact(AnalysisArtifact::Source(label)),
    ];
    let count = 109;
    let build = |pack: bool| {
        let mut builder = PublishedValueArenaBuilder::new();
        for index in 0..count {
            let id = builder.reserve().unwrap();
            builder
                .set_source_artifact(id, &sources[index % 2])
                .unwrap();
            builder
                .set_original_slot(id, PublishedRootSlot::new(index).unwrap())
                .unwrap();
        }
        if !pack {
            builder.source_rows = Default::default();
        }
        finish(builder).unwrap()
    };
    let packed = build(true);
    let dense = build(false);
    assert!(matches!(packed.0.rows, ArenaRows::SourceAliases(_)));
    assert_eq!(packed.shape().nodes, count);
    assert_eq!(packed.shape().edges, dense.shape().edges);
    assert_eq!(
        dense.shape().visits - packed.shape().visits,
        107 - (1 + 2 + 3 + 2)
    );
    assert!(packed.shape().bytes < dense.shape().bytes);
    for (id, row) in packed.local_nodes() {
        let PublishedNode::SourceArtifact(artifact) = row else {
            panic!("expected source artifact");
        };
        let anchor = id.index() % 2;
        assert!(
            packed
                .source_artifact(artifact)
                .unwrap()
                .shares_storage_with(&sources[anchor])
        );
        assert_eq!(packed.original_slot(id).unwrap().index(), id.index());
        let reference = packed.value(id).unwrap();
        if id.index() < 2 {
            assert!(matches!(artifact.0, SourceArtifactStorage::Anchor { .. }));
        } else {
            let anchor = PublishedNodeId::new(anchor).unwrap();
            assert!(matches!(artifact.0, SourceArtifactStorage::Local(id) if id == anchor));
            assert!(!reference.same_original(&packed.value(anchor).unwrap()));
        }
        assert!(reference.publication_eq(&dense.value(id).unwrap()));
    }
    let shared = packed.node(PublishedNodeId(100)).unwrap();
    assert!(std::ptr::eq(
        shared,
        packed.node(PublishedNodeId(102)).unwrap()
    ));
    let mut foreign = PublishedValueArenaBuilder::new();
    let slot = foreign.reserve().unwrap();
    assert!(foreign.set_node(slot, shared.clone()).is_err());
}
