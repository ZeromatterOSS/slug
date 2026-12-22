//! Inspect the resumed Cquery's first non-path demand without advancing it.
use slug_bzlmod_v2::RepoSpec;
use slug_bzlmod_v2::SelectedScratchProcessResult;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;
use slug_loading_v2::HostSelectedExtensionOwnerCertificate;

pub(in crate::runtime::dice) fn verify_frontier(
    need: &SourcePreparationNeeds,
    result: &SelectedScratchProcessResult,
    certificate: &HostSelectedExtensionOwnerCertificate,
) -> Result<usize, String> {
    // Use the already verified certificate's order, independent of the
    // ordinal supplied by the reservation.
    let (ordinal, (repo, spec, _, mapping)) = certificate
        .iter()
        .enumerate()
        .find(|(_, (_, _, name, _))| *name == "slug_crates")
        .ok_or("missing_frontier_hub")?;
    let prefix = result.prefix();
    if prefix.process_index() != 1
        || prefix.owner().unique_name().as_str() != "rules_rust++crate"
        || repo.as_str() != "rules_rust++crate+slug_crates"
        || mapping.context_repo() != repo
        || mapping.entries().get("slug_crates") != Some(repo)
    {
        return Err("foreign_frontier_hub".into());
    }
    let expected = RepositoryWorkspaceStableKey::new(
        prefix.workspace().normalized_ref().clone(),
        prefix.owner().clone(),
        repo.clone(),
        ordinal,
    )
    .map_err(|_| "invalid_frontier_hub")?;
    verify_reservation(need, &expected, spec)
}

fn verify_reservation(
    need: &SourcePreparationNeeds,
    expected: &RepositoryWorkspaceStableKey,
    spec: &RepoSpec,
) -> Result<usize, String> {
    let reservations = need.workspace_reservations();
    let Some(demand) = reservations.values().next().filter(|demand| {
        reservations.len() == 1
            && *need == SourcePreparationNeeds::repository_workspace_reservation((*demand).clone())
    }) else {
        return Err(format!(
            "unexpected_frontier reservations={} operations={} paths={} environment={} bootstrap={} \
             materializations={} snapshots={} downloads={} processes={} elf={} executes={} filesystem={}",
            reservations.len(),
            need.workspace_operations().len(),
            need.path_observations()
                .map_or(0, |paths| paths.demands().len()),
            need.repository_environment()
                .map_or(0, |env| env.names().len()),
            usize::from(need.root_module_bootstrap_request().is_some()),
            need.repository_materializations().len(),
            need.source_snapshots().len(),
            need.selected_extension_downloads().len(),
            usize::from(need.selected_extension_process_request().is_some()),
            need.scratch_elf_metadata_requests()
                .map_or(0, |elf| elf.len()),
            need.repository_executes().len(),
            need.repository_filesystem_operations().len(),
        ));
    };
    let key = demand.key();
    if key.as_ref() != expected {
        return Err(format!(
            "unexpected_reservation same_workspace={} same_owner={} same_repo={} ordinal={} expected={}",
            key.workspace() == expected.workspace(),
            key.owner() == expected.owner(),
            key.repository() == expected.repository(),
            key.ordinal(),
            expected.ordinal(),
        ));
    }
    if demand.repo_spec().as_ref() != spec {
        return Err("changed_frontier_spec".into());
    }
    Ok(expected.ordinal())
}

#[test]
fn locked_frontier_requires_one_unmixed_reservation_at_the_certified_slot() {
    use std::sync::Arc;

    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::NeedPathObservations;
    use slug_workspace_v2::NormalizedAbsolutePath;
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationNamespace;
    use slug_workspace_v2::PathObservationOperation;

    let workspace = NormalizedAbsolutePath::new("/private-frontier").unwrap();
    let owner = crate::runtime::dice::physical_root_owner_for_test();
    let slot = |name: &str, ordinal| {
        RepositoryWorkspaceStableKey::new(
            workspace.clone(),
            owner.clone(),
            CanonicalRepoName::new(name).unwrap(),
            ordinal,
        )
        .unwrap()
    };
    let spec = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@//:private.bzl").unwrap(),
            rule_name: "private_rule".into(),
        },
        attributes: Arc::default(),
    };
    let reserve = |key| {
        let demand =
            RepositoryWorkspaceReservationDemand::new(Arc::new(key), Arc::new(spec.clone()))
                .unwrap();
        SourcePreparationNeeds::repository_workspace_reservation(Arc::new(demand))
    };
    let key = slot("hub", 3);
    let one = reserve(key.clone());
    let other = reserve(slot("other", 4));
    let path =
        SourcePreparationNeeds::path(NeedPathObservations::singleton(PathObservationDemand::new(
            PathObservationNamespace::Host,
            workspace.clone(),
            PathObservationOperation::Lstat,
        )));
    assert_eq!(verify_reservation(&one, &key, &spec), Ok(3));
    for foreign in [slot("hub", 4), slot("other", 3)] {
        assert!(verify_reservation(&one, &foreign, &spec).is_err());
    }
    for unexpected in [
        one.try_union(&other).unwrap(),
        one.try_union(&path).unwrap(),
        path,
    ] {
        let error = verify_reservation(&unexpected, &key, &spec).unwrap_err();
        assert!(error.starts_with("unexpected_frontier ") && !error.contains("private"));
    }
    let mut changed = spec.clone();
    changed.rule_id.rule_name = "changed".into();
    assert_eq!(
        verify_reservation(&one, &key, &changed),
        Err("changed_frontier_spec".into())
    );
}
