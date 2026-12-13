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

use dice::DiceComputations;
use slug_identity_v2::CanonicalLabel;
use slug_workspace_v2::NeedPathObservations;
use slug_workspace_v2::PathObservationOperation;

use crate::bzl_module::build_glob_prefix::AdmissionRefusal;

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
    PackageStep,
    PackageGlob,
}

#[doc(hidden)]
#[derive(Clone, Copy)]
pub enum LoadingQueryCursorDisposition {
    PathNeed,
    ExactAppend,
    Barrier,
    Budget,
    Drained,
    RearmBlocked,
}

const PHASES: usize = LoadingQueryPhase::PackageGlob as usize + 1;
const NEED_PHASES: usize = LoadingQueryPhase::ExternalPackage as usize + 1;

pub(crate) enum PackageAttemptDisposition {
    PathNeed { already_prepared_globs: bool },
    OtherNeed,
    Complete,
}

#[doc(hidden)]
#[derive(Default)]
pub struct LoadingQueryWork {
    elapsed_ns: [AtomicU64; PHASES],
    leading_needs: [AtomicU64; NEED_PHASES],
    successful_visits: AtomicU64,
    attempt_visit_start: AtomicU64,
    longest_completed_attempt: AtomicU64,
    memo_misses: [AtomicU64; 3],
    memo_saturations: [AtomicU64; 3],
    // Returns, synchronous steps, and elapsed time in those steps.
    package_attempts: [[AtomicU64; 3]; 7],
    // Intermediate VM steps avoided for root/external, then admission/refusal.
    glob_prefix: [AtomicU64; 4],
    glob_prefix_refused: [AtomicU64; AdmissionRefusal::COUNT],
    detached_query: [AtomicU64; 4],
    query_graph_measurements: [AtomicU64; 5],
    query_graph_skips: [AtomicU64; 4],
    fifo_retry: Mutex<FifoRetry>,
    cursor: [AtomicU64; LoadingQueryCursorDisposition::RearmBlocked as usize + 1],
}

#[derive(Default)]
struct FifoRetry {
    pending: Option<FifoHead>,
    prior: Option<FifoHead>,
    counts: [u64; 3],
}

impl FifoRetry {
    fn finish(&mut self, appended: bool) {
        let current = self.pending.take().filter(|_| appended);
        if let Some(head) = &current {
            self.counts[0] += 1;
            if let Some(prior) = &self.prior
                && prior.label == head.label
            {
                self.counts[1] += 1;
                self.counts[2] += u64::from(prior.operation != head.operation);
            }
        }
        self.prior = current;
    }
}

struct FifoHead {
    // Exact routed label, length-framed, with no retained source or label owner.
    label: [u8; 512],
    operation: std::mem::Discriminant<PathObservationOperation>,
}

impl FifoHead {
    fn new(
        canonical: &CanonicalLabel,
        routing: u32,
        apparent: Option<&str>,
        operation: &PathObservationOperation,
    ) -> Option<Self> {
        let package = canonical.package();
        let mut label = [0; 512];
        label[..4].copy_from_slice(&routing.to_be_bytes());
        let mut remaining = &mut label[4..];
        for text in [
            Some(package.repo().as_str()),
            Some(package.package().as_str()),
            Some(canonical.target().as_str()),
            canonical.mapping_id().map(|id| id.as_str()),
            apparent,
        ] {
            let len = match text {
                Some(text) => u16::try_from(text.len()).ok().filter(|n| *n < u16::MAX)?,
                None => u16::MAX,
            };
            let bytes = text.unwrap_or("").as_bytes();
            let (field, rest) = remaining.split_at_mut_checked(2 + bytes.len())?;
            field[..2].copy_from_slice(&len.to_be_bytes());
            field[2..].copy_from_slice(bytes);
            remaining = rest;
        }
        Some(Self {
            label,
            operation: std::mem::discriminant(operation),
        })
    }
}

#[doc(hidden)]
pub struct LoadingQueryTimer {
    work: Arc<LoadingQueryWork>,
    phase: LoadingQueryPhase,
    started: Option<Instant>,
}

impl LoadingQueryTimer {
    pub(crate) fn finish(&mut self) -> u64 {
        let Some(started) = self.started.take() else {
            return 0;
        };
        let nanos = started.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
        let _ = self.work.elapsed_ns[self.phase as usize].fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |old| Some(old.saturating_add(nanos)),
        );
        nanos
    }
}

impl Drop for LoadingQueryTimer {
    fn drop(&mut self) {
        self.finish();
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
            started: Some(Instant::now()),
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

    /// Called after the preceding root and its cancelled workers have retired.
    pub fn start_attempt(&self) {
        let visits = self.successful_visits.load(Ordering::Relaxed);
        let previous = self.attempt_visit_start.swap(visits, Ordering::Relaxed);
        self.longest_completed_attempt
            .fetch_max(visits.saturating_sub(previous), Ordering::Relaxed);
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

    pub(crate) fn record_package_attempt(
        &self,
        external: bool,
        disposition: PackageAttemptDisposition,
        steps: u64,
        elapsed_ns: u64,
    ) {
        let bucket = match disposition {
            PackageAttemptDisposition::PathNeed {
                already_prepared_globs,
            } => 2 * usize::from(external) + usize::from(already_prepared_globs),
            PackageAttemptDisposition::OtherNeed => 4,
            PackageAttemptDisposition::Complete => 5 + usize::from(external),
        };
        for (counter, delta) in self.package_attempts[bucket].iter().zip([1, steps, elapsed_ns]) {
            let _ = counter.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |old| {
                Some(old.saturating_add(delta))
            });
        }
    }

    pub(crate) fn record_detached_query_hit(&self) {
        self.detached_query[0].fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_query_graph_measurement(&self, measurement: Result<(), AdmissionRefusal>) {
        use AdmissionRefusal::*;
        let index = match measurement {
            Ok(()) => 0,
            Err(Shape) => 1,
            Err(Budget) => 2,
            Err(FullBody) => 3,
            Err(Allocation) => 4,
            Err(Slot | Cached | Busy | Retired) => return,
        };
        self.query_graph_measurements[index].fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_detached_query_admission(&self, outcome: Result<bool, AdmissionRefusal>) {
        use AdmissionRefusal::*;
        let shortcut = match outcome {
            Err(Slot) => Some(0),
            Err(Cached) => Some(1),
            Err(Busy) => Some(2),
            Err(Retired) => Some(3),
            _ => None,
        };
        if let Some(shortcut) = shortcut {
            self.query_graph_skips[shortcut].fetch_add(1, Ordering::Relaxed);
        }
        let index = match outcome {
            Ok(true) => 1,
            Ok(false) => 2,
            Err(_) => 3,
        };
        self.detached_query[index].fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_glob_prefix_replay(&self, external: bool) {
        self.glob_prefix[usize::from(external)].fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_glob_prefix_admission(&self, outcome: Result<(), AdmissionRefusal>) {
        self.glob_prefix[2 + usize::from(outcome.is_err())].fetch_add(1, Ordering::Relaxed);
        if let Err(reason) = outcome {
            self.glob_prefix_refused[reason as usize].fetch_add(1, Ordering::Relaxed);
        }
    }

    #[cfg(test)]
    pub(crate) fn glob_prefix_refused_for_test(&self, reason: AdmissionRefusal) -> u64 {
        self.glob_prefix_refused[reason as usize].load(Ordering::Relaxed)
    }

    /// Stage the actual first FIFO lookup failure for Core to resolve after progress.
    pub fn note_fifo_lookup_need(
        &self,
        canonical: &CanonicalLabel,
        routing: u32,
        apparent: Option<&str>,
        paths: &NeedPathObservations,
    ) {
        let head = paths
            .demands()
            .first()
            .and_then(|demand| FifoHead::new(canonical, routing, apparent, &demand.operation()));
        self.fifo_retry.lock().expect("query FIFO metric").pending = head;
    }

    /// Commit only a proven nonempty append to the last confirmed path epoch.
    pub fn finish_fifo_lookup_retry(&self, appended: bool) {
        self.fifo_retry
            .lock()
            .expect("query FIFO metric")
            .finish(appended);
    }

    #[cfg(test)]
    pub(crate) fn root_terminal_build_steps_for_test(&self) -> u64 {
        self.package_attempts[5][1].load(Ordering::Relaxed)
    }

    pub fn cursor_disposition(
        work: Option<&Arc<Self>>,
        disposition: LoadingQueryCursorDisposition,
    ) {
        if let Some(work) = work {
            work.cursor[disposition as usize].fetch_add(1, Ordering::Relaxed);
        }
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
        let attempt_visits = visits.saturating_sub(self.attempt_visit_start.load(Ordering::Relaxed));
        let peak_attempt_visits =
            attempt_visits.max(self.longest_completed_attempt.load(Ordering::Relaxed));
        let fifo_counts = self.fifo_retry.lock().expect("query FIFO metric").counts;
        let package_attempts = self.package_attempts.each_ref().map(|bucket| {
            let [returns, steps, elapsed_ns] =
                bucket.each_ref().map(|counter| counter.load(Ordering::Relaxed));
            [returns, steps, elapsed_ns / 1_000_000]
        });
        format!(
            concat!(
                ", build_step_ms(sync/glob)={:?}, ",
                "build_query_graph(hit/attached/bare_fallback/refused)={:?}, ",
                "query_graph_first(ok/shape/budget/body/alloc)={:?}, skips(slot/cached/busy/retired)={:?}, ",
                "query_ms(anchor/route/root_package/external_package/merge/receipt/output/probe_inclusive)={:?}, ",
                "loading_body_ms(root_source/loads/eval/external_source/loads/eval)={:?}, ",
                "query_visits={}, query_attempt_visits(current/peak)={:?}, ",
                "query_leading_needs(anchor/route/root_package/external_package)={:?}, ",
                "query_memo_misses(route/root/external)={:?}, query_memo_saturated(route/root/external)={:?}, ",
                "query_fifo_head(appended/same/first_op_changed)={:?}, ",
                "query_cursor(need/append/barrier/budget/drain/rearm_blocked)={:?}, ",
                "build_glob_prefix(skipped_root/skipped_external/admitted/refused)={:?}, ",
                "build_glob_refused(shape/slot/budget/full_body/alloc/cached/busy/retired)={:?}, ",
                "package_attempts(returns/steps/sync_ms;",
                "root_first_path/root_later_path/external_first_path/external_later_path/",
                "other_need/root_terminal/external_terminal)={:?}",
            ),
            &elapsed[LoadingQueryPhase::PackageStep as usize..],
            self.detached_query
                .each_ref()
                .map(|count| count.load(Ordering::Relaxed)),
            self.query_graph_measurements
                .each_ref()
                .map(|count| count.load(Ordering::Relaxed)),
            self.query_graph_skips
                .each_ref()
                .map(|count| count.load(Ordering::Relaxed)),
            &elapsed[..LoadingQueryPhase::RootSource as usize],
            &elapsed
                [LoadingQueryPhase::RootSource as usize..LoadingQueryPhase::PackageStep as usize],
            visits,
            [attempt_visits, peak_attempt_visits],
            leading,
            self.memo_misses
                .each_ref()
                .map(|count| count.load(Ordering::Relaxed)),
            self.memo_saturations
                .each_ref()
                .map(|count| count.load(Ordering::Relaxed)),
            fifo_counts,
            self.cursor.each_ref().map(|count| count.load(Ordering::Relaxed)),
            self.glob_prefix.each_ref().map(|count| count.load(Ordering::Relaxed)),
            self.glob_prefix_refused.each_ref().map(|count| count.load(Ordering::Relaxed)),
            package_attempts,
        )
    }
}

#[cfg(test)]
#[test]
fn query_attempt_reports_current_and_longest_prefix_with_partial_final_root() {
    let work = LoadingQueryWork::default();
    work.start_attempt();
    for _ in 0..3 {
        work.successful_visit();
    }
    work.start_attempt();
    work.successful_visit();
    assert!(work.summary().contains("query_visits=4, query_attempt_visits(current/peak)=[1, 3]"));
    for _ in 0..3 {
        work.successful_visit();
    }
    assert!(work.summary().contains("query_visits=7, query_attempt_visits(current/peak)=[4, 4]"));
}

#[cfg(test)]
#[test]
fn package_attempts_distinguish_discarded_steps_from_terminal_work() {
    let work = LoadingQueryWork::default();
    for (external, prepared, steps) in [(false, false, 1), (true, true, 3)] {
        work.record_package_attempt(
            external,
            PackageAttemptDisposition::PathNeed {
                already_prepared_globs: prepared,
            },
            steps,
            steps * 2_000_000,
        );
    }
    work.record_package_attempt(false, PackageAttemptDisposition::OtherNeed, 1, 3_000_000);
    work.record_package_attempt(true, PackageAttemptDisposition::Complete, 2, 5_000_000);
    assert!(work.summary().ends_with(
        "[[1, 1, 2], [0, 0, 0], [0, 0, 0], [1, 3, 6], [1, 1, 3], [0, 0, 0], [1, 2, 5]]"
    ));
}

#[cfg(test)]
#[test]
fn fifo_retry_counts_only_contiguous_exact_routed_heads() {
    let label = CanonicalLabel::parse("@@dep+//pkg:one").unwrap();
    let mut retry = FifoRetry::default();
    for (role, apparent, op, appended) in [
        (2, Some("dep"), PathObservationOperation::Lstat, true),
        (2, Some("dep"), PathObservationOperation::FileBytes, true),
        (2, Some("alias"), PathObservationOperation::FileBytes, true),
        (3, None, PathObservationOperation::FileBytes, true),
        (3, None, PathObservationOperation::ReadLink, false),
        (3, None, PathObservationOperation::ReadLink, true),
    ] {
        retry.pending = FifoHead::new(&label, role, apparent, &op);
        retry.finish(appended);
    }
    assert_eq!(retry.counts, [5, 1, 1]);
    retry.finish(true);
    assert!(retry.prior.is_none());
}
