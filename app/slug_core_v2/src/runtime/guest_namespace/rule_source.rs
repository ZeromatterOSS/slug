//! A rule reads its own immutable archive through a fresh source snapshot.
//! Bind that request, the first observed bytes and the writer's declaration.
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::RepositorySourceSnapshotEpoch;
use slug_bzlmod_v2::RepositorySourceSnapshotRequest;
use slug_bzlmod_v2::RepositorySourceSnapshotState;

use super::*;

pub(super) enum Rule {
    Cc,
    // The module must remain unread until the Apple registration stage.
    Apple(PathObservationDemand),
}

impl Rule {
    fn input(&self) -> (Profile, &'static str) {
        match self {
            Self::Cc => (Profile::RulesCc, locked_query::CC_TEMPLATE),
            Self::Apple(_) => (Profile::Apple, locked_query::APPLE_SOURCE),
        }
    }
}

pub(super) struct Approved {
    request: Arc<RepositorySourceSnapshotRequest>,
    path: &'static str,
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
    let (profile, path) = rule.input();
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
        path,
    })
}

pub(super) struct Issued {
    state: RepositorySourceSnapshotState,
    leaf: PathObservationDemand,
}

impl Approved {
    pub(super) fn issue(
        self,
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<Issued, NativeDemandSessionError> {
        if fresh(&command.current_source_snapshot_epoch(), need) != Some(&self.request)
            || command.progress_admitted_needs(need, false)? != NativeDemandProgress::Workspaces
        {
            return Err(refused("unexpected_rule_snapshot_progress"));
        }
        let epoch = command.current_source_snapshot_epoch();
        let state = epoch
            .find(&self.request)
            .ok()
            .flatten()
            .ok_or_else(|| refused("missing_rule_snapshot"))?;
        let slot = state.reservation();
        let leaf = PathObservationDemand::new(
            PathObservationNamespace::Materialization(slot.instance()),
            NormalizedAbsolutePath::new(slot.display_root().as_path().join(self.path))
                .map_err(|_| refused("invalid_rule_leaf_path"))?,
            PathObservationOperation::FileBytes,
        );
        if command.path_observations.get(&leaf).is_some() {
            return Err(refused("reused_rule_leaf"));
        }
        Ok(Issued {
            state: state.clone(),
            leaf,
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
        let Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) =
            command.path_observations.get(&self.leaf).map(Arc::as_ref)
        else {
            return Err(refused("missing_rule_leaf_read"));
        };
        match rule {
            Rule::Cc => locked_query::verify_cc_source(bytes),
            Rule::Apple(_) => locked_query::verify_apple_build(bytes),
        }
        .map_err(refused)
    }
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
