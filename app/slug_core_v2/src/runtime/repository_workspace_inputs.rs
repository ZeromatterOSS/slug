//! Publish command context and each exact transcript in one DICE revision.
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
use slug_bzlmod_v2::RepositoryWorkspaceTranscriptInputKey;
use slug_workspace_v2::NormalizedAbsolutePath;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

#[derive(Default)]
pub(super) struct NativeWorkspaceInputLedger {
    state: Mutex<StagedWorkspaceInputs>,
}

#[derive(Default)]
struct StagedWorkspaceInputs {
    known: SmallSet<RepositoryWorkspaceTranscriptInputKey>,
    committed_attempt: Option<RepositoryWorkspaceEpoch>,
}

impl NativeWorkspaceInputLedger {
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
        } = &mut *state;
        let committed = committed_attempt.as_ref().filter(|_| attempt);

        if committed.is_none_or(|prior| !same_context(prior, epoch)) {
            let context = match RepositoryWorkspaceContext::from_epoch(epoch, workspace) {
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
        if previous.is_none_or(|prior| !std::ptr::eq(prior, transcripts)) {
            let desired = index_transcripts(transcripts)?;
            let previous = previous.map(index_transcripts).transpose()?;
            // Keep keys from discarded updaters so full publication can clear
            // every slot the command could have written.
            known.extend(desired.keys().cloned());
            let changes = known.iter().filter_map(|key| {
                let transcript = desired.get(key).copied();
                if previous
                    .as_ref()
                    .is_some_and(|prior| prior.get(key).copied() == transcript)
                {
                    return None;
                }
                Some((key.clone(), transcript.cloned()))
            });
            RepositoryWorkspaceTranscriptInputKey::stage(updater, changes)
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
