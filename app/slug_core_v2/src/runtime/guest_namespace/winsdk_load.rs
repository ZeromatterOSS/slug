//! Bazel 9.2 registers the WinSDK wildcard on Linux too. Its generated
//! BUILD is empty, so neither a literal 'all' nor any toolchain can match.
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_identity_v2::ApparentRepoName;

use super::*;
use crate::runtime::dice::source_preparation::locked_query::WINSDK_REPO;

const WILDCARD: &str = "@local_config_winsdk//:all";

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    reservation: &RepositoryWorkspaceReservationDemand,
) -> Result<(), NativeDemandSessionError> {
    let key = reservation.key();
    if key.repository().as_str() != WINSDK_REPO || key.ordinal() != 0 {
        return Err(refused("foreign_winsdk_slot"));
    }
    let inventory = toolchain_load::registered_package(
        tx,
        command,
        reservation,
        "BUILD",
        empty_build,
        |selected| {
            let alias = ApparentRepoName::new("local_config_winsdk").unwrap();
            builtin_registration(selected.toolchains().map(|row| {
                (
                    row.mapping_context().as_str(),
                    row.raw_pattern(),
                    row.mapping_target(&alias).map(|repo| repo.as_str()),
                )
            }))
            .then_some(())
            .ok_or("wrong_winsdk_registration")
        },
    )
    .await?;
    let loaded = inventory
        .result()
        .loaded()
        .map_err(|_| refused("winsdk_package_load"))?;
    if !loaded.targets.is_empty()
        || !loaded.direct_load_roots.is_empty()
        || !loaded.reachable_loads.is_empty()
    {
        return Err(refused("unexpected_winsdk_inventory"));
    }
    Ok(())
}

fn empty_build(bytes: &[u8]) -> Result<(), &'static str> {
    bytes.is_empty().then_some(()).ok_or("changed_winsdk_build")
}

fn builtin_registration<'a>(
    rows: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>,
) -> bool {
    rows.filter(|(owner, pattern, _)| *owner == "bazel_tools" && *pattern == WILDCARD)
        .map(|(_, _, target)| target)
        .eq([Some(WINSDK_REPO)])
}

#[test]
fn locked_winsdk_registration_requires_one_mapped_builtin_wildcard() {
    use slug_bzlmod_v2::BuiltinBazelToolsSnapshot;
    use slug_bzlmod_v2::BuiltinBazelToolsSourceFileError;

    let snapshot = BuiltinBazelToolsSnapshot::Bazel9_2;
    let mut module = "";
    snapshot
        .visit_validated_catalog::<BuiltinBazelToolsSourceFileError>(
            snapshot.route_identity(),
            |path, body, _, _| {
                if path == "MODULE.bazel" {
                    module = std::str::from_utf8(body).unwrap();
                }
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(module.matches(WILDCARD).count(), 1);
    let row = ("bazel_tools", WILDCARD, Some(WINSDK_REPO));
    let other = ("", WILDCARD, Some(WINSDK_REPO));
    assert!(builtin_registration([other, row].into_iter()));
    assert!(!builtin_registration([other].into_iter()));
    assert!(!builtin_registration([row, row].into_iter()));
    for (pattern, target) in [
        ("@local_config_winsdk//:*", Some(WINSDK_REPO)),
        (WILDCARD, None),
        (WILDCARD, Some("local_config_winsdk")),
    ] {
        assert!(!builtin_registration(
            [("bazel_tools", pattern, target)].into_iter()
        ));
    }
}

#[test]
fn locked_winsdk_requires_zero_build_bytes_even_for_an_empty_package() {
    assert_eq!(empty_build(b""), Ok(()));
    assert!(empty_build(b"\n").is_err());
    assert!(empty_build(b"# empty\n").is_err());
}
