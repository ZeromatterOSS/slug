//! Publish command context and each exact transcript in one DICE revision.
use std::sync::Arc;
use std::sync::Mutex;

use anyhow::Context;
use dice::DiceTransactionUpdater;
use slug_bzlmod_v2::RepositoryWorkspaceContext;
use slug_bzlmod_v2::RepositoryWorkspaceContextInput;
use slug_bzlmod_v2::RepositoryWorkspaceContextInputKey;
use slug_bzlmod_v2::RepositoryWorkspaceEpoch;
use slug_bzlmod_v2::RepositoryWorkspaceEpochKey;
use slug_bzlmod_v2::RepositoryWorkspaceError;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
use slug_bzlmod_v2::RepositoryWorkspaceTranscriptInput;
use slug_bzlmod_v2::RepositoryWorkspaceTranscriptInputKey;
use slug_workspace_v2::NormalizedAbsolutePath;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
use crate::runtime::repository_physical_root;

#[derive(Default)]
pub(super) struct NativeWorkspaceInputLedger {
    state: Mutex<StagedWorkspaceInputs>,
}

#[derive(Default)]
struct StagedWorkspaceInputs {
    known: SmallSet<RepositoryWorkspaceTranscriptInputKey>,
    committed_attempt: Option<RepositoryWorkspaceEpoch>,
    publications: Option<Box<WorkspaceStageInputs>>,
}

struct WorkspaceStageInputs {
    request_context: Arc<RepositoryWorkspaceContext>,
    slots: SmallMap<RepositoryWorkspaceTranscriptInputKey, RepositoryWorkspaceTranscriptInput>,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    _credit: repository_physical_root::ResourceCredit,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    slots_credit: Option<repository_physical_root::ResourceCredit>,
}

impl NativeWorkspaceInputLedger {
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn prepare_workspace_handoff(
        &self,
        epoch: &RepositoryWorkspaceEpoch,
        workspace: &NormalizedAbsolutePath,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
    ) -> Result<(Arc<RepositoryWorkspaceContext>, bool), RepositoryWorkspaceError> {
        let state = self.state.lock().expect("workspace input ledger poisoned");
        let context = match &state.publications {
            Some(publications) => {
                RepositoryWorkspaceContext::from_stage(epoch, &publications.request_context)
            }
            None => RepositoryWorkspaceContext::from_epoch(epoch, workspace),
        }?;
        let reservations_are_fresh = needs.workspace_reservations().values().all(|demand| {
            demand.find_in(epoch).is_ok_and(|slot| slot.is_none())
                && state.publications.as_ref().is_none_or(|publications| {
                    let key = RepositoryWorkspaceTranscriptInputKey::new(demand.key().clone());
                    !publications.slots.contains_key(&key)
                })
        });
        Ok((context, reservations_are_fresh))
    }

    /// Keep only the transcripts backed by this retiring writer's exact
    /// adopted roots. The actor still owns the roots and native history.
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn retain_workspace_stage(
        &self,
        origin: &Arc<RepositoryWorkspaceContext>,
        retired: &repository_physical_root::RetiredWorkspaceStage,
        results: &slug_bzlmod_v2::RepositoryMaterializationResultEpoch,
        max_publications: std::num::NonZeroUsize,
        bank: &Arc<repository_physical_root::RepositoryRootResources>,
    ) -> anyhow::Result<()> {
        let mut state = self.state.lock().expect("workspace input ledger poisoned");
        anyhow::ensure!(
            origin.workspace() == results.workspace() && origin.lease() == retired.lease(),
            "foreign workspace stage"
        );
        if state.publications.is_none() {
            let credit = bank
                .reserve(std::mem::size_of::<WorkspaceStageInputs>() + 4096, 0, 0)
                .map_err(|_| RepositoryWorkspaceError::RetentionLimit)?;
            state.publications = Some(Box::new(WorkspaceStageInputs {
                request_context: origin.clone(),
                slots: SmallMap::new(),
                _credit: credit,
                slots_credit: None,
            }));
        }
        let publications = state.publications.as_mut().expect("workspace stage index");
        anyhow::ensure!(
            publications
                .slots
                .len()
                .checked_add(retired.roots().len())
                .is_some_and(|count| count <= max_publications.get()),
            "workspace publication count exceeds policy"
        );
        for root in retired.roots() {
            let reservation = root.reservation();
            let entry = results
                .entry_for_repository(reservation.repository())
                .ok_or(RepositoryWorkspaceError::ForeignReservation)?;
            let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(realization) =
                &entry.request.kind
            else {
                return Err(RepositoryWorkspaceError::ForeignReservation.into());
            };
            anyhow::ensure!(
                realization.reservation() == reservation
                    && realization.final_state() == root.state(),
                "sealed workspace differs from its materialization"
            );
            let claim = root
                .source_claim()
                .ok_or(RepositoryWorkspaceError::ForeignReservation)?;
            let input =
                RepositoryWorkspaceTranscriptInput::published_workspace(realization, origin)?;
            let key = starlark_map::Hashed::new(RepositoryWorkspaceTranscriptInputKey::new(
                claim.key().clone(),
            ));
            anyhow::ensure!(
                !publications.slots.contains_key_hashed(key.as_ref()),
                "duplicate workspace publication"
            );
            let mut growth = None;
            publications
                .slots
                .try_insert_unique_hashed_bounded(key, input, |_, bytes| {
                    if bytes != 0 {
                        growth = Some(
                            bank.reserve(bytes, 0, 0)
                                .map_err(|_| RepositoryWorkspaceError::RetentionLimit)?,
                        );
                    }
                    Ok::<_, RepositoryWorkspaceError>(())
                })
                .map_err(|_| RepositoryWorkspaceError::RetentionLimit)?;
            if growth.is_some() {
                publications.slots_credit = growth;
            }
        }
        Ok(())
    }

    pub(super) fn retire_stage_inputs(&self) {
        self.state
            .lock()
            .expect("workspace input ledger poisoned")
            .publications = None;
    }

    pub(super) fn inject(
        &self,
        updater: &mut DiceTransactionUpdater,
        workspace: &NormalizedAbsolutePath,
        epoch: &RepositoryWorkspaceEpoch,
    ) -> anyhow::Result<()> {
        self.inject_inputs(updater, workspace, epoch, false)
    }

    pub(super) fn inject_attempt(
        &self,
        updater: &mut DiceTransactionUpdater,
        workspace: &NormalizedAbsolutePath,
        epoch: &RepositoryWorkspaceEpoch,
    ) -> anyhow::Result<()> {
        self.inject_inputs(updater, workspace, epoch, true)
    }

    fn inject_inputs(
        &self,
        updater: &mut DiceTransactionUpdater,
        workspace: &NormalizedAbsolutePath,
        epoch: &RepositoryWorkspaceEpoch,
        attempt: bool,
    ) -> anyhow::Result<()> {
        if epoch.workspace().is_some_and(|actual| actual != workspace) {
            return Err(RepositoryWorkspaceError::ForeignReservation.into());
        }
        let mut state = self.state.lock().expect("workspace input ledger poisoned");
        let StagedWorkspaceInputs {
            known,
            committed_attempt,
            publications,
        } = &mut *state;
        let committed = committed_attempt.as_ref().filter(|_| attempt);
        let publications = publications.as_deref().filter(|_| attempt);
        let stage_changed = committed.is_none_or(|prior| !same_context(prior, epoch));

        if stage_changed {
            let context = match if let Some(publications) = publications {
                RepositoryWorkspaceContext::from_stage(epoch, &publications.request_context)
            } else {
                RepositoryWorkspaceContext::from_epoch(epoch, workspace)
            } {
                Ok(context) => Ok(context),
                Err(RepositoryWorkspaceError::Revoked) => Err(RepositoryWorkspaceError::Revoked),
                Err(error) => return Err(error.into()),
            };
            RepositoryWorkspaceContextInputKey::new(workspace.clone())
                .stage(updater, RepositoryWorkspaceContextInput::Scoped(context))
                .context("injecting command-fresh repository workspace context")?;
        }
        let transcripts = epoch.transcripts().unwrap_or_default();
        let previous = committed.map(|prior| prior.transcripts().unwrap_or_default());
        if stage_changed || previous.is_none_or(|prior| !std::ptr::eq(prior, transcripts)) {
            let desired = index_transcripts(transcripts)?;
            let previous = previous.map(index_transcripts).transpose()?;
            // Keep keys from discarded updaters so full publication can clear
            // every slot the command could have written.
            known.extend(desired.keys().cloned());
            if let Some(publications) = publications {
                anyhow::ensure!(
                    desired
                        .keys()
                        .all(|key| !publications.slots.contains_key(key)),
                    "live workspace slot would replace a published workspace"
                );
                if stage_changed {
                    known.extend(publications.slots.keys().cloned());
                }
            }
            let changes = known.iter().filter_map(|key| {
                if let Some(publication) =
                    publications.and_then(|publications| publications.slots.get(key))
                {
                    return stage_changed.then(|| (key.clone(), Some(publication.clone())));
                }
                let transcript = desired.get(key).copied();
                if previous
                    .as_ref()
                    .is_some_and(|prior| prior.get(key).copied() == transcript)
                {
                    return None;
                }
                Some((
                    key.clone(),
                    transcript
                        .cloned()
                        .map(RepositoryWorkspaceTranscriptInput::current),
                ))
            });
            RepositoryWorkspaceTranscriptInputKey::stage_inputs(updater, changes)
                .context("injecting exact repository workspace transcripts")?;
        }
        updater
            .changed_to([(
                RepositoryWorkspaceEpochKey::new(workspace.clone()),
                epoch.clone(),
            )])
            .context("injecting command-fresh repository workspace epoch")
    }

    pub(super) fn confirm_attempt(&self, epoch: &RepositoryWorkspaceEpoch) {
        self.state
            .lock()
            .expect("workspace input ledger poisoned")
            .committed_attempt = Some(epoch.clone());
    }

    pub(super) fn forget_attempt(&self) {
        self.state
            .lock()
            .expect("workspace input ledger poisoned")
            .committed_attempt = None;
    }
}

fn same_context(a: &RepositoryWorkspaceEpoch, b: &RepositoryWorkspaceEpoch) -> bool {
    a.workspace() == b.workspace() && a.lease() == b.lease() && a.limits() == b.limits()
}

fn index_transcripts(
    transcripts: &[RepositoryWorkspaceTranscript],
) -> Result<
    SmallMap<RepositoryWorkspaceTranscriptInputKey, &RepositoryWorkspaceTranscript>,
    RepositoryWorkspaceError,
> {
    let mut by_key = SmallMap::with_capacity(transcripts.len());
    for transcript in transcripts {
        let key =
            RepositoryWorkspaceTranscriptInputKey::from_reservation(transcript.reservation())?;
        if by_key.insert(key, transcript).is_some() {
            return Err(RepositoryWorkspaceError::ForeignReservation);
        }
    }
    Ok(by_key)
}
