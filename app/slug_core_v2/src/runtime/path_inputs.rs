//! Command-scoped staging and recovery for exact raw path inputs.
use std::sync::Mutex;

use dice::DiceTransactionUpdater;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationEpochError;
use starlark_map::small_set::SmallSet;

pub(super) struct NativePathInputLedger {
    state: Mutex<StagedPathInputs>,
}

struct StagedPathInputs {
    known: SmallSet<PathObservationDemand>,
    attempt: AttemptInputs,
}

enum AttemptInputs {
    Full,
    Confirmed(PathObservationEpoch),
    Appended {
        target: PathObservationEpoch,
        added: Vec<PathObservationDemand>,
    },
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
                attempt: AttemptInputs::Full,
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
        let StagedPathInputs { known, attempt } = &mut *state;
        match attempt {
            AttemptInputs::Confirmed(committed) => {
                slug_workspace_v2::inject_path_observation_input_delta(
                    updater,
                    committed,
                    desired,
                    |demand| {
                        known.insert(demand.clone());
                    },
                )?;
                Ok(())
            }
            AttemptInputs::Appended { target, added } if target.shares_observations(desired) => {
                known.extend(added.iter().cloned());
                slug_workspace_v2::inject_added_path_observation_inputs(updater, desired, added)?;
                Ok(())
            }
            _ => state.inject_full(updater, desired),
        }
    }

    /// Carry the newly observed rows only when they extend the exact committed
    /// attempt. Releasing that baseline permits the union to transfer its rows.
    pub(super) fn append_observations(
        &self,
        desired: &mut PathObservationEpoch,
        observed: &PathObservationEpoch,
    ) -> Result<(), PathObservationEpochError> {
        let added = {
            let mut state = self.state.lock().expect("path input ledger poisoned");
            match &state.attempt {
                AttemptInputs::Confirmed(committed) if committed.shares_observations(desired) => {
                    let added = observed
                        .observations()
                        .keys()
                        .filter(|demand| desired.get(demand).is_none())
                        .cloned()
                        .collect::<Vec<_>>();
                    state.attempt = AttemptInputs::Full;
                    Some(added)
                }
                _ => None,
            }
        };
        let result = desired.try_union_assign(observed);
        if let Some(added) = added {
            let next = if result.is_ok() {
                AttemptInputs::Appended {
                    target: desired.clone(),
                    added,
                }
            } else {
                // Returned errors preserve the original table.
                AttemptInputs::Confirmed(desired.clone())
            };
            self.state
                .lock()
                .expect("path input ledger poisoned")
                .attempt = next;
        }
        result
    }

    pub(super) fn has_exact_append(&self, desired: &PathObservationEpoch) -> bool {
        let state = self.state.lock().expect("path input ledger poisoned");
        matches!(
            &state.attempt,
            AttemptInputs::Appended { target, added }
                if target.shares_observations(desired) && !added.is_empty()
        )
    }

    /// Called by the exclusive native command after the attempt updater commits.
    pub(super) fn confirm_attempt(&self, desired: &PathObservationEpoch) {
        self.state
            .lock()
            .expect("path input ledger poisoned")
            .attempt = AttemptInputs::Confirmed(desired.clone());
    }

    /// A revision retry may publish independently of the attempt updater.
    pub(super) fn forget_attempt(&self) {
        self.state
            .lock()
            .expect("path input ledger poisoned")
            .attempt = AttemptInputs::Full;
    }
}

#[cfg(test)]
#[path = "path_inputs/tests.rs"]
mod tests;
