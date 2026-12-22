//! Witness selected MODULE registrations and the generated package they read.
//! Other registration rows can still need unrelated repositories.
use slug_bzlmod_v2::HostSelectedRegistrationPatterns;
use slug_bzlmod_v2::HostSelectedRegistrationPatternsObservationKey;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalRepoName;
use slug_identity_v2::PackageIdentifier;
use slug_loading_v2::AttributeProvenance;
use slug_loading_v2::CoercedAttributeValue;
use slug_loading_v2::HostPackageInventoryObservationKey;
use slug_loading_v2::ObservedHostPackageInventory;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::package::NativeToolchainTarget;

use super::*;
use crate::runtime::dice::source_preparation::locked_query::TOOLCHAINS_REPO;

const WILDCARD: &str = "@rust_toolchains//:all";
const NIGHTLY: &str = "rust_linux_x86_64__x86_64-unknown-linux-gnu__nightly";

fn invalid(reason: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 2,
        stage: "locked_toolchain_load",
        reason: reason.into(),
    }
}

pub(super) async fn registered_package(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    reservation: &RepositoryWorkspaceReservationDemand,
    file: &'static str,
    verify_build: impl FnOnce(&[u8]) -> Result<(), &'static str>,
    verify_registration: fn(&HostSelectedRegistrationPatterns) -> Result<(), &'static str>,
) -> Result<ObservedHostPackageInventory, NativeDemandSessionError> {
    registered_package_with_read(
        tx,
        command,
        reservation,
        file,
        |_, bytes| verify_build(bytes),
        verify_registration,
    )
    .await
}

pub(super) async fn registered_package_with_read(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    reservation: &RepositoryWorkspaceReservationDemand,
    file: &'static str,
    verify_build: impl FnOnce(&PathObservationDemand, &[u8]) -> Result<(), &'static str>,
    verify_registration: fn(&HostSelectedRegistrationPatterns) -> Result<(), &'static str>,
) -> Result<ObservedHostPackageInventory, NativeDemandSessionError> {
    let key = reservation.key();
    let build = file_writer::issued_file(command, reservation, file)?;
    // Capture the configured root's existing input before either witness runs.
    let Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) =
        command.path_observations.get(&build).map(Arc::as_ref)
    else {
        return Err(invalid("missing_configured_toolchain_build"));
    };
    verify_build(&build, bytes).map_err(invalid)?;

    let patterns = HostSelectedRegistrationPatternsObservationKey::new(key.workspace().clone());
    let SourcePreparationOutcome::Complete(Ok(patterns)) = tx
        .compute(&patterns)
        .await
        .map_err(|_| invalid("registration_compute"))?
    else {
        return Err(invalid("registration_observation"));
    };
    let selected = patterns
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| invalid("registration_error"))?;
    verify_registration(selected).map_err(invalid)?;

    let package = HostPackageInventoryObservationKey::new(
        key.workspace().clone(),
        PackageIdentifier::new(key.repository().clone(), PackagePath::root()),
    );
    let SourcePreparationOutcome::Complete(Ok(observed)) = tx
        .compute(&package)
        .await
        .map_err(|_| invalid("toolchain_package_compute"))?
    else {
        return Err(invalid("toolchain_package_observation"));
    };
    if observed.observations().get(&build) != command.path_observations.get(&build) {
        return Err(invalid("foreign_toolchain_build"));
    }
    Ok(observed)
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    reservation: &RepositoryWorkspaceReservationDemand,
) -> Result<(), NativeDemandSessionError> {
    if reservation.key().repository().as_str() != TOOLCHAINS_REPO {
        return Err(invalid("foreign_toolchain_repository"));
    }
    let inventory = registered_package(
        tx,
        command,
        reservation,
        "BUILD.bazel",
        locked_query::verify_toolchains_build,
        |selected| {
            let alias = ApparentRepoName::new("rust_toolchains").unwrap();
            root_registration(selected.toolchains().map(|row| {
                (
                    row.mapping_context(),
                    row.raw_pattern(),
                    row.mapping_target(&alias),
                )
            }))
            .then_some(())
            .ok_or("wrong_root_registration")
        },
    )
    .await?;
    let loaded = inventory
        .result()
        .loaded()
        .map_err(|_| invalid("toolchain_package_load"))?;
    if loaded.targets.len() != 78 || !loaded.direct_load_roots.is_empty() {
        return Err(invalid("unexpected_toolchain_inventory"));
    }
    let mut found = false;
    for target in &loaded.targets {
        let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
            toolchain_type,
            implementation,
            exec_compatible_with,
            target_compatible_with,
            use_target_platform_constraints,
            target_settings,
        }) = &target.kind
        else {
            return Err(invalid("unexpected_toolchain_kind"));
        };
        // A literal 'all' target takes precedence over wildcard expansion.
        if target.name == "all" {
            return Err(invalid("ambiguous_toolchain_wildcard"));
        }
        if target.name == NIGHTLY {
            if found
                || *use_target_platform_constraints.value()
                || use_target_platform_constraints.provenance() != AttributeProvenance::Default
                || !nightly(
                    toolchain_type,
                    implementation,
                    exec_compatible_with.value(),
                    target_compatible_with.value(),
                    target_settings.value(),
                )
            {
                return Err(invalid("changed_linux_toolchain"));
            }
            found = true;
        }
    }
    found
        .then_some(())
        .ok_or_else(|| invalid("missing_linux_toolchain"))
}

fn root_registration<'a>(
    rows: impl Iterator<
        Item = (
            &'a CanonicalRepoName,
            &'a str,
            Option<&'a CanonicalRepoName>,
        ),
    >,
) -> bool {
    // rules_rust also registers this spelling. Only the root's own row counts.
    rows.filter(|(repo, _, _)| repo.is_root())
        .map(|(_, pattern, target)| (pattern, target.map(CanonicalRepoName::as_str)))
        .eq([(WILDCARD, Some(TOOLCHAINS_REPO))])
}

fn label(value: &str) -> CanonicalLabel {
    CanonicalLabel::parse(value).unwrap()
}

fn nightly(
    ty: &CanonicalLabel,
    implementation: &CanonicalLabel,
    exec: &[CanonicalLabel],
    target: &[CanonicalLabel],
    settings: &CoercedAttributeValue,
) -> bool {
    let linux = [
        label("@@platforms//cpu:x86_64"),
        label("@@platforms//os:linux"),
    ];
    ty == &label("@@rules_rust+//rust:toolchain")
        && implementation
            == &label(
                "@@rules_rust++rust+rust_linux_x86_64__x86_64-unknown-linux-gnu__nightly_tools//:rust_toolchain",
            )
        && exec == linux
        && target == linux
        && settings
            == &CoercedAttributeValue::label_list([label(
                "@@rules_rust+//rust/toolchain/channel:nightly",
            )])
}

#[test]
fn locked_toolchain_registration_requires_the_root_wildcard_and_mapping() {
    let root = CanonicalRepoName::root();
    let hub = CanonicalRepoName::new(TOOLCHAINS_REPO).unwrap();
    let rules = CanonicalRepoName::new("rules_rust+").unwrap();
    let row = (&root, WILDCARD, Some(&hub));
    let other = (&rules, WILDCARD, Some(&hub));
    assert!(root_registration([row, other].into_iter()));
    assert!(!root_registration([other].into_iter()));
    assert!(!root_registration([row, row].into_iter()));
    assert!(!root_registration(
        [(&root, WILDCARD, Some(&rules))].into_iter()
    ));
    assert!(!root_registration(
        [(&root, "@rust_toolchains//:*", Some(&hub))].into_iter()
    ));
}

#[test]
fn locked_toolchain_declaration_checks_implementation_constraints_and_channel() {
    let ty = label("@@rules_rust+//rust:toolchain");
    let implementation = label(&format!(
        "@@rules_rust++rust+{NIGHTLY}_tools//:rust_toolchain"
    ));
    let linux = [
        label("@@platforms//cpu:x86_64"),
        label("@@platforms//os:linux"),
    ];
    let reversed = [linux[1].clone(), linux[0].clone()];
    let settings =
        CoercedAttributeValue::label_list([label("@@rules_rust+//rust/toolchain/channel:nightly")]);
    assert!(nightly(&ty, &implementation, &linux, &linux, &settings));
    assert!(!nightly(&ty, &ty, &linux, &linux, &settings));
    assert!(!nightly(&ty, &implementation, &reversed, &linux, &settings));
    assert!(!nightly(&ty, &implementation, &linux, &reversed, &settings));
    assert!(!nightly(
        &ty,
        &implementation,
        &linux,
        &linux,
        &CoercedAttributeValue::label_list([label("@@rules_rust+//rust/toolchain/channel:stable")])
    ));
}
