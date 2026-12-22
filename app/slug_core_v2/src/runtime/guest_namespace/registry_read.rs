//! One command's verified archive and the file reads requested by Cquery
//! itself. This witness neither adds DICE roots nor asks for any observations.
use std::sync::Arc;

use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive;
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_workspace_v2::NeedPathObservations;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation::FileBytes;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;

use super::NativeDemandCommand;
use super::NativeDemandSessionError;

fn refused(reason: &'static str) -> NativeDemandSessionError {
    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
        ordinal: 2,
        stage: "locked_registry_read",
        reason: reason.into(),
    }
}

pub(super) struct Issued {
    request: Arc<RepositoryMaterializationRequest>,
    source: Arc<str>,
    reads: Reads,
}

impl Issued {
    pub(super) fn new(
        command: &NativeDemandCommand<'_>,
        request: &Arc<RepositoryMaterializationRequest>,
    ) -> Result<Self, NativeDemandSessionError> {
        let entry = command
            .repository_results
            .entry_for_repository(&request.id.canonical_repo)
            .ok_or_else(|| refused("missing_generation"))?;
        let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
            source_identity,
            generation_root,
            observation_instance,
            path_policy: VerifiedSelectedRegistryArchive,
        }) = &entry.result
        else {
            return Err(refused("unverified_archive"));
        };
        if !matches!(request.kind, RepositoryMaterializationKind::Immutable)
            || request.id.workspace != *command.runtime.repository_materializer.workspace()
            || command.issued_requests.get(&request.id) != Some(request)
            || entry.request != *request
        {
            return Err(refused("foreign_request"));
        }
        let limit = command
            .installed_workspace_publication_limit()
            .map_or(128, |n| n.get());
        let current = command
            .repository_results
            .borrowed_instance_for_namespace(&request.id.workspace, *observation_instance, limit)
            .ok()
            .flatten()
            .ok_or_else(|| refused("ambiguous_generation"))?;
        let root = NormalizedAbsolutePath::new(generation_root.clone())
            .map_err(|_| refused("invalid_root"))?;
        if current.request() != request.as_ref()
            || root.as_path().as_os_str() != generation_root.as_os_str()
        {
            return Err(refused("foreign_generation"));
        }
        Ok(Self {
            request: request.clone(),
            source: source_identity.clone(),
            reads: Reads {
                root,
                namespace: PathObservationNamespace::Materialization(*observation_instance),
                candidates: Vec::new(),
            },
        })
    }

    pub(super) fn observe(
        &mut self,
        command: &NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<(), NativeDemandSessionError> {
        let paths = need
            .only_path_observations()
            .ok_or_else(|| refused("mixed_frontier"))?;
        self.reads.record(paths, &command.path_observations)
    }

    pub(super) fn verify(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<(), NativeDemandSessionError> {
        let current = Self::new(command, &self.request)?;
        if current.source != self.source
            || current.reads.namespace != self.reads.namespace
            || current.reads.root != self.reads.root
        {
            return Err(refused("changed_generation"));
        }
        if !self.reads.present(&command.path_observations) {
            return Err(refused("missing_configured_archive_read"));
        }
        Ok(())
    }
}

struct Reads {
    root: NormalizedAbsolutePath,
    namespace: PathObservationNamespace,
    candidates: Vec<PathObservationDemand>,
}

impl Reads {
    fn record(
        &mut self,
        paths: &NeedPathObservations,
        before: &PathObservationEpoch,
    ) -> Result<(), NativeDemandSessionError> {
        if self.present(before) {
            return Ok(());
        }
        // anchored_file_reads::extend may fulfill an explicit file read in
        // the first metadata turn. Only the same logical leaf can witness it.
        let intent = paths
            .file_read()
            .filter(|read| {
                read.terminal_operation() == Some(FileBytes)
                    && read.namespace() == self.namespace
                    && !read.requires_general_workspace()
                    && read.anchor().is_some_and(|anchor| {
                        anchor.root() == &self.root && anchor.source_anchors().is_empty()
                    })
                    && paths.demands().binary_search(read.first_missing()).is_ok()
                    && before.get(read.first_missing()).is_none()
            })
            .map(|read| {
                PathObservationDemand::new(self.namespace, read.logical_path().clone(), FileBytes)
            });
        for demand in paths.demands().iter().chain(intent.iter()) {
            if demand.namespace() != self.namespace || demand.operation() != FileBytes {
                continue;
            }
            let path = demand.path().as_path();
            if path == self.root.as_path() || !path.starts_with(self.root.as_path()) {
                return Err(refused("foreign_archive_path"));
            }
            if before.get(demand).is_none() && !self.candidates.contains(demand) {
                if self.candidates.len() == 32 || path.as_os_str().len() > 4096 {
                    return Err(refused("archive_read_limit"));
                }
                self.candidates.push(demand.clone());
            }
        }
        Ok(())
    }

    fn present(&self, epoch: &PathObservationEpoch) -> bool {
        self.candidates.iter().any(|demand| {
            matches!(
                epoch.get(demand).map(Arc::as_ref),
                Some(PathObservationResult::FileBytes(
                    PathOperationResult::Present(_)
                ))
            )
        })
    }
}

#[test]
fn locked_registry_read_requires_fresh_exact_bytes_in_the_issued_namespace() {
    use slug_workspace_v2::PathObservationInstanceId;

    let namespace = PathObservationNamespace::Materialization(PathObservationInstanceId::new(7));
    let demand = |ns, path: &str| {
        PathObservationDemand::new(ns, NormalizedAbsolutePath::new(path).unwrap(), FileBytes)
    };
    let leaf = demand(namespace, "/repo/cpu/BUILD.bazel");
    let result = |d| {
        PathObservationEpoch::new([(
            d,
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                &b"build"[..],
            ))),
        )])
        .unwrap()
    };
    let mut reads = Reads {
        root: NormalizedAbsolutePath::new("/repo").unwrap(),
        namespace,
        candidates: Vec::new(),
    };
    let paths = NeedPathObservations::singleton(leaf.clone());
    let present = result(leaf.clone());
    reads.record(&paths, &present).unwrap();
    assert!(!reads.present(&present));
    let outside = NeedPathObservations::singleton(demand(namespace, "/repo2/cpu/BUILD.bazel"));
    assert!(
        reads
            .record(&outside, &PathObservationEpoch::empty())
            .is_err()
    );
    reads
        .record(&paths, &PathObservationEpoch::empty())
        .unwrap();
    assert!(reads.present(&present));
    assert!(!reads.present(&result(demand(namespace, "/repo/os/BUILD.bazel"))));
    assert!(!reads.present(&result(demand(
        PathObservationNamespace::Materialization(PathObservationInstanceId::new(8)),
        "/repo/cpu/BUILD.bazel"
    ))));
    assert!(
        !reads.present(
            &PathObservationEpoch::new([(
                leaf,
                PathObservationResult::FileBytes(PathOperationResult::Missing)
            )])
            .unwrap()
        )
    );
}

#[test]
fn locked_registry_read_distinguishes_file_continuation_from_metadata() {
    use slug_workspace_v2::AnchoredResolvedPathObservationKey;
    use slug_workspace_v2::MaterializationPathAnchor;
    use slug_workspace_v2::PathObservationInstanceId;
    use slug_workspace_v2::PathObservationOperation::Lstat;

    let namespace = PathObservationNamespace::Materialization(PathObservationInstanceId::new(1));
    let root = NormalizedAbsolutePath::new("/repo").unwrap();
    let anchor = MaterializationPathAnchor::new(namespace, root.clone()).unwrap();
    let key = AnchoredResolvedPathObservationKey::new(anchor, "/repo/BUILD").unwrap();
    let missing =
        NeedPathObservations::singleton(PathObservationDemand::new(namespace, root.clone(), Lstat));
    let mut reads = Reads {
        root,
        namespace,
        candidates: Vec::new(),
    };
    let epoch = PathObservationEpoch::empty();
    reads
        .record(&key.prepare_metadata_read(missing.clone()), &epoch)
        .unwrap();
    assert!(reads.candidates.is_empty());
    reads
        .record(&key.prepare_file_read(missing), &epoch)
        .unwrap();
    assert_eq!(
        reads.candidates,
        [PathObservationDemand::new(
            namespace,
            NormalizedAbsolutePath::new("/repo/BUILD").unwrap(),
            FileBytes
        )]
    );
}
