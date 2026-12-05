//! Cquery root computation grouped by returned Needs, using the phase clocks.
use std::fs::File;
use std::io;
use std::io::BufWriter;
use std::io::Write;

use serde_json::Value;
use serde_json::json;
use slug_bzlmod_v2::SourcePreparationNeeds;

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
            intervals: Vec::with_capacity(MIXED_WINDOW_LIMIT),
            truncated: false,
            staged_path_rounds: 0,
            staged_extra_facts: 0,
            staged_path_pairs: [0; PAIR_OUTCOMES.len()],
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

    pub(super) fn record_staged_path_pair(&mut self, pairing: WorkspacePathPair) {
        if let Some(capture) = &mut self.mixed_windows {
            let count = &mut capture.staged_path_pairs[pairing as usize];
            *count = count.saturating_add(1);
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
            })),
            "staged_reservation_handoffs": self.mixed_windows.as_ref().map(|capture| capture.staged_reservation_handoffs),
        })
    }
}

pub(super) struct MixedWindows {
    output: File,
    intervals: Vec<[u64; 2]>,
    truncated: bool,
    staged_path_rounds: usize,
    staged_extra_facts: usize,
    staged_path_pairs: [usize; PAIR_OUTCOMES.len()],
    staged_reservation_handoffs: usize,
}

impl MixedWindows {
    fn record(&mut self, interval: [u64; 2]) {
        if self.intervals.len() == MIXED_WINDOW_LIMIT {
            self.truncated = true;
        } else {
            self.intervals.push(interval);
        }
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
    for start in 0..=MIXED_WINDOW_LIMIT as u64 {
        capture.record([start, start + 1]);
    }
    let capture = frontiers.finish_capture().unwrap();
    assert!(capture.truncated);
    assert_eq!(capture.intervals.len(), MIXED_WINDOW_LIMIT);
    assert_eq!(capture.intervals[0], [0, 1]);
    assert_eq!(capture.intervals[MIXED_WINDOW_LIMIT - 1], [511, 512]);
    assert!(frontiers.finish_capture().is_none());
    capture.write().unwrap();
}
