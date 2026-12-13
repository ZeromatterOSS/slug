use crate::HostSelectedExtensionOwner;
use crate::RepoRuleId;
use crate::RepositoryWorkspaceBody;
use crate::RepositoryWorkspaceEntry;
use crate::RepositoryWorkspaceReservation;
use crate::RepositoryWorkspaceRetentionLimits;
use crate::RepositoryWorkspaceTranscript;

use super::*;

#[test]
fn authored_file_coordinate_requires_current_direct_observed_bytes() {
    let bytes = b"VALUE = 1\n";
    let repository = CanonicalRepoName::new("owner+repo").unwrap();
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let root = NormalizedAbsolutePath::new("/generation").unwrap();
    let instance = PathObservationInstanceId::new(11);
    let spec = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@//:repository.bzl").unwrap(),
            rule_name: "generate".into(),
        },
        attributes: Arc::new(SmallMap::new()),
    };
    let reservation = Arc::new(
        RepositoryWorkspaceReservation::new(
            workspace.dupe(),
            Arc::new(HostSelectedExtensionOwner::testing("owner")),
            repository.clone(),
            0,
            Arc::new(spec.clone()),
            root.dupe(),
            instance,
            7,
            RepositoryWorkspaceRetentionLimits::new(2, 1 << 20, 1 << 20).unwrap(),
        )
        .unwrap(),
    );
    let transcript = RepositoryWorkspaceTranscript::new(reservation, 0o755).unwrap();
    let body = RepositoryWorkspaceBody::from_arc(Arc::from(bytes.as_slice()));
    let operation = transcript
        .request(RepositoryWorkspaceOperation::File {
            path: "symbols.bzl".into(),
            body: body.clone(),
            mode: 0o644,
        })
        .unwrap();
    let mut entries = transcript.initial().entries().to_vec();
    entries.push(
        RepositoryWorkspaceEntry::new(
            "symbols.bzl".into(), 0o644, RepositoryWorkspaceNode::File(body),
        )
        .unwrap(),
    );
    let realization = transcript
        .complete(
            operation, RepositoryWorkspaceResult::Unit, RepositoryWorkspaceMode::Archive, entries,
        )
        .unwrap()
        .realize(1)
        .unwrap();
    let request = RepositoryMaterializationRequest {
        id: RepositoryMaterializationRequestId {
            workspace,
            canonical_repo: repository.clone(),
        },
        repo_spec: spec.clone(),
        kind: RepositoryMaterializationKind::GeneralWorkspace(realization.clone()),
    };
    let anchor = realization.final_state().resolution_anchor().unwrap();
    let materialization = RepositoryMaterialization::Immutable {
        canonical_repo: repository.clone(),
        repo_spec: spec,
        source_identity: realization.source_identity().dupe(),
        generation_root: root.as_path().to_owned(),
        observation_instance: instance,
        path_policy: RepositoryMaterializationPathPolicy::GenerationRoot,
        anchor: Some(anchor.dupe()),
    };
    let relative: Arc<PathBuf> = Arc::new("symbols.bzl".into());
    let path = root.as_path().join(relative.as_path());
    let resolve = |anchor, link| {
        slug_workspace_v2::AnchoredResolvedPathKey::new(anchor, &path)
            .unwrap()
            .resolve_sync::<()>(|demand| {
                if demand.operation() == PathObservationOperation::ReadLink {
                    return Ok(PathObservationResult::ReadLink(PathOperationResult::Present(
                        Arc::new("other.bzl".into()),
                    )));
                }
                assert_eq!(demand.operation(), PathObservationOperation::Lstat);
                let (kind, mode) = if demand.path() == &root {
                    (PathNodeKind::Directory, 0o755)
                } else if link && demand.path().as_path() == path.as_path() {
                    (PathNodeKind::Symlink, 0o777)
                } else {
                    (PathNodeKind::RegularFile, 0o644)
                };
                Ok(PathObservationResult::Lstat(PathOperationResult::Present(
                    PathLstat::new(kind, bytes.len() as i64, 0, 0, 1, mode),
                )))
            })
            .unwrap()
            .unwrap()
    };
    let direct = resolve(anchor.dupe(), false);
    let witness = verify(&request, &materialization, &direct, &relative, bytes).unwrap();
    assert_eq!(witness.repository(), &repository);
    assert_eq!(witness.relative_path(), &relative);
    assert!(verify(&request, &materialization, &direct, &relative, b"VALUE = 2\n").is_none());

    let foreign = resolve(
        MaterializationPathAnchor::new(
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(12)),
            root.dupe(),
        )
        .unwrap(),
        false,
    );
    let symlink = resolve(anchor, true);
    assert!(!symlink.symlinks().is_empty());
    for path in [foreign, symlink] {
        assert!(verify(&request, &materialization, &path, &relative, bytes).is_none());
    }
}
