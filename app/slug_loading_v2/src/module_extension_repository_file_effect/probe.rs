/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select either.
 */

//! Bounded outcome counts for one explicitly selected repository effect.
use std::sync::Mutex;
use std::sync::OnceLock;

use slug_workspace_v2::PathObservationNamespace;

use super::EffectDriver;
use super::SourcePreparationNeeds;
use super::SourcePreparationOutcome;

#[derive(Clone, Copy)]
pub(super) enum Boundary {
    Reservation,
    Definition,
    Environment,
    Invocation,
    FinalEnvironment,
}

#[derive(Clone, Default)]
pub struct RepositoryEffectWaitSnapshot {
    pub selected: u32,
    pub complete: u32,
    pub need: [[u32; 7]; 5],
}

pub const REPOSITORY_EFFECT_WAIT_BOUNDARIES: [&str; 5] = [
    "reservation",
    "definition",
    "environment",
    "invocation",
    "final_environment",
];
pub const REPOSITORY_EFFECT_WAIT_CHANNELS: [&str; 7] = [
    "returns",
    "host_paths",
    "materialized_paths",
    "source_snapshots",
    "materializations",
    "workspace_work",
    "environment",
];

pub(super) struct Probe {
    repository: String,
    counters: Mutex<RepositoryEffectWaitSnapshot>,
}

static PROBE: OnceLock<Option<Probe>> = OnceLock::new();

impl Probe {
    pub(super) fn select(repository: &str) -> Option<&'static Self> {
        let probe = PROBE
            .get_or_init(|| {
                let repository = std::env::var("SLUG_TEST_REPOSITORY_EFFECT_WAIT").ok()?;
                (!repository.is_empty() && repository.len() <= 128).then(|| Self {
                    repository,
                    counters: Mutex::new(RepositoryEffectWaitSnapshot::default()),
                })
            })
            .as_ref()
            .filter(|probe| probe.repository == repository)?;
        let mut counters = probe.counters.lock().unwrap();
        counters.selected = counters.selected.saturating_add(1);
        Some(probe)
    }

    pub(super) fn outcome(&self, boundary: Boundary, outcome: &EffectDriver) {
        if let SourcePreparationOutcome::Need(needs) = outcome {
            self.need(boundary, needs);
        }
    }

    pub(super) fn need(&self, boundary: Boundary, needs: &SourcePreparationNeeds) {
        let mut host_paths = false;
        let mut materialized_paths = false;
        if let Some(paths) = needs.path_observations() {
            for demand in paths.demands() {
                match demand.namespace() {
                    PathObservationNamespace::Host => host_paths = true,
                    PathObservationNamespace::Materialization(_) => materialized_paths = true,
                }
            }
        }
        let active = [
            true,
            host_paths,
            materialized_paths,
            !needs.source_snapshots().is_empty(),
            !needs.repository_materializations().is_empty(),
            !needs.workspace_reservations().is_empty() || !needs.workspace_operations().is_empty(),
            needs.repository_environment().is_some(),
        ];
        let mut counters = self.counters.lock().unwrap();
        for (counter, active) in counters.need[boundary as usize].iter_mut().zip(active) {
            *counter = counter.saturating_add(u32::from(active));
        }
    }

    pub(super) fn complete(&self) {
        let mut counters = self.counters.lock().unwrap();
        counters.complete = counters.complete.saturating_add(1);
    }
}

pub fn repository_effect_wait_snapshot() -> Option<RepositoryEffectWaitSnapshot> {
    Some(PROBE.get()?.as_ref()?.counters.lock().unwrap().clone())
}

#[cfg(test)]
mod tests {
    use slug_workspace_v2::NeedPathObservations;
    use slug_workspace_v2::NormalizedAbsolutePath;
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationInstanceId;
    use slug_workspace_v2::PathObservationOperation;

    use super::*;

    #[test]
    fn repository_effect_wait_counts_channels_once_per_return_and_boundary() {
        let probe = Probe {
            repository: String::new(),
            counters: Mutex::default(),
        };
        let path = |namespace, name: &str| {
            PathObservationDemand::new(
                namespace,
                NormalizedAbsolutePath::new(name).unwrap(),
                PathObservationOperation::Lstat,
            )
        };
        let host = PathObservationNamespace::Host;
        let materialized =
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(1));
        let paths = NeedPathObservations::try_from_iter([
            path(host, "/one"),
            path(host, "/two"),
            path(materialized, "/three"),
        ])
        .unwrap();
        probe.outcome(
            Boundary::Invocation,
            &SourcePreparationOutcome::Need(SourcePreparationNeeds::path(paths)),
        );
        let counters = probe.counters.lock().unwrap();
        assert_eq!(
            counters.need[Boundary::Invocation as usize],
            [1, 1, 1, 0, 0, 0, 0]
        );
        assert_eq!(counters.need[Boundary::Definition as usize], [0; 7]);
    }
}
