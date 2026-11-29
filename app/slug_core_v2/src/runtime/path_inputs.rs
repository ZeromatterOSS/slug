//! Command-scoped staging and recovery for exact raw path inputs.
use std::sync::Mutex;

use dice::DiceTransactionUpdater;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use starlark_map::small_set::SmallSet;

pub(super) struct NativePathInputLedger {
    state: Mutex<StagedPathInputs>,
}

struct StagedPathInputs {
    known: SmallSet<PathObservationDemand>,
    committed_attempt: Option<PathObservationEpoch>,
}

impl StagedPathInputs {
    fn inject_full(
        &mut self,
        updater: &mut DiceTransactionUpdater,
        desired: &PathObservationEpoch,
    ) -> anyhow::Result<()> {
        // Known includes abandoned staging so recovery can revoke every
        // possible provisional input. No lock survives past staging.
        self.known.extend(desired.observations().keys().cloned());
        slug_workspace_v2::inject_path_observation_inputs(
            updater,
            desired,
            self.known.iter().cloned(),
        )?;
        Ok(())
    }
}

impl NativePathInputLedger {
    pub(super) fn new(prior: &PathObservationEpoch) -> Self {
        Self {
            state: Mutex::new(StagedPathInputs {
                known: prior.observations().keys().cloned().collect(),
                committed_attempt: None,
            }),
        }
    }

    pub(super) fn inject(
        &self,
        updater: &mut DiceTransactionUpdater,
        desired: &PathObservationEpoch,
    ) -> anyhow::Result<()> {
        self.state
            .lock()
            .expect("path input ledger poisoned")
            .inject_full(updater, desired)
    }

    pub(super) fn inject_attempt(
        &self,
        updater: &mut DiceTransactionUpdater,
        desired: &PathObservationEpoch,
    ) -> anyhow::Result<()> {
        let mut state = self.state.lock().expect("path input ledger poisoned");
        let StagedPathInputs {
            known,
            committed_attempt,
        } = &mut *state;
        if let Some(committed) = committed_attempt {
            slug_workspace_v2::inject_path_observation_input_delta(
                updater,
                committed,
                desired,
                |demand| {
                    known.insert(demand.clone());
                },
            )?;
            Ok(())
        } else {
            state.inject_full(updater, desired)
        }
    }

    /// Called by the exclusive native command after the attempt updater commits.
    pub(super) fn confirm_attempt(&self, desired: &PathObservationEpoch) {
        self.state
            .lock()
            .expect("path input ledger poisoned")
            .committed_attempt = Some(desired.clone());
    }

    /// A revision retry may publish independently of the attempt updater.
    pub(super) fn forget_attempt(&self) {
        self.state
            .lock()
            .expect("path input ledger poisoned")
            .committed_attempt = None;
    }
}

#[cfg(test)]
#[path = "path_inputs/tests.rs"]
mod tests;
