use slug_identity_v2::ApparentLabel;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;
use slug_identity_v2::RepositoryMapping;
use slug_identity_v2::RepositoryMappingId;

use super::*;

fn mapped_label(id: &str) -> slug_identity_v2::CanonicalLabel {
    let mapping = RepositoryMapping::new(RepositoryMappingId::new(id).unwrap());
    ApparentLabel::parse("//pkg:target")
        .unwrap()
        .resolve(&mapping)
}

#[test]
fn configured_owner_label_audit_covers_complete_mapping_id_before_retention() {
    let short = mapped_label("short");
    let long_id = "mapping-provenance".repeat(512);
    let long = mapped_label(&long_id);
    let mut small = Audit::default();
    small.label(&short).unwrap();
    let mut large = Audit::default();
    large.label(&long).unwrap();
    let before = small.native.intrinsic_shape();
    let after = large.native.intrinsic_shape();
    assert_eq!(after.bytes - before.bytes, long_id.len() - "short".len());
    assert_eq!(after.visits, before.visits);

    let mut bounded = Audit::default();
    bounded
        .native
        .charge_bytes(slug_build_api_v2::published_value::BYTE_LIMIT - after.bytes + 1)
        .unwrap();
    assert!(bounded.label(&long).unwrap_err().contains("bytes"));
    assert!(bounded.native.charge_visit().is_err());
}

#[test]
fn configured_dependencies_share_the_exact_cloned_label() {
    let label = mapped_label("short");
    let configuration = crate::key::ConfigurationKey::target("cfg").unwrap();
    let key = ConfiguredTargetKey::new(label.clone(), configuration.clone());
    let shared = key.clone();
    let distinct = ConfiguredTargetKey::new(label, configuration);
    assert_eq!(key, distinct);
    assert!(Arc::ptr_eq(key.label_owner(), shared.label_owner()));

    let first = ConfiguredNodeKey::configured(key);
    let visit_count = |second| {
        let mut audit = Audit::default();
        audit.node_key(&first).unwrap();
        audit
            .node_key(&ConfiguredNodeKey::configured(second))
            .unwrap();
        audit.intrinsic_shape().visits
    };
    // The guarded allocation holds the label and its four text slots.
    assert_eq!(visit_count(distinct) - visit_count(shared), 5);
}

#[test]
fn configured_execution_contexts_pay_one_body_per_exact_allocation() {
    use slug_configuration_v2::HostPathFlavor;
    use slug_configuration_v2::native::host::ActionEnvironmentHost;
    use slug_configuration_v2::native::host::ActionEnvironmentHostOs;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap()
    .with_action_environment_host(ActionEnvironmentHost::without_environment(
        ActionEnvironmentHostOs::Linux,
    ));
    let key = ConfiguredTargetKey::new(
        mapped_label("short"),
        crate::ConfigurationKey::from_slug(SlugConfiguration::default_target(&host).unwrap()),
    );
    let first = Arc::new(ConfiguredActionOwnerContext::unresolved_default(key).unwrap());
    let distinct = Arc::new(first.as_ref().clone());
    assert_eq!(first, distinct);
    let weak = Arc::downgrade(&first);

    let mut audit = Audit::default();
    audit.action_context(&first).unwrap();
    let admitted = audit.intrinsic_shape();
    audit.action_context(&first).unwrap();
    let repeated = audit.intrinsic_shape();
    assert_eq!(repeated.visits - admitted.visits, 1);
    assert_eq!(repeated.edges - admitted.edges, 1);
    assert_eq!(repeated.bytes, admitted.bytes);

    audit.action_context(&distinct).unwrap();
    let foreign = audit.intrinsic_shape();
    assert!(foreign.visits - repeated.visits > 1);
    assert!(foreign.bytes > repeated.bytes);
    drop(first);
    assert!(weak.upgrade().is_some());
    drop(audit);
    assert!(weak.upgrade().is_none());
}

fn mapping_entries() -> Arc<[(ApparentRepoName, CanonicalRepoName)]> {
    Arc::from([(
        ApparentRepoName::new("dependency").unwrap(),
        CanonicalRepoName::new("dependency+").unwrap(),
    )])
}

#[test]
fn runfiles_mapping_audit_shares_only_the_exact_entry_backing() {
    let entries = mapping_entries();
    let weak = Arc::downgrade(&entries);
    let mapping = RunfilesRepositoryMapping::new(entries.clone(), Some("group".into()));
    let shared = RunfilesRepositoryMapping::new(entries, Some("longer-group".into()));
    let mut reserved_name = String::with_capacity(1024);
    reserved_name.push_str("dependency");
    let separate = RunfilesRepositoryMapping::new(
        Arc::from([(
            ApparentRepoName::new(reserved_name).unwrap(),
            mapping.entries()[0].1.clone(),
        )]),
        Some("group".into()),
    );
    assert_eq!(mapping, separate);
    assert_ne!(mapping, shared);

    let mut audit = Audit::default();
    audit.runfiles_mapping(&mapping).unwrap();
    let first = audit.intrinsic_shape();
    assert!(audit.native.intrinsic_shape().bytes > first.bytes);

    audit.runfiles_mapping(&shared).unwrap();
    let second = audit.intrinsic_shape();
    assert_eq!(second.visits - first.visits, 2);
    assert_eq!(second.edges, first.edges);

    audit.runfiles_mapping(&separate).unwrap();
    let third = audit.intrinsic_shape();
    assert_eq!(third.visits - second.visits, first.visits);
    let extra_capacity = separate.entries()[0].0.retained_capacity_bytes()
        - mapping.entries()[0].0.retained_capacity_bytes();
    assert_eq!(third.bytes - second.bytes, first.bytes + extra_capacity);
    assert_eq!(third.edges - second.edges, first.edges);

    drop((mapping, shared));
    assert!(weak.upgrade().is_some());
    drop(audit);
    assert!(weak.upgrade().is_none());
}

#[test]
fn runfiles_mapping_audit_prepays_its_memo_before_cloning_a_guard() {
    let mapping = RunfilesRepositoryMapping::new(mapping_entries(), None);
    let mut first = Audit::default();
    first.runfiles_mapping(&mapping).unwrap();
    let required = first.native.charged_bytes();
    drop(first);

    let limit = slug_build_api_v2::published_value::BYTE_LIMIT;
    let mut exact = Audit::default();
    exact.native.charge_bytes(limit - required).unwrap();
    exact.runfiles_mapping(&mapping).unwrap();
    assert_eq!(exact.native.charged_bytes(), limit);
    drop(exact);

    let mut over = Audit::default();
    over.native.charge_bytes(limit - required + 1).unwrap();
    assert!(
        over.runfiles_mapping(&mapping)
            .unwrap_err()
            .contains("bytes")
    );
    assert_eq!(Arc::strong_count(mapping.entries_owner()), 1);
    assert!(over.native.charge_visit().is_err());
}
