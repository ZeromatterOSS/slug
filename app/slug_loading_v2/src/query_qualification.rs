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
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Instant;

use dice::DiceComputations;

/// Scalar, command-private observation of actually polled Query phases.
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

#[doc(hidden)]
#[derive(Default)]
pub struct LoadingQueryWork {
    elapsed_ns: [AtomicU64; PHASES],
    leading_needs: [AtomicU64; NEED_PHASES],
    successful_visits: AtomicU64,
    memo_misses: [AtomicU64; 3],
    memo_saturations: [AtomicU64; 3],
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

impl LoadingQueryWork {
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

    /// Count cold lookups and successful lookups that could not be retained.
    pub fn lookup_memo(&self, phase: LoadingQueryPhase, saturated: bool) {
        let index = match phase {
            LoadingQueryPhase::Route => 0,
            LoadingQueryPhase::RootPackage => 1,
            LoadingQueryPhase::ExternalPackage => 2,
            _ => return,
        };
        let bank = if saturated {
            &self.memo_saturations
        } else {
            &self.memo_misses
        };
        bank[index].fetch_add(1, Ordering::Relaxed);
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
                "query_memo_misses(route/root/external)={:?}, query_memo_saturated(route/root/external)={:?}",
            ),
            &elapsed[..LoadingQueryPhase::RootSource as usize],
            &elapsed[LoadingQueryPhase::RootSource as usize..],
            visits,
            leading,
            self.memo_misses
                .each_ref()
                .map(|count| count.load(Ordering::Relaxed)),
            self.memo_saturations
                .each_ref()
                .map(|count| count.load(Ordering::Relaxed)),
        )
    }
}
