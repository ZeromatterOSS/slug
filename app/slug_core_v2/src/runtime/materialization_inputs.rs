//! Active materialization slots staged by the command's workset publisher.
use std::sync::Mutex;

use anyhow::ensure;
use dice::DiceTransactionUpdater;
use slug_bzlmod_v2::RepositoryMaterializationResultEpoch;
use slug_identity_v2::CanonicalRepoName;
use slug_workspace_v2::NormalizedAbsolutePath;
use starlark_map::small_set::SmallSet;

pub(super) struct NativeMaterializationInputLedger {
    staged: Mutex<SmallSet<CanonicalRepoName>>,
}

impl NativeMaterializationInputLedger {
    pub(super) fn new(prior: &RepositoryMaterializationResultEpoch) -> Self {
        Self {
            staged: Mutex::new(prior.active_repositories().cloned().collect()),
        }
    }

    pub(super) fn inject(
        &self,
        updater: &mut DiceTransactionUpdater,
        workspace: &NormalizedAbsolutePath,
        desired: &RepositoryMaterializationResultEpoch,
    ) -> anyhow::Result<()> {
        ensure!(
            desired.workspace() == workspace,
            "foreign materialization workset"
        );
        // Claim slots even when a prepared updater is discarded. Acceptance
        // and restoration stage the exact desired workset and clear the rest.
        let mut staged = self
            .staged
            .lock()
            .expect("materialization input ledger poisoned");
        desired.inject_active_inputs(updater, &mut staged)
    }
}
