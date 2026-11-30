//! Supervised private checkpoint on the unchanged Slug crate-universe source.
use std::time::Duration;
use std::time::Instant;

use slug_bzlmod_v2::GuestLabelDataPolicy;
use slug_bzlmod_v2::GuestNamespaceLimits;
use slug_bzlmod_v2::GuestNamespacePolicy;
use slug_bzlmod_v2::RepositoryEnvironmentEntry;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_bzlmod_v2::RuntimeSourceDeclarationPolicy;
use slug_bzlmod_v2::RuntimeSourceLimits;
use slug_loading_v2::GuestNamespaceFactsError;
use slug_loading_v2::RuntimeSourceProfileKey;
use slug_loading_v2::SelectedExtensionToolSourceRequestsKey;
use slug_loading_v2::SelectedGuestNamespaceFactsKey;
use slug_workspace_v2::ImageChargedPath;

use super::*;
use crate::runtime::ProcessHostOwner;
use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
use crate::runtime::repository_physical_root::RepositoryRootResources;

#[test]
#[ignore = "requires the supervised current checkout, pinned registry and archive distdir"]
fn actual_slug_crates_query_reaches_missing_path_label_boundary() {
    let workspace = std::env::current_dir().unwrap();
    let registry = std::env::var("SLUG_GENUINE_QUERY_REGISTRY").unwrap();
    let distdir = std::env::var("SLUG_GENUINE_QUERY_DISTDIR").unwrap();
    assert!(registry.starts_with("file://"));
    let runtime = WorkspaceRuntime::new(&workspace, ProcessHostOwner::native()).unwrap();
    let normalized = runtime.repository_materializer.workspace().dupe();
    let mut request = NativeDemandRequestInputBundle::normalized_initial();
    request.registry_urls = RegistryUrls::from_request(&workspace, &[registry]).unwrap();
    request.archive_distdirs =
        crate::runtime::ArchiveDistdirPolicy::from_request(&workspace, &[distdir]).unwrap();
    request.lockfile_mode = LockfileMode::Off;
    request.repository_environment = RepositoryEnvironmentSnapshot::from_canonical(Arc::from([
        RepositoryEnvironmentEntry::new("CC", "/usr/bin/gcc"),
        RepositoryEnvironmentEntry::new("PATH", "/usr/bin:/bin"),
    ]))
    .unwrap();
    let budget = runtime.image_resources.descriptor_budget();
    let pinned = ImageChargedPath::pin_existing(normalized.dupe(), budget).unwrap();
    request.runtime_sources = Some(
        RuntimeSourceDeclarationPolicy::new(&pinned, &[], RuntimeSourceLimits::default(), budget)
            .unwrap(),
    );
    request.guest_namespace = Some(
        GuestNamespacePolicy::new(
            1001,
            1002,
            1001,
            1002,
            9,
            7,
            8,
            0o755,
            GuestNamespaceLimits::default(),
        )
        .and_then(|policy| {
            policy.with_label_data(GuestLabelDataPolicy::IssuedFileLeaves { max_witnesses: 64 })
        })
        .unwrap(),
    );
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(512 << 20, 512, 8 << 30).unwrap(),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(27);
    let scope = source_service::SourceServiceScope::new_command(
        normalized.dupe(),
        deadline,
        deadline + Duration::from_secs(3),
        source_service::SourceServiceLimits {
            allow_network: false,
            ..source_service::SourceServiceLimits::default()
        },
        resources,
    )
    .unwrap();
    let owner_key = SelectedPreparationOwnerKey::new(
        normalized.dupe(),
        &ApparentRepoName::new("slug_crates").unwrap(),
        runtime.image_resources.descriptor_budget(),
    )
    .unwrap();
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command_with_scope(request.clone(), Some(&scope))
            .unwrap()
            .into_command(),
    );
    let found = runtime.resolve_preparation_owner(&mut guard, &owner_key, 128, deadline, None);
    let owner = selected_tool_source::prepare::finalize(&runtime, &mut guard, found, deadline)
        .expect("normal root route selects the pinned extension owner");
    assert_eq!(owner.requested().as_str(), "rules_rust++crate+slug_crates");
    println!("PINNED_QUERY owner=rules_rust++crate+slug_crates");
    let checkpoint = slug_loading_v2::HostSelectedExtensionScratchPrefixKey::new(
        normalized.dupe(),
        owner.owner().dupe(),
        SelectedScratchPolicy::plain(),
    );
    let query = RootQueryCommandObservationKey::new(
        normalized,
        "@slug_crates//:all",
        QueryOrder::Auto,
        QueryPolicy::default(),
        QueryOutputCompletion::Standard,
    )
    .unwrap();
    let detected = runtime
        .discover_selected_extension_checkpoint(
            request.clone(),
            query.clone(),
            checkpoint.clone(),
            &scope,
        )
        .expect("scoped Query requests the pinned first process");
    let observed = detected.observed();
    let prefix = observed.prefix();
    let arguments = prefix.process().arguments();
    assert_eq!(prefix.process_index(), 0);
    assert!(genuine_root::query_shape(arguments.len(), |index| {
        let operand = &arguments[index];
        (genuine_root::operand_kind(operand), operand.spelling())
    }));
    let marker = observed
        .label_sources()
        .iter()
        .map(|witness| witness.selection().selected_file().as_path())
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name == "slug_rust_host_tools")
        })
        .expect("host-tools derivation retains its original Label");
    assert!(
        arguments
            .iter()
            .all(|argument| Path::new(argument.spelling()) != marker)
    );
    println!(
        "PINNED_QUERY checkpoint=locked-query argc={}",
        arguments.len()
    );
    drop(detected);

    let key = SelectedGuestNamespaceFactsKey::new(RuntimeSourceProfileKey::new(
        SelectedExtensionToolSourceRequestsKey::new(
            checkpoint,
            genuine_root::inputs_tool_policy().unwrap(),
        ),
    ));
    let result = runtime.prepare_selected_extension_first(request, query, key, &scope);
    assert!(
        matches!(
            result,
            Err(NativeDemandSessionError::Computation(ref cause))
                if matches!(
                    cause.downcast_ref::<GuestNamespaceFactsError>(),
                    Some(GuestNamespaceFactsError::Data(slug_loading_v2::SelectedDataLabelError::Image(
                        slug_workspace_v2::InputImageError::Missing,
                    )))
                )
        ),
        "expected the admitted data path frontier: {result:?}"
    );
    scope.check().unwrap();
    let preflight = runtime.begin_native_demand_command().unwrap();
    assert!(preflight.path_observations().observations().is_empty());
    NativeDemandAbortGuard::new(preflight.into_command())
        .discard()
        .unwrap();
    println!("PINNED_QUERY preparation=missing-label-data");
}
