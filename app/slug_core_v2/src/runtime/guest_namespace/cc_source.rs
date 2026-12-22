//! The configured root must request its own immutable rules_cc view, then
//! read the template from that view before the workspace can write BUILD.
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::RepositorySourceSnapshotEpoch;
use slug_bzlmod_v2::RepositorySourceSnapshotRequest;
use slug_bzlmod_v2::RepositorySourceSnapshotState;

use super::*;

pub(super) struct Approved(Arc<RepositorySourceSnapshotRequest>);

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
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
) -> Result<Approved, NativeDemandSessionError> {
    let epoch = command.current_source_snapshot_epoch();
    let request = fresh(&epoch, need)
        .filter(|request| request.repository().as_str() == Profile::RulesCc.repo())
        .ok_or_else(|| refused("unexpected_cc_snapshot"))?;
    let entry = command
        .repository_results
        .entry_for_repository(request.repository())
        .ok_or_else(|| refused("missing_cc_archive"))?;
    if command.issued_requests.get(&entry.request.id) != Some(&entry.request)
        || !matches!(
            &entry.result,
            RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
                path_policy: RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive,
                ..
            })
        )
    {
        return Err(refused("unissued_cc_archive"));
    }
    let input = next_repository::verified_source(tx, command, &entry.request, Profile::RulesCc)
        .await
        .map_err(refused)?;
    // A snapshot uses the source epoch's request lease, even when a
    // workspace writer's stage lease has changed.
    let lease = epoch
        .lease()
        .ok_or_else(|| refused("revoked_cc_snapshot"))?;
    let expected = RepositorySourceSnapshotRequest::from_canonical(&input, lease)
        .map_err(|_| refused("invalid_cc_source"))?;
    if request.as_ref() != &expected {
        return Err(refused("foreign_cc_snapshot"));
    }
    Ok(Approved(request.clone()))
}

pub(super) struct Issued {
    state: RepositorySourceSnapshotState,
    template: PathObservationDemand,
}

impl Approved {
    pub(super) fn issue(
        self,
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<Issued, NativeDemandSessionError> {
        if fresh(&command.current_source_snapshot_epoch(), need) != Some(&self.0)
            || command.progress_admitted_needs(need, false)? != NativeDemandProgress::Workspaces
        {
            return Err(refused("unexpected_cc_snapshot_progress"));
        }
        let epoch = command.current_source_snapshot_epoch();
        let state = epoch
            .find(&self.0)
            .ok()
            .flatten()
            .ok_or_else(|| refused("missing_cc_snapshot"))?;
        let slot = state.reservation();
        let template = PathObservationDemand::new(
            PathObservationNamespace::Materialization(slot.instance()),
            NormalizedAbsolutePath::new(
                slot.display_root()
                    .as_path()
                    .join(locked_query::CC_TEMPLATE),
            )
            .map_err(|_| refused("invalid_cc_template_path"))?,
            PathObservationOperation::FileBytes,
        );
        if command.path_observations.get(&template).is_some() {
            return Err(refused("reused_cc_template"));
        }
        Ok(Issued {
            state: state.clone(),
            template,
        })
    }
}

impl Issued {
    pub(super) fn verify(
        &self,
        command: &NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<(), NativeDemandSessionError> {
        let epoch = command.current_source_snapshot_epoch();
        if epoch
            .find(self.state.reservation().request())
            .ok()
            .flatten()
            != Some(&self.state)
            || need
                .workspace_operations()
                .values()
                .any(|op| op.declared_sources() != std::slice::from_ref(&self.state))
        {
            return Err(refused("changed_cc_snapshot"));
        }
        // verify_batch independently binds the declared file digest and the
        // operation's source bytes to the same reviewed template.
        let Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) = command
            .path_observations
            .get(&self.template)
            .map(Arc::as_ref)
        else {
            return Err(refused("missing_cc_template_read"));
        };
        locked_query::verify_cc_source(bytes).map_err(refused)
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
