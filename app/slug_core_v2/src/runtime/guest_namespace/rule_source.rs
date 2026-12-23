//! A rule reads its own immutable archive through a fresh source snapshot.
//! Bind that request, its observed leaves and the writer's declaration.
use slug_bzlmod_v2::HostRepositoryLabelPathValue;
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::RepositorySourceSnapshotEpoch;
use slug_bzlmod_v2::RepositorySourceSnapshotRequest;
use slug_bzlmod_v2::RepositorySourceSnapshotState;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;

use super::*;

pub(super) enum Rule {
    Cc,
    // The module must remain unread until the Apple registration stage.
    Apple(PathObservationDemand),
    // The generated capabilities module is distinct from the three inputs.
    Kotlin(PathObservationDemand),
}

impl Rule {
    fn input(&self) -> (Profile, &'static [&'static str]) {
        match self {
            Self::Cc => (Profile::RulesCc, &[locked_query::CC_TEMPLATE]),
            Self::Apple(_) => (Profile::Apple, &[locked_query::APPLE_SOURCE]),
            Self::Kotlin(_) => (Profile::RulesKotlin, &locked_query::KOTLIN_TEMPLATES),
        }
    }
}

pub(super) struct Approved {
    request: Arc<RepositorySourceSnapshotRequest>,
    paths: &'static [&'static str],
}

fn fresh<'a>(
    epoch: &RepositorySourceSnapshotEpoch,
    need: &'a SourcePreparationNeeds,
) -> Option<&'a Arc<RepositorySourceSnapshotRequest>> {
    let request = need.source_snapshots().values().next()?;
    (*need == SourcePreparationNeeds::source_snapshot(request.clone())
        && matches!(epoch.find(request), Ok(None)))
    .then_some(request)
}

pub(super) async fn admit(
    rule: &Rule,
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<Approved, NativeDemandSessionError> {
    let (profile, paths) = rule.input();
    let epoch = command.current_source_snapshot_epoch();
    let request = fresh(&epoch, need)
        .filter(|request| request.repository().as_str() == profile.repo())
        .ok_or_else(|| refused("unexpected_rule_snapshot"))?;
    let entry = command
        .repository_results
        .entry_for_repository(request.repository())
        .ok_or_else(|| refused("missing_rule_archive"))?;
    if command.issued_requests.get(&entry.request.id) != Some(&entry.request)
        || !matches!(
            &entry.result,
            RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
                path_policy: RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive,
                ..
            })
        )
    {
        return Err(refused("unissued_rule_archive"));
    }
    let input = next_repository::verified_source(tx, command, &entry.request, profile)
        .await
        .map_err(refused)?;
    // A snapshot uses the source epoch's request lease, even when a
    // workspace writer's stage lease has changed.
    let lease = epoch
        .lease()
        .ok_or_else(|| refused("revoked_rule_snapshot"))?;
    let expected = RepositorySourceSnapshotRequest::from_canonical(&input, lease)
        .map_err(|_| refused("invalid_rule_source"))?;
    if request.as_ref() != &expected {
        return Err(refused("foreign_rule_snapshot"));
    }
    Ok(Approved {
        request: request.clone(),
        paths,
    })
}

pub(super) struct Issued {
    state: RepositorySourceSnapshotState,
    leaves: Leaves,
}

enum Leaves {
    Single(PathObservationDemand),
    Kotlin(Box<[PathObservationDemand; 3]>),
}

impl Approved {
    pub(super) fn issue(
        self,
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<Issued, NativeDemandSessionError> {
        if fresh(&command.current_source_snapshot_epoch(), need) != Some(&self.request) {
            return Err(refused("unexpected_rule_snapshot_progress"));
        }
        let scope = command.extension_discovery_scope()?.clone();
        let progress = scope
            .with_source_preview(&self.request, self.paths, || {
                command.progress_admitted_needs(need, false)
            })
            .ok_or_else(|| refused("invalid_rule_preview"))??;
        if progress != NativeDemandProgress::Workspaces {
            return Err(refused("unexpected_rule_snapshot_progress"));
        }
        let epoch = command.current_source_snapshot_epoch();
        let state = epoch
            .find(&self.request)
            .ok()
            .flatten()
            .ok_or_else(|| refused("missing_rule_snapshot"))?;
        let slot = state.reservation();
        let fresh_leaf = |path: &str| {
            let leaf = PathObservationDemand::new(
                PathObservationNamespace::Materialization(slot.instance()),
                NormalizedAbsolutePath::new(slot.display_root().as_path().join(path))
                    .map_err(|_| refused("invalid_rule_leaf_path"))?,
                PathObservationOperation::FileBytes,
            );
            if command.path_observations.get(&leaf).is_some() {
                return Err(refused("reused_rule_leaf"));
            }
            Ok(leaf)
        };
        let leaves = match self.paths {
            [path] => Leaves::Single(fresh_leaf(path)?),
            [build, artifacts, capabilities] => Leaves::Kotlin(Box::new([
                fresh_leaf(build)?,
                fresh_leaf(artifacts)?,
                fresh_leaf(capabilities)?,
            ])),
            _ => return Err(refused("unexpected_rule_sources")),
        };
        Ok(Issued {
            state: state.clone(),
            leaves,
        })
    }
}

impl Issued {
    pub(super) fn verify(
        &self,
        rule: &Rule,
        command: &NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<(), NativeDemandSessionError> {
        let epoch = command.current_source_snapshot_epoch();
        if self.state.reservation().request().repository().as_str() != rule.input().0.repo()
            || epoch
                .find(self.state.reservation().request())
                .ok()
                .flatten()
                != Some(&self.state)
            || need
                .workspace_operations()
                .values()
                .any(|op| op.declared_sources() != std::slice::from_ref(&self.state))
        {
            return Err(refused("changed_rule_snapshot"));
        }
        // verify_batch independently binds the declared file digest and the
        // operation to the same reviewed input.
        let read = |leaf: &PathObservationDemand| match command
            .path_observations
            .get(leaf)
            .map(Arc::as_ref)
        {
            Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) => {
                Ok(bytes.as_ref())
            }
            _ => Err(refused("missing_rule_leaf_read")),
        };
        match (rule, &self.leaves) {
            (Rule::Cc, Leaves::Single(leaf)) => locked_query::verify_cc_source(read(leaf)?),
            (Rule::Apple(_), Leaves::Single(leaf)) => locked_query::verify_apple_build(read(leaf)?),
            (Rule::Kotlin(_), Leaves::Kotlin(leaves)) => {
                // The writer checks the complete unmixed offer and exact
                // transcript. Only a realization can require all three reads.
                let next = match need.workspace_operations().values().next() {
                    Some(op)
                        if need.workspace_operations().len() == 1
                            && need.repository_materializations().is_empty() =>
                    {
                        let request = op.request();
                        let RepositoryWorkspaceOperation::Template {
                            source,
                            mode: 0o644,
                            ..
                        } = request.operation()
                        else {
                            return Err(refused("expected_kotlin_template"));
                        };
                        Some((request.index(), source))
                    }
                    None if need.repository_materializations().len() == 1 => None,
                    _ => return Err(refused("unexpected_kotlin_source_step")),
                };
                for index in kotlin_reads(leaves, next)? {
                    locked_query::verify_kotlin_source(index, read(&leaves[index])?)
                        .map_err(refused)?;
                }
                Ok(())
            }
            _ => Err("changed_rule_leaves"),
        }
        .map_err(refused)
    }
}

// compiler.bzl:18–41. WORKSPACE is already record zero at the file
// barrier. Each following Template reads its own label from this snapshot.
fn kotlin_reads(
    leaves: &[PathObservationDemand; 3],
    next: Option<(usize, &HostRepositoryLabelPathValue)>,
) -> Result<std::ops::Range<usize>, NativeDemandSessionError> {
    let Some((record, source)) = next else {
        return Ok(0..leaves.len());
    };
    if !(1..=leaves.len()).contains(&record)
        || source.namespace() != leaves[record - 1].namespace()
        || source.path() != leaves[record - 1].path()
    {
        return Err(refused("wrong_kotlin_template_leaf"));
    }
    Ok(record - 1..record)
}

#[test]
fn locked_kotlin_snapshot_binds_each_template_after_workspace_and_rechecks_all_at_seal() {
    use slug_workspace_v2::PathObservationInstanceId;

    let namespace =
        |id| PathObservationNamespace::Materialization(PathObservationInstanceId::new(id));
    let leaves = locked_query::KOTLIN_TEMPLATES.map(|path| {
        PathObservationDemand::new(
            namespace(7),
            NormalizedAbsolutePath::new(std::path::Path::new("/snapshot").join(path)).unwrap(),
            PathObservationOperation::FileBytes,
        )
    });
    for (index, leaf) in leaves.iter().enumerate() {
        let source = HostRepositoryLabelPathValue::new(leaf.path().clone(), namespace(7)).unwrap();
        let record = index + 1;
        assert_eq!(
            kotlin_reads(&leaves, Some((record, &source))).unwrap(),
            index..record
        );
        for wrong in [0, 4, usize::MAX, record % 3 + 1] {
            assert!(kotlin_reads(&leaves, Some((wrong, &source))).is_err());
        }
        let stale = HostRepositoryLabelPathValue::new(leaf.path().clone(), namespace(8)).unwrap();
        assert!(kotlin_reads(&leaves, Some((record, &stale))).is_err());
    }
    assert_eq!(kotlin_reads(&leaves, None).unwrap(), 0..3);
}

#[test]
fn locked_cc_snapshot_requires_a_single_fresh_request_in_the_live_epoch() {
    use slug_workspace_v2::NeedPathObservations;
    let directory = tempfile::tempdir().unwrap();
    let request = crate::runtime::dice::workspace_source_request_for_test(directory.path(), 7);
    let workspace = request.workspace().clone();
    let need = SourcePreparationNeeds::source_snapshot(request.clone());
    let epoch = RepositorySourceSnapshotEpoch::fresh(workspace.clone(), 7).unwrap();
    assert_eq!(fresh(&epoch, &need), Some(&request));
    let stale = RepositorySourceSnapshotEpoch::fresh(workspace.clone(), 8).unwrap();
    assert!(fresh(&stale, &need).is_none());
    assert!(fresh(&RepositorySourceSnapshotEpoch::revoked(), &need).is_none());
    let mixed = need
        .try_union(&SourcePreparationNeeds::path(
            NeedPathObservations::singleton(PathObservationDemand::new(
                PathObservationNamespace::Host,
                workspace,
                PathObservationOperation::FileBytes,
            )),
        ))
        .unwrap();
    assert!(fresh(&epoch, &mixed).is_none());
}
