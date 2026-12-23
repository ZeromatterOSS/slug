//! Recheck the rules_cc 0.2.17 resolve_labels inputs without acquiring a
//! new source or satisfying a path request.
use slug_bzlmod_v2::HostRepositoryLabelPathObservationKey;
use slug_bzlmod_v2::HostRepositoryLabelPathValue;
use slug_bzlmod_v2::HostRepositorySourceRoute;
use slug_bzlmod_v2::RepositoryLabelPathAddress;
use slug_bzlmod_v2::RepositorySourceSnapshotEpochKey;
use slug_bzlmod_v2::RepositorySourceSnapshotNode as Node;
use slug_bzlmod_v2::RepositorySourceSnapshotRequest;
use slug_bzlmod_v2::RepositorySourceSnapshotState;
use slug_identity_v2::CanonicalRepoName;
use slug_workspace_v2::PathNodeKind;

use super::*;

const PACKAGE: &str = "cc/private/toolchain";
const ARMEABI: &str = "armeabi_cc_toolchain_config.bzl";
const UNIX: &str = "unix_cc_toolchain_config.bzl";
// unix_cc_configure.bzl:350–360, in resolution order.
const LABELS: [&str; 9] = [
    "BUILD.tpl",
    "generate_system_module_map.sh",
    ARMEABI,
    UNIX,
    "linux_cc_wrapper.sh.tpl",
    "validate_static_library.sh.tpl",
    "osx_cc_wrapper.sh.tpl",
    "clang_deps_scanner_wrapper.sh.tpl",
    "gcc_deps_scanner_wrapper.sh.tpl",
];

fn file(name: &str, node: &Node) -> bool {
    let Node::File(digest) = node else {
        return false;
    };
    let (size, sha) = match name {
        UNIX => (
            73_084,
            "c0a1b0bd67cab1920667232d5cc06c00317f660364dee4b263b9adad31cdaee9",
        ),
        ARMEABI => (
            3_177,
            "12b10598f9772e44844969c3be395b76a6849f5656e8c2d60ef8cc0477c1e76a",
        ),
        _ => return true,
    };
    digest.size_bytes() == size && hex::encode(digest.sha256()) == sha
}

fn label_matches(
    value: &HostRepositoryLabelPathValue,
    marker: &PathObservationDemand,
    name: &str,
) -> bool {
    value.namespace() == marker.namespace()
        && value.path().as_path().as_os_str()
            == marker.path().as_path().with_file_name(name).as_os_str()
}

pub(super) async fn source(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
) -> Result<RepositorySourceSnapshotState, NativeDemandSessionError> {
    let profile = Profile::RulesCc;
    let build = profile
        .issued_file(command, "cc/private/toolchain/BUILD")
        .map_err(refused)?;
    let marker = PathObservationDemand::new(
        build.namespace(),
        build.path().clone(),
        PathObservationOperation::Lstat,
    );
    let repo = CanonicalRepoName::new(profile.repo()).unwrap();
    let archive = command
        .repository_results
        .entry_for_repository(&repo)
        .ok_or_else(|| refused("missing_compiler_archive"))?;
    let input = next_repository::verified_source(tx, command, &archive.request, profile)
        .await
        .map_err(refused)?;

    // The source snapshot has its own lease. Bind both the live command
    // and the injected epoch to the projection of the same issued archive.
    let epoch = command.current_source_snapshot_epoch();
    let lease = epoch
        .lease()
        .ok_or_else(|| refused("revoked_compiler_snapshot"))?;
    let request = RepositorySourceSnapshotRequest::from_canonical(&input, lease)
        .map_err(|_| refused("invalid_compiler_source"))?;
    let state = epoch
        .find(&request)
        .ok()
        .flatten()
        .ok_or_else(|| refused("missing_compiler_snapshot"))?;
    let injected = tx
        .compute(&RepositorySourceSnapshotEpochKey::new(
            archive.request.id.workspace.clone(),
        ))
        .await
        .map_err(|_| refused("compiler_snapshot_epoch"))?;
    if !injected
        .find(&request)
        .ok()
        .flatten()
        .is_some_and(|other| other.same_allocation(state) || other == state)
    {
        return Err(refused("changed_compiler_snapshot"));
    }

    // Label lookup still names the original archive. Only the writer's
    // declared sources are rebased to the snapshot display root.
    let route = HostRepositorySourceRoute::canonical(input);
    for name in LABELS {
        let label =
            CanonicalLabel::parse(&format!("@@{}//{PACKAGE}:{name}", profile.repo())).unwrap();
        let key = HostRepositoryLabelPathObservationKey::new_external(
            route.clone(),
            RepositoryLabelPathAddress::from_label(&label),
        )
        .map_err(|_| refused("invalid_compiler_label"))?;
        let Ok(SourcePreparationOutcome::Complete(Ok(observed))) = tx.compute(&key).await else {
            return Err(refused("unresolved_compiler_label"));
        };
        let value = observed
            .result()
            .as_ref()
            .as_ref()
            .map_err(|_| refused("missing_compiler_label"))?;
        if !label_matches(value, &marker, name)
            || !observed.observations().get(&marker).is_some_and(|result| {
                matches!(result.as_ref(), PathObservationResult::Lstat(PathOperationResult::Present(stat)) if stat.kind() == PathNodeKind::RegularFile)
                    && command.path_observations.get(&marker) == Some(result)
            })
        {
            return Err(refused("foreign_compiler_label"));
        }
        if !state
            .entry(&format!("{PACKAGE}/{name}"))
            .is_some_and(|entry| file(name, entry.node()))
        {
            return Err(refused("wrong_compiler_source_file"));
        }
    }
    Ok(state.clone())
}

#[test]
fn locked_compiler_inputs_require_original_archive_namespace_and_label() {
    use slug_workspace_v2::PathObservationInstanceId;
    let namespace =
        |id| PathObservationNamespace::Materialization(PathObservationInstanceId::new(id));
    let path = |name| NormalizedAbsolutePath::new(format!("/archive/{PACKAGE}/{name}")).unwrap();
    let marker =
        PathObservationDemand::new(namespace(3), path("BUILD"), PathObservationOperation::Lstat);
    let source = |id, name| HostRepositoryLabelPathValue::new(path(name), namespace(id)).unwrap();
    assert!(label_matches(&source(3, UNIX), &marker, UNIX));
    assert!(!label_matches(&source(4, UNIX), &marker, UNIX));
    assert!(!label_matches(&source(3, ARMEABI), &marker, UNIX));
}

#[test]
fn locked_compiler_inputs_pin_regular_link_source_size_and_digest() {
    use slug_workspace_v2::FileContentDigest;
    let sha: [u8; 32] =
        hex::decode("12b10598f9772e44844969c3be395b76a6849f5656e8c2d60ef8cc0477c1e76a")
            .unwrap()
            .try_into()
            .unwrap();
    let node = |hash, size| Node::File(FileContentDigest::new(hash, size).unwrap());
    assert!(file(ARMEABI, &node(sha, 3177)));
    assert!(!file(UNIX, &node(sha, 3177)));
    assert!(!file(ARMEABI, &node(sha, 3176)));
    assert!(!file(ARMEABI, &node([0; 32], 3177)));
    assert!(!file(UNIX, &Node::Link(ARMEABI.into())));
}
