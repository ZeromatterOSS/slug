use std::io::Write;

use base64::Engine;
use flate2::Compression;
use flate2::write::GzEncoder;
use slug_bzlmod_v2::OverrideAttributeKey;

use super::super::repository_archive::ArchivePlan;
use super::super::repository_archive::materialize_selected_bcr_capture;
use super::super::repository_archive::parse_archive_plan;
use crate::runtime::dice::source_service::OfflineArchiveBacking;
use crate::runtime::dice::source_service::SourceCounter;
use crate::runtime::dice::source_service::SourceServiceLimits;

struct SelectedBcrFileFixture {
    _directory: tempfile::TempDir,
    archive: std::path::PathBuf,
    overlay: std::path::PathBuf,
    patch: std::path::PathBuf,
    module: std::path::PathBuf,
    archive_bytes: Vec<u8>,
    module_bytes: Vec<u8>,
    patched_value: Vec<u8>,
    spec: RepoSpec,
}

fn selected_bcr_file_session_sri(bytes: &[u8]) -> CompactString {
    format!(
        "sha256-{}",
        base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(bytes))
    )
    .into()
}

fn selected_bcr_file_session_url(path: &std::path::Path) -> CompactString {
    url::Url::from_file_path(path).unwrap().to_string().into()
}

fn selected_bcr_file_session_value(value: impl Into<CompactString>) -> OverrideAttributeValue {
    OverrideAttributeValue::String(value.into())
}

fn selected_bcr_file_session_fixture() -> SelectedBcrFileFixture {
    let directory = tempfile::tempdir().unwrap();
    let archive = directory.path().join("archive.tar.gz");
    let overlay = directory.path().join("overlay.txt");
    let patch = directory.path().join("change.patch");
    let module = directory.path().join("MODULE.bazel");
    let tar = ustar(
        &[
            TarEntry {
                name: b"pkg/value.txt",
                prefix: b"",
                typeflag: b'0',
                data: b"archive\n",
            },
            TarEntry {
                name: b"pkg/MODULE.bazel",
                prefix: b"",
                typeflag: b'0',
                data: b"archive module\n",
            },
        ],
        true,
    );
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&tar).unwrap();
    let archive_bytes = encoder.finish().unwrap();
    let overlay_bytes = b"overlay before patch\n".to_vec();
    let patched_value = b"patched from local file\n".to_vec();
    let patch_bytes =
        b"--- a/value.txt\n+++ b/value.txt\n@@ -1 +1 @@\n-overlay before patch\n+patched from local file\n";
    let module_bytes = b"module(name = 'local_file_registry')\n".to_vec();
    std::fs::write(&archive, &archive_bytes).unwrap();
    std::fs::write(&overlay, &overlay_bytes).unwrap();
    std::fs::write(&patch, patch_bytes).unwrap();
    std::fs::write(&module, &module_bytes).unwrap();

    let archive_url = selected_bcr_file_session_url(&archive);
    let overlay_url = selected_bcr_file_session_url(&overlay);
    let patch_url = selected_bcr_file_session_url(&patch);
    let module_url = selected_bcr_file_session_url(&module);
    let overlay_key = OverrideAttributeKey::String("value.txt".into());
    let attributes: [(CompactString, OverrideAttributeValue); 10] = [
        (
            "urls".into(),
            OverrideAttributeValue::Iterable(Arc::new([selected_bcr_file_session_value(
                archive_url,
            )])),
        ),
        (
            "integrity".into(),
            selected_bcr_file_session_value(selected_bcr_file_session_sri(&archive_bytes)),
        ),
        ("type".into(), selected_bcr_file_session_value("tar.gz")),
        (
            "strip_prefix".into(),
            selected_bcr_file_session_value("pkg"),
        ),
        (
            "remote_patches".into(),
            OverrideAttributeValue::Map(Arc::new(SmallMap::from_iter([(
                OverrideAttributeKey::String(patch_url),
                selected_bcr_file_session_value(selected_bcr_file_session_sri(patch_bytes)),
            )]))),
        ),
        (
            "remote_file_urls".into(),
            OverrideAttributeValue::Map(Arc::new(SmallMap::from_iter([(
                overlay_key.clone(),
                OverrideAttributeValue::Iterable(Arc::new([selected_bcr_file_session_value(
                    overlay_url,
                )])),
            )]))),
        ),
        (
            "remote_file_integrity".into(),
            OverrideAttributeValue::Map(Arc::new(SmallMap::from_iter([(
                overlay_key,
                selected_bcr_file_session_value(selected_bcr_file_session_sri(&overlay_bytes)),
            )]))),
        ),
        ("remote_patch_strip".into(), OverrideAttributeValue::Int(1)),
        (
            "remote_module_file_urls".into(),
            OverrideAttributeValue::Iterable(Arc::new([selected_bcr_file_session_value(
                module_url,
            )])),
        ),
        (
            "remote_module_file_integrity".into(),
            selected_bcr_file_session_value(selected_bcr_file_session_sri(&module_bytes)),
        ),
    ];
    SelectedBcrFileFixture {
        _directory: directory,
        archive,
        overlay,
        patch,
        module,
        archive_bytes,
        module_bytes,
        patched_value,
        spec: RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/build_defs/repo:http.bzl")
                    .unwrap(),
                rule_name: "http_archive".into(),
            },
            attributes: Arc::new(SmallMap::from_iter(attributes)),
        },
    }
}

fn selected_bcr_file_session_request(
    workspace: &NormalizedAbsolutePath,
    repo: &str,
    spec: RepoSpec,
) -> Arc<RepositoryMaterializationRequest> {
    native_request(
        workspace,
        repo,
        spec,
        RepositoryMaterializationKind::Immutable,
    )
}

fn selected_bcr_file_session_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn selected_bcr_file_session_success(
    materializer: &RepositoryMaterializer,
    repo: &str,
) -> (std::path::PathBuf, PathObservationInstanceId) {
    immutable_result(materializer, repo)
}

#[test]
fn selected_bcr_file_session_materializes_transforms_and_reuses_deleted_sources() {
    let fixture = selected_bcr_file_session_fixture();
    let workspace_root = tempfile::tempdir().unwrap();
    let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
    let materializer = RepositoryMaterializer::new(workspace.clone());
    let request = selected_bcr_file_session_request(&workspace, "local_file", fixture.spec.clone());
    let runtime = selected_bcr_file_session_runtime();
    let token = begin_empty(&materializer);
    materializer
        .materialize_native_with_runtime(
            token,
            request.clone(),
            RepositoryMaterializationGeneration(1),
            &runtime,
            None,
        )
        .unwrap();
    let (root, instance) = selected_bcr_file_session_success(&materializer, "local_file");
    assert_eq!(
        std::fs::read(root.join("value.txt")).unwrap(),
        fixture.patched_value
    );
    assert_eq!(
        std::fs::read(root.join("MODULE.bazel")).unwrap(),
        fixture.module_bytes
    );
    let module_demand = PathObservationDemand::new(
        PathObservationNamespace::Materialization(instance),
        NormalizedAbsolutePath::new(root.join("MODULE.bazel")).unwrap(),
        PathObservationOperation::FileBytes,
    );
    let observed = materializer
        .observe_native(token, [module_demand.clone()])
        .unwrap();
    materializer
        .accept(
            token,
            std::slice::from_ref(&request),
            vec![RepositoryValidation::new(
                request.clone(),
                vec![(
                    module_demand.clone(),
                    epoch_result(&observed, &module_demand),
                )],
            )],
        )
        .unwrap();
    for path in [
        &fixture.archive,
        &fixture.overlay,
        &fixture.patch,
        &fixture.module,
    ] {
        std::fs::remove_file(path).unwrap();
    }
    let reuse = materializer.begin().unwrap();
    let preflight = materializer.preflight_native(reuse, []).unwrap();
    assert!(matches!(
        epoch_result(preflight.path_observations(), &module_demand),
        PathObservationResult::FileBytes(PathOperationResult::Present(_))
    ));
    materializer
        .materialize_native_with_runtime(
            reuse,
            request,
            RepositoryMaterializationGeneration(2),
            &runtime,
            None,
        )
        .unwrap();
    assert_eq!(
        selected_bcr_file_session_success(&materializer, "local_file"),
        (root, instance)
    );
    materializer.discard(reuse).unwrap();
}

#[test]
fn selected_bcr_file_session_sri_a_b_a_reuses_the_original_root() {
    let fixture = selected_bcr_file_session_fixture();
    let workspace_root = tempfile::tempdir().unwrap();
    let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
    let materializer = RepositoryMaterializer::new(workspace.clone());
    let runtime = selected_bcr_file_session_runtime();
    let a = selected_bcr_file_session_request(&workspace, "revision", fixture.spec.clone());
    let token = begin_empty(&materializer);
    materializer
        .materialize_native_with_runtime(
            token,
            a.clone(),
            RepositoryMaterializationGeneration(1),
            &runtime,
            None,
        )
        .unwrap();
    let first = selected_bcr_file_session_success(&materializer, "revision");
    materializer
        .accept(token, std::slice::from_ref(&a), vec![])
        .unwrap();
    let changed_module = b"module(name = 'local_file_registry_b')\n";
    std::fs::write(&fixture.module, changed_module).unwrap();
    let mut changed = fixture.spec.clone();
    Arc::make_mut(&mut changed.attributes).insert(
        "remote_module_file_integrity".into(),
        selected_bcr_file_session_value(selected_bcr_file_session_sri(changed_module)),
    );
    let b = selected_bcr_file_session_request(&workspace, "revision", changed);
    let token = begin_empty(&materializer);
    materializer
        .materialize_native_with_runtime(
            token,
            b,
            RepositoryMaterializationGeneration(2),
            &runtime,
            None,
        )
        .unwrap();
    let second = selected_bcr_file_session_success(&materializer, "revision");
    assert_ne!(second.0, first.0);
    assert_ne!(second.1, first.1);
    assert_eq!(
        std::fs::read(second.0.join("MODULE.bazel")).unwrap(),
        changed_module
    );
    materializer.discard(token).unwrap();
    for path in [
        &fixture.archive,
        &fixture.overlay,
        &fixture.patch,
        &fixture.module,
    ] {
        std::fs::remove_file(path).unwrap();
    }
    let token = begin_empty(&materializer);
    materializer
        .materialize_native_with_runtime(
            token,
            a,
            RepositoryMaterializationGeneration(3),
            &runtime,
            None,
        )
        .unwrap();
    assert_eq!(
        selected_bcr_file_session_success(&materializer, "revision"),
        first
    );
    materializer.discard(token).unwrap();
}

#[test]
fn selected_bcr_file_session_verified_archive_origin_survives_fresh_a_b_a() {
    use slug_bzlmod_v2::RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive;

    let fixture = selected_bcr_file_session_fixture();
    let workspace = NormalizedAbsolutePath::new(fixture._directory.path()).unwrap();
    let runtime = selected_bcr_file_session_runtime();
    let a = b"def callback(): return 1\n".as_slice();
    let b = b"def callback(): return 2\n".as_slice();
    let mut live = Vec::new();
    let mut receipts = Vec::new();
    let mut prior_demand: Option<PathObservationDemand> = None;
    for (generation, callback) in [(1, a), (2, b), (3, a)] {
        let tar = ustar(
            &[TarEntry {
                name: b"pkg/callback.bzl",
                prefix: b"",
                typeflag: b'0',
                data: callback,
            }],
            true,
        );
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar).unwrap();
        let archive = encoder.finish().unwrap();
        std::fs::write(&fixture.archive, &archive).unwrap();
        let mut spec = fixture.spec.clone();
        Arc::make_mut(&mut spec.attributes).insert(
            "integrity".into(),
            selected_bcr_file_session_value(selected_bcr_file_session_sri(&archive)),
        );
        let request = selected_bcr_file_session_request(&workspace, "revision", spec);
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let token = begin_empty(&materializer);
        let epoch = materializer
            .materialize_native_with_runtime(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(generation),
                &runtime,
                None,
            )
            .unwrap();
        let entry = epoch
            .entry_for_repository(&request.id.canonical_repo)
            .unwrap();
        assert!(Arc::ptr_eq(&entry.request, &request));
        let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
            generation_root,
            observation_instance,
            source_identity,
            path_policy: VerifiedSelectedRegistryArchive,
        }) = &entry.result
        else {
            panic!("verified archive producer receipt required");
        };
        let demand = PathObservationDemand::new(
            PathObservationNamespace::Materialization(*observation_instance),
            NormalizedAbsolutePath::new(generation_root.join("callback.bzl")).unwrap(),
            PathObservationOperation::FileBytes,
        );
        let observed = materializer
            .observe_native(token, [demand.clone()])
            .unwrap();
        assert!(matches!(
            epoch_result(&observed, &demand),
            PathObservationResult::FileBytes(PathOperationResult::Present(bytes)) if bytes.as_ref() == callback
        ));
        if let Some(foreign) = prior_demand.replace(demand) {
            // The preceding producer still owns its live root in another session.
            assert!(foreign.path().as_path().is_file());
            if let Ok(observed) = materializer.observe_native(token, [foreign.clone()]) {
                assert!(!matches!(
                    observed.observations().get(&foreign).map(Arc::as_ref),
                    Some(PathObservationResult::FileBytes(
                        PathOperationResult::Present(_)
                    ))
                ));
            }
        }
        receipts.push((
            source_identity.clone(),
            generation_root.clone(),
            *observation_instance,
        ));
        live.push((materializer, token));
    }
    assert_eq!(receipts[0].0, receipts[2].0);
    assert_ne!(receipts[0].0, receipts[1].0);
    assert_ne!(receipts[0].1, receipts[2].1);
    assert_ne!(receipts[0].2, receipts[2].2);
    for (materializer, token) in live {
        materializer.discard(token).unwrap();
    }
}

#[test]
fn selected_bcr_file_session_missing_create_mismatch_repair_retry_newer_generation() {
    let fixture = selected_bcr_file_session_fixture();
    let workspace_root = tempfile::tempdir().unwrap();
    let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
    let materializer = RepositoryMaterializer::new(workspace.clone());
    let runtime = selected_bcr_file_session_runtime();
    let request = selected_bcr_file_session_request(&workspace, "repair", fixture.spec.clone());
    let materialize = |token, generation| {
        materializer
            .materialize_native_with_runtime(token, request.clone(), generation, &runtime, None)
            .unwrap();
    };
    std::fs::remove_file(&fixture.archive).unwrap();
    let token = begin_empty(&materializer);
    materialize(token, RepositoryMaterializationGeneration(1));
    assert!(matches!(
        active_result(&materializer, "repair"),
        RepositoryMaterializationResult::TransportError {
            generation: RepositoryMaterializationGeneration(1),
            ..
        }
    ));
    materializer.discard(token).unwrap();
    std::fs::write(&fixture.archive, &fixture.archive_bytes).unwrap();
    let token = begin_empty(&materializer);
    materialize(token, RepositoryMaterializationGeneration(2));
    let created = selected_bcr_file_session_success(&materializer, "repair");
    materializer.discard(token).unwrap();
    assert!(!created.0.exists());
    std::fs::write(&fixture.archive, b"mismatched local archive").unwrap();
    let token = begin_empty(&materializer);
    materialize(token, RepositoryMaterializationGeneration(3));
    assert!(matches!(
        active_result(&materializer, "repair"),
        RepositoryMaterializationResult::TransportError {
            generation: RepositoryMaterializationGeneration(3),
            ..
        }
    ));
    materializer.discard(token).unwrap();
    std::fs::write(&fixture.archive, &fixture.archive_bytes).unwrap();
    let token = begin_empty(&materializer);
    materialize(token, RepositoryMaterializationGeneration(4));
    let repaired = selected_bcr_file_session_success(&materializer, "repair");
    assert!(repaired.0.exists());
    assert_ne!(repaired.1.value(), 0);
    materializer.discard(token).unwrap();
}

#[test]
fn selected_bcr_file_session_stale_real_capture_drops_root_and_allows_replacement() {
    let fixture = selected_bcr_file_session_fixture();
    let workspace_root = tempfile::tempdir().unwrap();
    let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
    let materializer = RepositoryMaterializer::new(workspace.clone());
    let request = selected_bcr_file_session_request(&workspace, "stale", fixture.spec.clone());
    let runtime = selected_bcr_file_session_runtime();
    let token = begin_empty(&materializer);
    let mut captured_root = None;
    let mut replacement = None;
    let error = materializer
        .materialize_selected_bcr_capture_for_test(
            token,
            request.clone(),
            RepositoryMaterializationGeneration(4),
            |active| {
                let ArchivePlan::SelectedBcrTarGz(plan) = parse_archive_plan(&request.repo_spec)
                    .expect("fixture must parse as selected BCR")
                else {
                    unreachable!("fixture must remain on selected BCR path")
                };
                let captured = materialize_selected_bcr_capture(&plan, &runtime, active, None)?;
                let Materialized::AssociatedImmutable { root, .. } = &captured else {
                    unreachable!("native selected BCR capture is associated immutable")
                };
                captured_root = Some(root.path().to_path_buf());
                materializer.discard(token).unwrap();
                replacement = Some(begin_empty(&materializer));
                Ok(captured)
            },
        )
        .unwrap_err();
    let replacement = replacement.unwrap();
    assert_eq!(
        error,
        RepositorySessionError::StaleToken {
            active: Some(replacement),
            supplied: token,
        }
    );
    assert!(!captured_root.unwrap().exists());
    materializer
        .materialize_native_with_runtime(
            replacement,
            selected_bcr_file_session_request(&workspace, "replacement", fixture.spec),
            RepositoryMaterializationGeneration(5),
            &runtime,
            None,
        )
        .unwrap();
    let (root, instance) = selected_bcr_file_session_success(&materializer, "replacement");
    assert!(root.exists());
    assert_ne!(instance.value(), 0);
    materializer.discard(replacement).unwrap();
}

const OFFLINE_ARCHIVE_TEST_URL: &str = "https://example.invalid/original/archive.tar.gz";

fn selected_bcr_offline_session_fixture() -> (SelectedBcrFileFixture, Arc<OfflineArchiveBacking>) {
    let mut fixture = selected_bcr_file_session_fixture();
    let attributes = Arc::make_mut(&mut fixture.spec.attributes);
    attributes.shift_remove("type");
    attributes.insert(
        "urls".into(),
        OverrideAttributeValue::Iterable(Arc::new([selected_bcr_file_session_value(
            OFFLINE_ARCHIVE_TEST_URL,
        )])),
    );
    for key in [
        "remote_patches",
        "remote_file_urls",
        "remote_file_integrity",
    ] {
        attributes.insert(
            key.into(),
            OverrideAttributeValue::Map(Arc::new(SmallMap::new())),
        );
    }
    attributes.insert("remote_patch_strip".into(), OverrideAttributeValue::Int(0));
    let backing = OfflineArchiveBacking::new(
        OFFLINE_ARCHIVE_TEST_URL,
        sha2::Sha256::digest(&fixture.archive_bytes).into(),
        NormalizedAbsolutePath::new(fixture.archive.clone()).unwrap(),
    );
    (fixture, backing)
}

fn selected_bcr_offline_session_scope(
    workspace: &NormalizedAbsolutePath,
    backing: Option<Arc<OfflineArchiveBacking>>,
    limits: SourceServiceLimits,
) -> Arc<SourceServiceScope> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    SourceServiceScope::new_for_test_with_offline_archive(
        workspace.clone(),
        deadline,
        deadline + std::time::Duration::from_secs(1),
        limits,
        None,
        backing,
        false,
    )
    .unwrap()
}

#[test]
fn selected_bcr_offline_session_materializes_original_https_and_reuses_deleted_sources() {
    let (fixture, backing) = selected_bcr_offline_session_fixture();
    let workspace_root = tempfile::tempdir().unwrap();
    let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
    let scope = selected_bcr_offline_session_scope(
        &workspace,
        Some(backing.clone()),
        SourceServiceLimits {
            allow_network: false,
            ..SourceServiceLimits::default()
        },
    );
    assert_eq!(Arc::strong_count(&backing), 2);
    assert!(std::ptr::eq(
        scope
            .offline_archive_path_for_test(backing.original_url(), backing.integrity())
            .unwrap(),
        backing.path(),
    ));
    let weak_backing = Arc::downgrade(&backing);
    let weak_scope = Arc::downgrade(&scope);
    let materializer =
        RepositoryMaterializer::new_scoped(workspace.clone(), scope.clone()).unwrap();
    let request = selected_bcr_file_session_request(&workspace, "offline", fixture.spec.clone());
    let attributes = request.repo_spec.attributes.clone();
    let attribute_owners = Arc::strong_count(&attributes);
    let runtime = selected_bcr_file_session_runtime();
    let token = begin_empty(&materializer);
    let epoch = materializer
        .materialize_native_with_runtime(
            token,
            request.clone(),
            RepositoryMaterializationGeneration(1),
            &runtime,
            Some(&scope),
        )
        .unwrap();
    let (root, instance) = immutable_result(&materializer, "offline");
    assert_eq!(std::fs::read(root.join("value.txt")).unwrap(), b"archive\n");
    assert_eq!(
        std::fs::read(root.join("MODULE.bazel")).unwrap(),
        fixture.module_bytes
    );
    let original = epoch
        .borrowed_instance_for_namespace(&workspace, instance, 1)
        .unwrap()
        .unwrap();
    assert!(std::ptr::eq(original.request(), request.as_ref()));
    assert!(Arc::ptr_eq(
        &original.request().repo_spec.attributes,
        &attributes
    ));
    assert_eq!(Arc::strong_count(&attributes), attribute_owners);
    assert_eq!(Arc::strong_count(&backing), 2);
    assert_eq!(original.generation_root(), root.as_path());
    assert_eq!(original.request().repo_spec, fixture.spec);
    assert_eq!(request.repo_spec.attributes.len(), 9);
    let counters = scope.snapshot();
    assert_eq!(counters.source_attempts, 2);
    assert_eq!(
        counters.transferred_bytes,
        (fixture.archive_bytes.len() + fixture.module_bytes.len()) as u64
    );
    assert_eq!(counters.registry_attempts, 0);
    assert!(counters.decoded_bytes > 0);
    assert!(counters.written_bytes > counters.transferred_bytes);
    assert_eq!(counters.live_buffer_bytes, 0);
    assert_eq!(scope.check(), Ok(()));
    materializer
        .accept(token, std::slice::from_ref(&request), vec![])
        .unwrap();
    std::fs::remove_file(&fixture.archive).unwrap();
    std::fs::remove_file(&fixture.module).unwrap();
    let reuse = begin_empty(&materializer);
    materializer
        .materialize_native_with_runtime(
            reuse,
            request,
            RepositoryMaterializationGeneration(2),
            &runtime,
            Some(&scope),
        )
        .unwrap();
    assert_eq!(
        immutable_result(&materializer, "offline"),
        (root.clone(), instance)
    );
    assert_eq!(scope.snapshot().source_attempts, counters.source_attempts);
    assert_eq!(
        scope.snapshot().transferred_bytes,
        counters.transferred_bytes
    );
    materializer.discard(reuse).unwrap();
    println!(
        "WP1080_OFFLINE_ARCHIVE_LAYOUT backing_bytes={} backing_align={} scope_bytes={} scope_align={} optional_backing_bytes={} path_bytes={}",
        std::mem::size_of::<OfflineArchiveBacking>(),
        std::mem::align_of::<OfflineArchiveBacking>(),
        std::mem::size_of::<SourceServiceScope>(),
        std::mem::align_of::<SourceServiceScope>(),
        std::mem::size_of::<Option<Arc<OfflineArchiveBacking>>>(),
        std::mem::size_of::<NormalizedAbsolutePath>()
    );
    drop(backing);
    drop(scope);
    assert!(weak_backing.upgrade().is_some());
    assert!(weak_scope.upgrade().is_some());
    drop(materializer);
    assert!(weak_backing.upgrade().is_none());
    assert!(weak_scope.upgrade().is_none());
    assert!(!root.exists());
}

#[test]
fn selected_bcr_offline_session_recaptures_missing_corrupt_and_repaired_newer_generations() {
    let (fixture, backing) = selected_bcr_offline_session_fixture();
    let workspace_root = tempfile::tempdir().unwrap();
    let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
    let scope = selected_bcr_offline_session_scope(
        &workspace,
        Some(backing),
        SourceServiceLimits {
            allow_network: false,
            ..SourceServiceLimits::default()
        },
    );
    let materializer =
        RepositoryMaterializer::new_scoped(workspace.clone(), scope.clone()).unwrap();
    let request = selected_bcr_file_session_request(&workspace, "repair", fixture.spec);
    let runtime = selected_bcr_file_session_runtime();
    std::fs::remove_file(&fixture.archive).unwrap();
    let mut attempts = 0;
    for generation in 1..=4 {
        let token = begin_empty(&materializer);
        materializer
            .materialize_native_with_runtime(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(generation),
                &runtime,
                Some(&scope),
            )
            .unwrap();
        if generation % 2 == 1 {
            assert!(matches!(active_result(&materializer, "repair"),
                RepositoryMaterializationResult::TransportError { generation: actual, .. }
                    if actual == RepositoryMaterializationGeneration(generation)));
            assert_eq!(scope.snapshot().source_attempts, attempts + 1);
        } else {
            let (root, instance) = immutable_result(&materializer, "repair");
            assert!(root.exists());
            assert_ne!(instance.value(), 0);
            assert_eq!(
                std::fs::read(root.join("MODULE.bazel")).unwrap(),
                fixture.module_bytes
            );
            assert_eq!(scope.snapshot().source_attempts, attempts + 2);
            materializer.discard(token).unwrap();
            assert!(!root.exists());
        }
        attempts = scope.snapshot().source_attempts;
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        assert_eq!(scope.check(), Ok(()));
        if generation % 2 == 1 {
            // The failure belongs to this generation even if its backing is repaired.
            std::fs::write(&fixture.archive, &fixture.archive_bytes).unwrap();
            materializer
                .materialize_native_with_runtime(
                    token,
                    request.clone(),
                    RepositoryMaterializationGeneration(generation),
                    &runtime,
                    Some(&scope),
                )
                .unwrap();
            assert_eq!(scope.snapshot().source_attempts, attempts);
            materializer.discard(token).unwrap();
        } else if generation == 2 {
            std::fs::write(&fixture.archive, b"corrupt archive").unwrap();
        }
    }
}

#[test]
fn selected_bcr_offline_session_refuses_mismatch_foreign_cancel_and_resource_limits() {
    let (fixture, backing) = selected_bcr_offline_session_fixture();
    let workspace_root = tempfile::tempdir().unwrap();
    let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
    let runtime = selected_bcr_file_session_runtime();
    let request = selected_bcr_file_session_request(&workspace, "refused", fixture.spec);
    for case in 0..9 {
        let mut limits = SourceServiceLimits {
            allow_network: false,
            ..SourceServiceLimits::default()
        };
        let configured = match case {
            0 => None,
            1 => Some(OfflineArchiveBacking::new(
                "https://example.invalid/foreign.tar.gz",
                *backing.integrity(),
                backing.path().clone(),
            )),
            2 => Some(OfflineArchiveBacking::new(
                OFFLINE_ARCHIVE_TEST_URL,
                [0; 32],
                backing.path().clone(),
            )),
            _ => Some(backing.clone()),
        };
        let expected = match case {
            0..=2 => SourceServiceError::NetworkDisabled,
            3 => {
                limits.transferred_bytes = 1;
                SourceServiceError::Limit(SourceCounter::TransferBytes)
            }
            4 => {
                limits.written_bytes = 1;
                SourceServiceError::Limit(SourceCounter::WrittenBytes)
            }
            5 => {
                limits.decoded_bytes = 1;
                SourceServiceError::Limit(SourceCounter::DecodedBytes)
            }
            6 => {
                limits.live_buffer_bytes = 1;
                SourceServiceError::BufferLimit
            }
            7 => SourceServiceError::ForeignScope,
            _ => SourceServiceError::Cancelled,
        };
        let scope = selected_bcr_offline_session_scope(&workspace, configured, limits);
        let weak_scope = Arc::downgrade(&scope);
        let materializer =
            RepositoryMaterializer::new_scoped(workspace.clone(), scope.clone()).unwrap();
        let token = begin_empty(&materializer);
        let foreign = selected_bcr_offline_session_scope(
            &workspace,
            Some(backing.clone()),
            SourceServiceLimits::default(),
        );
        if case == 8 {
            scope.cancel();
        }
        let supplied = if case == 7 { &foreign } else { &scope };
        assert_eq!(
            materializer.materialize_native_with_runtime(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(case + 1),
                &runtime,
                Some(supplied),
            ),
            Err(RepositorySessionError::SourceService(expected)),
            "case {case}"
        );
        let state = materializer.state.lock().unwrap();
        assert!(state.active.as_ref().unwrap().entries.is_empty());
        drop(state);
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        assert_eq!(scope.snapshot().registry_attempts, 0);
        if case >= 7 {
            assert_eq!(scope.snapshot().source_attempts, 0);
            assert_eq!(scope.snapshot().transferred_bytes, 0);
            assert_eq!(scope.snapshot().written_bytes, 0);
        }
        if case != 7 {
            assert_eq!(scope.check(), Err(expected));
        }
        materializer.discard(token).unwrap();
        drop(materializer);
        drop(scope);
        assert!(weak_scope.upgrade().is_none());
    }
}

#[test]
fn selected_bcr_offline_cohort_materializes_original_https_and_retires() {
    const SECOND_URL: &str = "https://example.invalid/original/second.tar.gz";
    const THIRD_URL: &str = "https://example.invalid/original/third.tar.gz";
    const FOURTH_URL: &str = "https://github.com/bazelbuild/rules_kotlin/releases/download/v1.9.6/rules_kotlin-v1.9.6.tar.gz";
    const FIFTH_URL: &str = "https://github.com/bazelbuild/rules_swift/releases/download/3.1.2/rules_swift.3.1.2.tar.gz";
    let (first, first_backing) = selected_bcr_offline_session_fixture();
    let (mut second, _) = selected_bcr_offline_session_fixture();
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&ustar(
            &[
                TarEntry {
                    name: b"pkg/value.txt",
                    prefix: b"",
                    typeflag: b'0',
                    data: b"second archive\n",
                },
                TarEntry {
                    name: b"pkg/MODULE.bazel",
                    prefix: b"",
                    typeflag: b'0',
                    data: b"replaced module\n",
                },
            ],
            true,
        ))
        .unwrap();
    second.archive_bytes = encoder.finish().unwrap();
    second.module_bytes = b"module(name = 'second_file_registry')\n".to_vec();
    std::fs::write(&second.archive, &second.archive_bytes).unwrap();
    std::fs::write(&second.module, &second.module_bytes).unwrap();
    let attrs = Arc::make_mut(&mut second.spec.attributes);
    attrs.insert(
        "urls".into(),
        OverrideAttributeValue::Iterable(Arc::new([selected_bcr_file_session_value(SECOND_URL)])),
    );
    attrs.insert(
        "integrity".into(),
        selected_bcr_file_session_value(selected_bcr_file_session_sri(&second.archive_bytes)),
    );
    attrs.insert(
        "remote_module_file_integrity".into(),
        selected_bcr_file_session_value(selected_bcr_file_session_sri(&second.module_bytes)),
    );
    let second_backing = OfflineArchiveBacking::new(
        SECOND_URL,
        sha2::Sha256::digest(&second.archive_bytes).into(),
        NormalizedAbsolutePath::new(second.archive.clone()).unwrap(),
    );
    let mut third = selected_bcr_file_session_fixture();
    let attrs = Arc::make_mut(&mut third.spec.attributes);
    attrs.shift_remove("type");
    attrs.insert(
        "urls".into(),
        OverrideAttributeValue::Iterable(Arc::new([selected_bcr_file_session_value(THIRD_URL)])),
    );
    // Preserve its original overlay -> strip1 patch -> prepared MODULE pipeline.
    let third_patch = std::fs::read(&third.patch).unwrap();
    let third_overlay = std::fs::read(&third.overlay).unwrap();
    let mut transform_bytes = (third_patch.len() + third_overlay.len()) as u64;
    let third_backing = OfflineArchiveBacking::new(
        THIRD_URL,
        sha2::Sha256::digest(&third.archive_bytes).into(),
        NormalizedAbsolutePath::new(third.archive.clone()).unwrap(),
    );
    // Both patched owners use the normal archive -> strip1 patch -> MODULE pipeline.
    const FOURTH_PATCH: &[u8] =
        b"--- a/value.txt\n+++ b/value.txt\n@@ -1 +1 @@\n-archive\n+kotlin patched\n";
    const FIFTH_PATCH: &[u8] =
        b"--- a/value.txt\n+++ b/value.txt\n@@ -1 +1 @@\n-archive\n+swift patched\n";
    let [(fourth, fourth_backing), (fifth, fifth_backing)] = [
        (
            FOURTH_URL,
            b"module(name = 'kotlin_file_registry')\n".as_slice(),
            b"kotlin patched\n".as_slice(),
            FOURTH_PATCH,
        ),
        (
            FIFTH_URL,
            b"module(name = 'swift_file_registry')\n".as_slice(),
            b"swift patched\n".as_slice(),
            FIFTH_PATCH,
        ),
    ]
    .map(|(original_url, module_bytes, patched_value, patch_bytes)| {
        let mut fixture = selected_bcr_file_session_fixture();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(&ustar(
                &[
                    TarEntry {
                        name: b"value.txt",
                        prefix: b"",
                        typeflag: b'0',
                        data: b"archive\n",
                    },
                    TarEntry {
                        name: b"MODULE.bazel",
                        prefix: b"",
                        typeflag: b'0',
                        data: b"archive module\n",
                    },
                ],
                true,
            ))
            .unwrap();
        fixture.archive_bytes = encoder.finish().unwrap();
        fixture.module_bytes = module_bytes.to_vec();
        fixture.patched_value = patched_value.to_vec();
        std::fs::write(&fixture.archive, &fixture.archive_bytes).unwrap();
        std::fs::write(&fixture.module, &fixture.module_bytes).unwrap();
        std::fs::write(&fixture.patch, patch_bytes).unwrap();
        let attrs = Arc::make_mut(&mut fixture.spec.attributes);
        attrs.shift_remove("type");
        attrs.insert(
            "urls".into(),
            OverrideAttributeValue::Iterable(Arc::new([selected_bcr_file_session_value(
                original_url,
            )])),
        );
        attrs.insert(
            "integrity".into(),
            selected_bcr_file_session_value(selected_bcr_file_session_sri(&fixture.archive_bytes)),
        );
        attrs.insert("strip_prefix".into(), selected_bcr_file_session_value(""));
        attrs.insert(
            "remote_module_file_integrity".into(),
            selected_bcr_file_session_value(selected_bcr_file_session_sri(&fixture.module_bytes)),
        );
        attrs.insert(
            "remote_patches".into(),
            OverrideAttributeValue::Map(Arc::new(SmallMap::from_iter([(
                OverrideAttributeKey::String(selected_bcr_file_session_url(&fixture.patch)),
                selected_bcr_file_session_value(selected_bcr_file_session_sri(patch_bytes)),
            )]))),
        );
        for key in ["remote_file_urls", "remote_file_integrity"] {
            attrs.insert(
                key.into(),
                OverrideAttributeValue::Map(Arc::new(SmallMap::new())),
            );
        }
        transform_bytes += patch_bytes.len() as u64;
        let fixture_backing = OfflineArchiveBacking::new(
            original_url,
            sha2::Sha256::digest(&fixture.archive_bytes).into(),
            NormalizedAbsolutePath::new(fixture.archive.clone()).unwrap(),
        );
        (fixture, fixture_backing)
    });
    let fixtures = [first, second, third, fourth, fifth];
    let backings = [
        first_backing,
        second_backing,
        third_backing,
        fourth_backing,
        fifth_backing,
    ];
    assert_ne!(backings[0].integrity(), backings[1].integrity());
    let weak_backings = backings.each_ref().map(Arc::downgrade);
    let workspace_root = tempfile::tempdir().unwrap();
    let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
    let limits = SourceServiceLimits {
        allow_network: false,
        ..SourceServiceLimits::default()
    };
    let make_scope = |slots, limits| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        SourceServiceScope::new_for_test_with_offline_archives(
            workspace.clone(),
            deadline,
            deadline + std::time::Duration::from_secs(1),
            limits,
            None,
            slots,
            false,
        )
    };
    for (left, right) in [
        (0, 1),
        (0, 2),
        (0, 3),
        (0, 4),
        (1, 2),
        (1, 3),
        (1, 4),
        (2, 3),
        (2, 4),
        (3, 4),
    ] {
        for duplicate in [
            backings[left].clone(),
            OfflineArchiveBacking::new(
                backings[left].original_url(),
                [0; 32],
                backings[right].path().clone(),
            ),
        ] {
            let mut slots = [None, None, None, None, None];
            slots[left] = Some(backings[left].clone());
            slots[right] = Some(duplicate);
            assert_eq!(
                make_scope(slots, limits).err(),
                Some(SourceServiceError::InvalidLimits)
            );
        }
        assert!(
            backings
                .iter()
                .all(|backing| Arc::strong_count(backing) == 1)
        );
    }
    let previous = make_scope(
        [
            Some(backings[0].clone()),
            Some(backings[1].clone()),
            None,
            None,
            None,
        ],
        limits,
    )
    .unwrap();
    assert!(
        previous
            .offline_archive_path_for_test(THIRD_URL, backings[2].integrity())
            .is_none()
    );
    drop(previous);
    let previous = make_scope(
        [
            Some(backings[0].clone()),
            Some(backings[1].clone()),
            Some(backings[2].clone()),
            None,
            None,
        ],
        limits,
    )
    .unwrap();
    assert!(
        previous
            .offline_archive_path_for_test(FOURTH_URL, backings[3].integrity())
            .is_none()
    );
    drop(previous);
    let previous = make_scope(
        [
            Some(backings[0].clone()),
            Some(backings[1].clone()),
            Some(backings[2].clone()),
            Some(backings[3].clone()),
            None,
        ],
        limits,
    )
    .unwrap();
    assert!(
        previous
            .offline_archive_path_for_test(FIFTH_URL, backings[4].integrity())
            .is_none()
    );
    drop(previous);
    let scope = make_scope(backings.each_ref().map(|b| Some(b.clone())), limits).unwrap();
    let weak_scope = Arc::downgrade(&scope);
    for backing in &backings {
        assert!(std::ptr::eq(
            scope
                .offline_archive_path_for_test(backing.original_url(), backing.integrity())
                .unwrap(),
            backing.path()
        ));
        assert_eq!(Arc::strong_count(backing), 2);
    }
    assert!(
        scope
            .offline_archive_path_for_test(SECOND_URL, backings[0].integrity())
            .is_none()
    );
    assert!(
        scope
            .offline_archive_path_for_test(THIRD_URL, &[0; 32])
            .is_none()
    );
    assert!(
        scope
            .offline_archive_path_for_test(
                "https://example.invalid/unknown.tar.gz",
                backings[0].integrity()
            )
            .is_none()
    );
    assert!(
        scope
            .offline_archive_path_for_test(FOURTH_URL, &[0; 32])
            .is_none()
    );
    assert!(
        scope
            .offline_archive_path_for_test(FIFTH_URL, &[0; 32])
            .is_none()
    );
    let requests = [
        selected_bcr_file_session_request(&workspace, "cohort-a", fixtures[0].spec.clone()),
        selected_bcr_file_session_request(&workspace, "cohort-b", fixtures[1].spec.clone()),
        selected_bcr_file_session_request(&workspace, "cohort-c", fixtures[2].spec.clone()),
        selected_bcr_file_session_request(&workspace, "cohort-d", fixtures[3].spec.clone()),
        selected_bcr_file_session_request(&workspace, "cohort-e", fixtures[4].spec.clone()),
    ];
    let request_weaks = requests.each_ref().map(Arc::downgrade);
    let runtime = selected_bcr_file_session_runtime();
    let materializer =
        RepositoryMaterializer::new_scoped(workspace.clone(), scope.clone()).unwrap();
    let token = begin_empty(&materializer);
    let mut first_counters = None;
    for (index, request) in requests.iter().enumerate() {
        let attrs = Arc::as_ptr(&request.repo_spec.attributes);
        let owners = Arc::strong_count(&request.repo_spec.attributes);
        let epoch = materializer
            .materialize_native_with_runtime(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(1),
                &runtime,
                Some(&scope),
            )
            .unwrap();
        let (root, instance) = immutable_result(&materializer, request.id.canonical_repo.as_str());
        let view = epoch
            .borrowed_instance_for_namespace(&workspace, instance, 5)
            .unwrap()
            .unwrap();
        assert!(std::ptr::eq(view.request(), request.as_ref()));
        assert_eq!(Arc::as_ptr(&view.request().repo_spec.attributes), attrs);
        assert_eq!(Arc::strong_count(&request.repo_spec.attributes), owners);
        assert_eq!(view.generation_root(), root.as_path());
        assert_eq!(view.request().repo_spec, fixtures[index].spec);
        assert_eq!(
            std::fs::read(root.join("MODULE.bazel")).unwrap(),
            fixtures[index].module_bytes
        );
        assert_eq!(
            std::fs::read(root.join("value.txt")).unwrap(),
            match index {
                0 => b"archive\n".as_slice(),
                1 => b"second archive\n".as_slice(),
                _ => fixtures[index].patched_value.as_slice(),
            }
        );
        if index == 0 {
            first_counters = Some(scope.snapshot());
        }
    }
    let roots = requests
        .each_ref()
        .map(|r| immutable_result(&materializer, r.id.canonical_repo.as_str()));
    for left in 0..roots.len() {
        for right in left + 1..roots.len() {
            assert_ne!(roots[left].1, roots[right].1);
        }
    }
    let counters = scope.snapshot();
    assert_eq!(counters.source_attempts, 14);
    assert_eq!(
        counters.transferred_bytes,
        fixtures
            .iter()
            .map(|f| (f.archive_bytes.len() + f.module_bytes.len()) as u64)
            .sum::<u64>()
            + transform_bytes
    );
    assert_eq!(counters.live_buffer_bytes, 0);
    assert_eq!(scope.check(), Ok(()));
    materializer.accept(token, &requests, vec![]).unwrap();
    for fixture in &fixtures {
        std::fs::remove_file(&fixture.archive).unwrap();
        std::fs::remove_file(&fixture.module).unwrap();
    }
    std::fs::remove_file(&fixtures[2].patch).unwrap();
    std::fs::remove_file(&fixtures[2].overlay).unwrap();
    std::fs::remove_file(&fixtures[3].patch).unwrap();
    std::fs::remove_file(&fixtures[4].patch).unwrap();
    let reuse = begin_empty(&materializer);
    for (index, request) in requests.iter().enumerate() {
        materializer
            .materialize_native_with_runtime(
                reuse,
                request.clone(),
                RepositoryMaterializationGeneration(2),
                &runtime,
                Some(&scope),
            )
            .unwrap();
        assert_eq!(
            immutable_result(&materializer, request.id.canonical_repo.as_str()),
            roots[index]
        );
    }
    let warm = scope.snapshot();
    assert_eq!(
        (
            warm.source_attempts,
            warm.transferred_bytes,
            warm.decoded_bytes,
            warm.written_bytes
        ),
        (
            counters.source_attempts,
            counters.transferred_bytes,
            counters.decoded_bytes,
            counters.written_bytes
        )
    );
    materializer.discard(reuse).unwrap();
    for fixture in &fixtures {
        std::fs::write(&fixture.archive, &fixture.archive_bytes).unwrap();
        std::fs::write(&fixture.module, &fixture.module_bytes).unwrap();
    }
    std::fs::write(&fixtures[2].patch, &third_patch).unwrap();
    std::fs::write(&fixtures[2].overlay, &third_overlay).unwrap();
    std::fs::write(&fixtures[3].patch, FOURTH_PATCH).unwrap();
    std::fs::write(&fixtures[4].patch, FIFTH_PATCH).unwrap();
    let first = first_counters.unwrap();
    let counter_value = |snapshot: crate::runtime::dice::source_service::SourceServiceCounters,
                         counter| match counter {
        SourceCounter::TransferBytes => snapshot.transferred_bytes,
        SourceCounter::DecodedBytes => snapshot.decoded_bytes,
        SourceCounter::WrittenBytes => snapshot.written_bytes,
        _ => unreachable!(),
    };
    for case in 0..9 {
        let mut constrained = limits;
        let counter = [
            SourceCounter::TransferBytes,
            SourceCounter::DecodedBytes,
            SourceCounter::WrittenBytes,
        ][case.min(2)];
        match case {
            0 => constrained.transferred_bytes = first.transferred_bytes + 1,
            1 => constrained.decoded_bytes = first.decoded_bytes + 1,
            2 => constrained.written_bytes = first.written_bytes + 1,
            _ => (),
        }
        let owner = make_scope(backings.each_ref().map(|b| Some(b.clone())), constrained).unwrap();
        let weak_owner = Arc::downgrade(&owner);
        let failed = RepositoryMaterializer::new_scoped(workspace.clone(), owner.clone()).unwrap();
        let session = begin_empty(&failed);
        let held_root = if matches!(case, 3 | 6 | 8) {
            owner.cancel();
            None
        } else {
            failed
                .materialize_native_with_runtime(
                    session,
                    requests[0].clone(),
                    RepositoryMaterializationGeneration(3),
                    &runtime,
                    Some(&owner),
                )
                .unwrap();
            assert_eq!(
                counter_value(owner.snapshot(), counter),
                counter_value(first, counter)
            );
            Some(immutable_result(&failed, "cohort-a").0)
        };
        let selected = match case {
            5 | 6 => 3,
            7 | 8 => 4,
            _ => 1,
        };
        if matches!(case, 4 | 5 | 7) {
            std::fs::write(&fixtures[selected].archive, b"corrupt archive").unwrap();
        }
        let result = failed.materialize_native_with_runtime(
            session,
            requests[selected].clone(),
            RepositoryMaterializationGeneration(3),
            &runtime,
            Some(&owner),
        );
        if matches!(case, 4 | 5 | 7) {
            result.unwrap();
            assert!(matches!(
                active_result(&failed, requests[selected].id.canonical_repo.as_str()),
                RepositoryMaterializationResult::TransportError { .. }
            ));
            assert_eq!(owner.check(), Ok(()));
        } else {
            let expected = if matches!(case, 3 | 6 | 8) {
                SourceServiceError::Cancelled
            } else {
                SourceServiceError::Limit(counter)
            };
            assert_eq!(result, Err(RepositorySessionError::SourceService(expected)));
            assert_eq!(owner.check(), Err(expected));
            if matches!(case, 3 | 6 | 8) {
                assert_eq!(owner.snapshot().source_attempts, 0);
            }
        }
        assert_eq!(owner.snapshot().live_buffer_bytes, 0);
        failed.discard(session).unwrap();
        if let Some(root) = held_root {
            assert!(!root.exists());
        }
        drop(failed);
        drop(owner);
        assert!(weak_owner.upgrade().is_none());
    }
    eprintln!("WP1119_SWIFT_SESSION complete");
    println!(
        "WP1084_OFFLINE_COHORT_LAYOUT backing={}/{} slots={}/{} scope={}/{}",
        std::mem::size_of::<OfflineArchiveBacking>(),
        std::mem::align_of::<OfflineArchiveBacking>(),
        std::mem::size_of::<[Option<Arc<OfflineArchiveBacking>>; 5]>(),
        std::mem::align_of::<[Option<Arc<OfflineArchiveBacking>>; 5]>(),
        std::mem::size_of::<SourceServiceScope>(),
        std::mem::align_of::<SourceServiceScope>()
    );
    drop(requests);
    drop(backings);
    drop(scope);
    assert!(weak_scope.upgrade().is_some());
    assert!(weak_backings.iter().all(|weak| weak.upgrade().is_some()));
    drop(materializer);
    assert!(weak_scope.upgrade().is_none());
    assert!(weak_backings.iter().all(|weak| weak.upgrade().is_none()));
    assert!(request_weaks.iter().all(|weak| weak.upgrade().is_none()));
    assert!(roots.iter().all(|(root, _)| !root.exists()));
}
