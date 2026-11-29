//! Publish command context and each exact transcript in one DICE revision.
use std::path::Path;
use std::sync::Mutex;

use anyhow::Context;
use dice::DiceTransactionUpdater;
use slug_bzlmod_v2::RepositoryWorkspaceContext;
use slug_bzlmod_v2::RepositoryWorkspaceContextInput;
use slug_bzlmod_v2::RepositoryWorkspaceContextInputKey;
use slug_bzlmod_v2::RepositoryWorkspaceEpoch;
use slug_bzlmod_v2::RepositoryWorkspaceEpochKey;
use slug_bzlmod_v2::RepositoryWorkspaceError;
use slug_bzlmod_v2::RepositoryWorkspaceTranscriptInputKey;
use slug_workspace_v2::NormalizedAbsolutePath;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

#[derive(Default)]
pub(super) struct NativeWorkspaceInputLedger {
    staged: Mutex<SmallSet<RepositoryWorkspaceTranscriptInputKey>>,
}

impl NativeWorkspaceInputLedger {
    pub(super) fn inject(
        &self,
        updater: &mut DiceTransactionUpdater,
        workspace: &Path,
        epoch: &RepositoryWorkspaceEpoch,
    ) -> anyhow::Result<()> {
        let workspace = NormalizedAbsolutePath::new(workspace.to_path_buf())
            .context("normalizing repository workspace epoch")?;
        let context = match RepositoryWorkspaceContext::from_epoch(epoch, &workspace) {
            Ok(context) => Ok(context),
            Err(RepositoryWorkspaceError::Revoked) => Err(RepositoryWorkspaceError::Revoked),
            Err(error) => return Err(error.into()),
        };
        let mut desired = SmallMap::new();
        for transcript in epoch.transcripts().unwrap_or_default() {
            let key =
                RepositoryWorkspaceTranscriptInputKey::from_reservation(transcript.reservation())?;
            if desired.insert(key, transcript).is_some() {
                return Err(RepositoryWorkspaceError::ForeignReservation.into());
            }
        }

        // Keep keys from discarded updaters too, so acceptance and restoration
        // can revoke every slot this command could have published.
        let values = {
            let mut staged = self.staged.lock().expect("workspace input ledger poisoned");
            staged.extend(desired.keys().cloned());
            staged
                .iter()
                .map(|key| (key.clone(), desired.get(key).copied().cloned()))
                .collect::<Vec<_>>()
        };
        updater
            .changed_to(values)
            .context("injecting exact repository workspace transcripts")?;
        updater
            .changed_to([(
                RepositoryWorkspaceContextInputKey::new(workspace.clone()),
                RepositoryWorkspaceContextInput::Scoped(context),
            )])
            .context("injecting command-fresh repository workspace context")?;
        updater
            .changed_to([(RepositoryWorkspaceEpochKey::new(workspace), epoch.clone())])
            .context("injecting command-fresh repository workspace epoch")
    }
}
