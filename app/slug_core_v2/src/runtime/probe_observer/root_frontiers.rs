//! Cquery root computation grouped by returned Needs, using the phase clocks.
use std::collections::VecDeque;
use std::fs::File;
use std::hash::DefaultHasher;
use std::hash::Hash;
use std::hash::Hasher;
use std::io;
use std::io::BufWriter;
use std::io::Write;
use std::path::Path;

use serde_json::Value;
use serde_json::json;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_workspace_v2::NeedPathObservations;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;

use crate::runtime::dice::WorkspacePathPair;

#[derive(Clone, Copy)]
enum Frontier {
    SinglePath,
    ManyPaths,
    MixedPaths,
    Reservations,
    OperationsOrSources,
    Materializations,
    OtherOrComplete,
}

const LABELS: [&str; Frontier::OtherOrComplete as usize + 1] = [
    "single_path",
    "many_paths",
    "mixed_paths",
    "reservations",
    "operations_or_sources",
    "materializations",
    "other_or_complete",
];

const MIXED_WINDOW_LIMIT: usize = 512;
const HOST_PATH_SAMPLE_LIMIT: usize = 128;
const HOST_PATH_OPERATIONS: [&str; 7] = [
    "lstat",
    "read_link",
    "directory_traversal",
    "file_bytes",
    "directory_entries",
    "file_digest",
    "other",
];
const PAIR_OUTCOMES: [&str; WorkspacePathPair::OutsideRoot as usize + 1] = [
    "eligible",
    "no_fresh_paths",
    "demand_limit",
    "host_path",
    "unsupported_operation",
    "unavailable_root",
    "legacy_root",
    "outside_root",
];

fn classify(needs: Option<&SourcePreparationNeeds>) -> Frontier {
    let Some(needs) = needs else {
        return Frontier::OtherOrComplete;
    };
    if let Some(paths) = needs.only_path_observations() {
        match paths.demands().len() {
            0 => Frontier::OtherOrComplete,
            1 => Frontier::SinglePath,
            _ => Frontier::ManyPaths,
        }
    } else if needs.path_observations().is_some() {
        Frontier::MixedPaths
    } else if !needs.workspace_reservations().is_empty() {
        Frontier::Reservations
    } else if !needs.workspace_operations().is_empty() || !needs.source_snapshots().is_empty() {
        Frontier::OperationsOrSources
    } else if !needs.repository_materializations().is_empty() {
        Frontier::Materializations
    } else {
        Frontier::OtherOrComplete
    }
}

#[derive(Default)]
pub(super) struct RootFrontiers {
    wall_ns: [u64; LABELS.len()],
    completed: [u32; LABELS.len()],
    invalid: bool,
    // The always-present observer counters have a separate 4 KiB limit.
    mixed_windows: Option<Box<MixedWindows>>,
}

impl RootFrontiers {
    pub(super) fn capture_mixed_windows(&mut self, output: File) {
        self.mixed_windows = Some(Box::new(MixedWindows {
            output,
            intervals: VecDeque::with_capacity(MIXED_WINDOW_LIMIT),
            truncated: false,
            staged_path_rounds: 0,
            staged_extra_facts: 0,
            staged_path_pairs: [0; PAIR_OUTCOMES.len()],
            staged_host_paths: HostPathFrontiers::default(),
            staged_host_metadata: 0,
            staged_reservation_handoffs: 0,
        }));
    }

    pub(super) fn finish_capture(&mut self) -> Option<Box<MixedWindows>> {
        self.mixed_windows.take()
    }

    pub(super) fn record_staged_path_round(&mut self, extra_facts: usize) {
        if let Some(capture) = &mut self.mixed_windows {
            capture.staged_path_rounds = capture.staged_path_rounds.saturating_add(1);
            capture.staged_extra_facts = capture.staged_extra_facts.saturating_add(extra_facts);
        }
    }

    pub(super) fn record_staged_reservation_handoff(&mut self) {
        if let Some(capture) = &mut self.mixed_windows {
            capture.staged_reservation_handoffs =
                capture.staged_reservation_handoffs.saturating_add(1);
        }
    }

    pub(super) fn record_staged_host_metadata(&mut self, facts: usize) {
        if let Some(capture) = &mut self.mixed_windows {
            capture.staged_host_metadata = capture.staged_host_metadata.saturating_add(facts);
        }
    }

    pub(super) fn record_staged_path_pair(&mut self, pairing: WorkspacePathPair) {
        if let Some(capture) = &mut self.mixed_windows {
            let count = &mut capture.staged_path_pairs[pairing as usize];
            *count = count.saturating_add(1);
        }
    }

    pub(super) fn record_staged_host_paths(
        &mut self,
        paths: &NeedPathObservations,
        observed: &PathObservationEpoch,
        workspace: &Path,
    ) {
        if let Some(capture) = &mut self.mixed_windows {
            capture.staged_host_paths.record(paths, observed, workspace);
        }
    }

    pub(super) fn record(
        &mut self,
        needs: Option<&SourcePreparationNeeds>,
        window: Option<[u64; 2]>,
    ) {
        let frontier = classify(needs);
        let index = frontier as usize;
        let duration = window.and_then(|[start, end]| end.checked_sub(start));
        let totals = self.completed[index]
            .checked_add(1)
            .zip(duration.and_then(|ns| self.wall_ns[index].checked_add(ns)));
        if let Some((completed, wall_ns)) = totals {
            self.completed[index] = completed;
            self.wall_ns[index] = wall_ns;
            if matches!(frontier, Frontier::MixedPaths)
                && let Some(capture) = &mut self.mixed_windows
                && let Some(interval) = window
            {
                capture.record(interval);
            }
        } else {
            self.invalid = true;
        }
    }

    pub(super) fn report(&self) -> Value {
        json!({
            "frontiers": LABELS,
            "completed": self.completed,
            "wall_ns": self.wall_ns,
            "invalid_clock_or_overflow": self.invalid,
            "staged_path_progress": self.mixed_windows.as_ref().map(|capture| json!({
                "rounds": capture.staged_path_rounds,
                "extra_file_facts": capture.staged_extra_facts,
                "pair_attempts": capture.staged_path_pairs.into_iter().fold(0, usize::saturating_add),
                "paired_rounds": capture.staged_path_pairs[WorkspacePathPair::Eligible as usize],
                "pair_outcomes": PAIR_OUTCOMES,
                "pair_counts": capture.staged_path_pairs,
                "host_paths": capture.staged_host_paths.report(),
                "host_metadata_facts": capture.staged_host_metadata,
            })),
            "staged_reservation_handoffs": self.mixed_windows.as_ref().map(|capture| capture.staged_reservation_handoffs),
        })
    }
}

pub(super) struct MixedWindows {
    output: File,
    intervals: VecDeque<[u64; 2]>,
    truncated: bool,
    staged_path_rounds: usize,
    staged_extra_facts: usize,
    staged_path_pairs: [usize; PAIR_OUTCOMES.len()],
    staged_host_paths: HostPathFrontiers,
    staged_host_metadata: usize,
    staged_reservation_handoffs: usize,
}

#[derive(Default)]
struct HostPathFrontiers {
    sampled_batches: usize,
    oversized_batches: usize,
    workspace_only_batches: usize,
    lstat_only_batches: usize,
    largest_fresh_batch: usize,
    repeated_batches: usize,
    longest_run: usize,
    fresh_operations: [usize; HOST_PATH_OPERATIONS.len()],
    previous: Option<(u64, usize)>,
    run: usize,
}

impl HostPathFrontiers {
    fn record(
        &mut self,
        paths: &NeedPathObservations,
        observed: &PathObservationEpoch,
        workspace: &Path,
    ) {
        let demands = paths.demands();
        let host_end =
            demands.partition_point(|demand| demand.namespace() == PathObservationNamespace::Host);
        if host_end > HOST_PATH_SAMPLE_LIMIT {
            self.oversized_batches = self.oversized_batches.saturating_add(1);
            self.previous = None;
            self.run = 0;
            return;
        }
        let mut hash = DefaultHasher::new();
        let mut rows = 0;
        let mut workspace_only = true;
        let mut lstat_only = true;
        for demand in &demands[..host_end] {
            if observed.get(demand).is_none() {
                rows += 1;
                demand.hash(&mut hash);
                workspace_only &= demand.path().as_path().starts_with(workspace);
                let operation = demand.operation();
                lstat_only &= operation == PathObservationOperation::Lstat;
                let index = match operation {
                    PathObservationOperation::Lstat => 0,
                    PathObservationOperation::ReadLink => 1,
                    PathObservationOperation::DirectoryTraversal => 2,
                    PathObservationOperation::FileBytes => 3,
                    PathObservationOperation::DirectoryEntries => 4,
                    PathObservationOperation::FileDigest => 5,
                    _ => 6,
                };
                let count = &mut self.fresh_operations[index];
                *count = count.saturating_add(1);
            }
        }
        if rows == 0 {
            self.previous = None;
            self.run = 0;
            return;
        }
        self.sampled_batches = self.sampled_batches.saturating_add(1);
        self.workspace_only_batches = self
            .workspace_only_batches
            .saturating_add(usize::from(workspace_only));
        self.lstat_only_batches = self
            .lstat_only_batches
            .saturating_add(usize::from(lstat_only));
        self.largest_fresh_batch = self.largest_fresh_batch.max(rows);
        // Compare fingerprints only for telemetry. Paths and hash values stay
        // out of the report and never enter an eligibility decision.
        let fingerprint = (hash.finish(), rows);
        if self.previous == Some(fingerprint) {
            self.repeated_batches = self.repeated_batches.saturating_add(1);
            self.run = self.run.saturating_add(1);
        } else {
            self.previous = Some(fingerprint);
            self.run = 1;
        }
        self.longest_run = self.longest_run.max(self.run);
    }

    fn report(&self) -> Value {
        json!({
            "sampled_batches": self.sampled_batches,
            "oversized_batches": self.oversized_batches,
            "workspace_only_batches": self.workspace_only_batches,
            "lstat_only_batches": self.lstat_only_batches,
            "largest_fresh_batch": self.largest_fresh_batch,
            "repeated_batches": self.repeated_batches,
            "longest_run": self.longest_run,
            "operations": HOST_PATH_OPERATIONS,
            "fresh_operations": self.fresh_operations,
        })
    }
}

impl MixedWindows {
    fn record(&mut self, interval: [u64; 2]) {
        if self.intervals.len() == MIXED_WINDOW_LIMIT {
            // Keep the intervals nearest completion or the stopping frontier.
            self.intervals.pop_front();
            self.truncated = true;
        }
        self.intervals.push_back(interval);
    }

    pub(super) fn write(self) -> io::Result<()> {
        let mut writer = BufWriter::new(self.output);
        writeln!(
            writer,
            "mixed-root-monotonic-ns {} {}",
            self.intervals.len(),
            self.truncated,
        )?;
        for [start, end] in self.intervals {
            writeln!(writer, "{start},{end}")?;
        }
        writer.flush()
    }
}

#[test]
fn root_frontiers_keep_exact_completed_counts_and_bound_the_report() {
    let mut totals = RootFrontiers::default();
    totals.record(None, Some([11, 18]));
    totals.record(None, Some([18, 11]));
    totals.record(None, None);
    let index = Frontier::OtherOrComplete as usize;
    assert_eq!(totals.completed[index], 1);
    assert_eq!(totals.wall_ns[index], 7);
    assert!(totals.invalid);
    let maximal = RootFrontiers {
        completed: [u32::MAX; LABELS.len()],
        wall_ns: [u64::MAX; LABELS.len()],
        invalid: true,
        mixed_windows: None,
    };
    assert!(maximal.report().to_string().len() < 512);
}

#[test]
fn mixed_root_frontier_windows_bound_storage_and_report_truncation() {
    let mut frontiers = RootFrontiers::default();
    frontiers.capture_mixed_windows(File::options().write(true).open("/dev/null").unwrap());
    frontiers.record_staged_path_pair(WorkspacePathPair::Eligible);
    frontiers.record_staged_path_pair(WorkspacePathPair::HostPath);
    frontiers.record_staged_path_pair(WorkspacePathPair::LegacyRoot);
    let report = frontiers.report();
    let pairs = &report["staged_path_progress"];
    assert_eq!(pairs["pair_attempts"], 3);
    assert_eq!(pairs["paired_rounds"], 1);
    assert_eq!(pairs["pair_outcomes"], json!(PAIR_OUTCOMES));
    assert_eq!(pairs["pair_counts"], json!([1, 0, 0, 1, 0, 0, 1, 0]));
    let capture = frontiers.mixed_windows.as_mut().unwrap();
    let last = 2 * MIXED_WINDOW_LIMIT as u64;
    for start in 0..=last {
        capture.record([start, start + 1]);
    }
    let capture = frontiers.finish_capture().unwrap();
    assert!(capture.truncated);
    assert_eq!(capture.intervals.len(), MIXED_WINDOW_LIMIT);
    let oldest = last + 1 - MIXED_WINDOW_LIMIT as u64;
    assert_eq!(capture.intervals.front(), Some(&[oldest, oldest + 1]));
    assert_eq!(capture.intervals.back(), Some(&[last, last + 1]));
    assert!(frontiers.finish_capture().is_none());
    capture.write().unwrap();
}

#[test]
fn host_path_frontiers_count_only_fresh_bounded_prefixes() {
    use slug_workspace_v2::NormalizedAbsolutePath;
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationInstanceId;
    use slug_workspace_v2::PathObservationResult;
    use slug_workspace_v2::PathOperationResult;

    let demand = |namespace, path: &str| {
        PathObservationDemand::new(
            namespace,
            NormalizedAbsolutePath::new(path).unwrap(),
            PathObservationOperation::Lstat,
        )
    };
    let workspace = Path::new("/workspace");
    let host = demand(PathObservationNamespace::Host, "/workspace/source");
    let paths = NeedPathObservations::try_from_iter([
        demand(
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(7)),
            "/workspace/other",
        ),
        host.clone(),
    ])
    .unwrap();
    let empty = PathObservationEpoch::empty();
    let mut census = HostPathFrontiers::default();
    census.record(&paths, &empty, workspace);
    census.record(&paths, &empty, workspace);
    let observed = PathObservationEpoch::new([(
        host,
        PathObservationResult::Lstat(PathOperationResult::Missing),
    )])
    .unwrap();
    census.record(&paths, &observed, workspace);
    census.record(&paths, &empty, workspace);
    let oversized = NeedPathObservations::try_from_iter(
        (0..=HOST_PATH_SAMPLE_LIMIT)
            .map(|row| demand(PathObservationNamespace::Host, &format!("/outside/{row}"))),
    )
    .unwrap();
    census.record(&oversized, &empty, workspace);
    census.record(&paths, &empty, workspace);
    assert_eq!(
        census.report(),
        json!({
            "sampled_batches": 4,
            "oversized_batches": 1,
            "workspace_only_batches": 4,
            "lstat_only_batches": 4,
            "largest_fresh_batch": 1,
            "repeated_batches": 1,
            "longest_run": 2,
            "operations": HOST_PATH_OPERATIONS,
            "fresh_operations": [4, 0, 0, 0, 0, 0, 0],
        }),
    );
}
