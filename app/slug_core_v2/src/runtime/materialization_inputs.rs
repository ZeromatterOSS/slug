//! Active materialization slots staged by the command's workset publisher.
use std::sync::Mutex;

use anyhow::ensure;
use dice::DiceTransactionUpdater;
use slug_bzlmod_v2::RepositoryMaterializationResultEpoch;
use slug_identity_v2::CanonicalRepoName;
use slug_workspace_v2::NormalizedAbsolutePath;
use starlark_map::small_set::SmallSet;

pub(super) struct NativeMaterializationInputLedger {
    state: Mutex<StagedMaterializationInputs>,
}

struct StagedMaterializationInputs {
    known: SmallSet<CanonicalRepoName>,
    committed_attempt: Option<RepositoryMaterializationResultEpoch>,
}

pub(super) enum MaterializationInputUpdate {
    Attempt,
    Full,
}

impl NativeMaterializationInputLedger {
    pub(super) fn new(prior: &RepositoryMaterializationResultEpoch) -> Self {
        Self {
            state: Mutex::new(StagedMaterializationInputs {
                known: prior.active_repositories().cloned().collect(),
                committed_attempt: None,
            }),
        }
    }

    pub(super) fn inject(
        &self,
        updater: &mut DiceTransactionUpdater,
        workspace: &NormalizedAbsolutePath,
        desired: &RepositoryMaterializationResultEpoch,
        update: MaterializationInputUpdate,
    ) -> anyhow::Result<()> {
        ensure!(
            desired.workspace() == workspace,
            "foreign materialization workset"
        );
        // Claim slots even when a prepared updater is discarded. Acceptance
        // and restoration stage the exact desired workset and clear the rest.
        let mut state = self
            .state
            .lock()
            .expect("materialization input ledger poisoned");
        let StagedMaterializationInputs {
            known,
            committed_attempt,
        } = &mut *state;
        match (update, committed_attempt.as_ref()) {
            (MaterializationInputUpdate::Attempt, Some(committed)) => {
                desired.inject_active_input_delta(updater, known, committed)
            }
            _ => desired.inject_active_inputs(updater, known),
        }
    }

    pub(super) fn confirm_attempt(&self, desired: &RepositoryMaterializationResultEpoch) {
        self.state
            .lock()
            .expect("materialization input ledger poisoned")
            .committed_attempt = Some(desired.clone());
    }

    pub(super) fn forget_attempt(&self) {
        self.state
            .lock()
            .expect("materialization input ledger poisoned")
            .committed_attempt = None;
    }
}
