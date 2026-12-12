/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::future::Future;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Instant;

use dice::ActivationData;
use dice::ActivationKind;
use dice::ActivationTracker;
use dice::DiceComputations;
use dice::DynKey;
use dice::RichActivation;
use dice::RootActivation;
use dice::UserComputationData;
use slug_identity_v2::PackageIdentifier;
use starlark_map::small_map::SmallMap;

use crate::bzl_module::FirstHostPackageGlobKey;

/// Command-private observation of actually polled Query phases.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub enum LoadingQueryPhase {
    Anchor,
    Route,
    RootPackage,
    ExternalPackage,
    Merge,
    Receipt,
    Output,
    Probe,
    RootSource,
    RootLoads,
    RootEvaluation,
    ExternalSource,
    ExternalLoads,
    ExternalEvaluation,
}

const PHASES: usize = LoadingQueryPhase::ExternalEvaluation as usize + 1;
const NEED_PHASES: usize = LoadingQueryPhase::ExternalPackage as usize + 1;
const MAX_GLOB_HINTS: usize = 512;
const MAX_GLOB_HINT_BYTES: usize = 128 << 10;

type PendingPackages = SmallMap<PackageIdentifier, ()>;

struct PendingGlobHints {
    packages: PendingPackages,
    remaining_name_bytes: usize,
}

#[doc(hidden)]
#[derive(Default)]
pub struct LoadingQueryWork {
    elapsed_ns: [AtomicU64; PHASES],
    leading_needs: [AtomicU64; NEED_PHASES],
    successful_visits: AtomicU64,
    // Scheduling hints hold only canonical names. The current package's
    // ordinary DICE route and tracked inputs still establish every request.
    pending_globs: Mutex<Option<PendingGlobHints>>,
    glob_evaluated: AtomicU64,
    glob_reused: AtomicU64,
    glob_used: AtomicU64,
    glob_admitted: AtomicU64,
    glob_refused: AtomicU64,
}

#[doc(hidden)]
pub struct LoadingQueryTimer {
    work: Arc<LoadingQueryWork>,
    phase: LoadingQueryPhase,
    started: Instant,
}

impl Drop for LoadingQueryTimer {
    fn drop(&mut self) {
        let nanos = self.started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
        let _ = self.work.elapsed_ns[self.phase as usize].fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |old| Some(old.saturating_add(nanos)),
        );
    }
}

struct FirstGlobActivationTracker {
    inner: Arc<dyn ActivationTracker>,
    work: Arc<LoadingQueryWork>,
}

fn is_first_glob_checkpoint(key: &DynKey) -> bool {
    key.downcast_ref::<FirstHostPackageGlobKey>().is_some()
}

impl ActivationTracker for FirstGlobActivationTracker {
    fn key_activated(
        &self,
        key: &DynKey,
        deps: &mut dyn Iterator<Item = &DynKey>,
        data: ActivationData,
    ) {
        self.inner.key_activated(key, deps, data);
    }

    fn tracks_rich_activations(&self) -> bool {
        true
    }

    fn tracks_cached_rich_activation(&self, key: &DynKey) -> bool {
        is_first_glob_checkpoint(key)
            || (self.inner.tracks_rich_activations()
                && self.inner.tracks_cached_rich_activation(key))
    }

    fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
        let checkpoint = is_first_glob_checkpoint(key);
        if checkpoint {
            let counter = match activation.kind() {
                ActivationKind::Evaluated => &self.work.glob_evaluated,
                ActivationKind::Reused => &self.work.glob_reused,
            };
            counter.fetch_add(1, Ordering::Relaxed);
        }
        if self.inner.tracks_rich_activations()
            && (!checkpoint
                || activation.kind() == ActivationKind::Evaluated
                || self.inner.tracks_cached_rich_activation(key))
        {
            self.inner.key_activated_rich(key, activation);
        }
    }

    fn root_activated(&self, key: &DynKey, activation: RootActivation) {
        self.inner.root_activated(key, activation);
    }

    fn root_completed(&self, key: &DynKey, activation: RootActivation, transient: bool) {
        self.inner.root_completed(key, activation, transient);
    }
}

impl LoadingQueryWork {
    /// Install the command's existing work counters and count exact DICE
    /// checkpoint activations without altering demand or event selection.
    pub fn install(self: &Arc<Self>, data: &mut UserComputationData) {
        data.data.set(self.clone());
        if let Some(inner) = data.activation_tracker.take() {
            data.activation_tracker = Some(Arc::new(FirstGlobActivationTracker {
                inner,
                work: self.clone(),
            }));
        }
    }

    pub(crate) fn has_pending_glob(&self, package: &PackageIdentifier) -> bool {
        self.pending_globs
            .lock()
            .expect("pending glob hints")
            .as_ref()
            .is_some_and(|hints| hints.packages.contains_key(package))
    }

    pub(crate) fn mark_pending_glob(&self, package: &PackageIdentifier) {
        let name_bytes = package
            .repo()
            .retained_capacity_bytes()
            .checked_add(package.package().retained_capacity_bytes());
        let mut pending = self.pending_globs.lock().expect("pending glob hints");
        if pending.is_none() {
            let admitted = PendingPackages::storage_bytes_for_capacity(MAX_GLOB_HINTS)
                .and_then(|bytes| MAX_GLOB_HINT_BYTES.checked_sub(bytes));
            let Some(remaining_name_bytes) =
                admitted.filter(|bytes| name_bytes.is_some_and(|name| name <= *bytes))
            else {
                self.glob_refused.fetch_add(1, Ordering::Relaxed);
                return;
            };
            *pending = Some(PendingGlobHints {
                packages: PendingPackages::with_capacity(MAX_GLOB_HINTS),
                remaining_name_bytes,
            });
        }
        let hints = pending.as_mut().expect("admitted pending glob table");
        if hints.packages.contains_key(package) {
            return;
        }
        let remaining = name_bytes.and_then(|bytes| hints.remaining_name_bytes.checked_sub(bytes));
        if let Some(remaining) = remaining.filter(|_| hints.packages.len() < MAX_GLOB_HINTS) {
            hints.packages.insert(package.clone(), ());
            hints.remaining_name_bytes = remaining;
            self.glob_admitted.fetch_add(1, Ordering::Relaxed);
        } else {
            self.glob_refused.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn use_first_glob(&self) {
        self.glob_used.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn first_glob_counts_for_test(&self) -> [u64; 5] {
        self.glob_counts()
    }

    fn glob_counts(&self) -> [u64; 5] {
        [
            &self.glob_evaluated,
            &self.glob_reused,
            &self.glob_used,
            &self.glob_admitted,
            &self.glob_refused,
        ]
        .map(|counter| counter.load(Ordering::Relaxed))
    }

    pub fn from_ctx(ctx: &DiceComputations<'_>) -> Option<Arc<Self>> {
        ctx.per_transaction_data()
            .data
            .get_optional::<Arc<Self>>()
            .cloned()
    }

    pub fn timer(work: Option<&Arc<Self>>, phase: LoadingQueryPhase) -> Option<LoadingQueryTimer> {
        work.map(|work| LoadingQueryTimer {
            work: work.clone(),
            phase,
            started: Instant::now(),
        })
    }

    pub async fn measure<F: Future>(
        work: Option<&Arc<Self>>,
        phase: LoadingQueryPhase,
        future: F,
    ) -> F::Output {
        let _timer = Self::timer(work, phase);
        future.await
    }

    pub fn leading_need(&self, phase: LoadingQueryPhase) {
        if let Some(count) = self.leading_needs.get(phase as usize) {
            count.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn successful_visit(&self) {
        self.successful_visits.fetch_add(1, Ordering::Relaxed);
    }

    pub fn summary(&self) -> String {
        let elapsed = self
            .elapsed_ns
            .each_ref()
            .map(|counter| counter.load(Ordering::Relaxed) / 1_000_000);
        let leading = self
            .leading_needs
            .each_ref()
            .map(|counter| counter.load(Ordering::Relaxed));
        let visits = self.successful_visits.load(Ordering::Relaxed);
        format!(
            concat!(
                ", query_ms(anchor/route/root_package/external_package/merge/receipt/output/probe_inclusive)={:?}, ",
                "loading_body_ms(root_source/loads/eval/external_source/loads/eval)={:?}, ",
                "query_visits={}, query_leading_needs(anchor/route/root_package/external_package)={:?}, ",
                "glob_checkpoint(evaluated/reused/used/hints/refused)={:?}",
            ),
            &elapsed[..LoadingQueryPhase::RootSource as usize],
            &elapsed[LoadingQueryPhase::RootSource as usize..],
            visits,
            leading,
            self.glob_counts(),
        )
    }
}
