//! Cquery root computation grouped by returned Needs, using the phase clocks.
use serde_json::Value;
use serde_json::json;
use slug_bzlmod_v2::SourcePreparationNeeds;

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
}

impl RootFrontiers {
    pub(super) fn record(&mut self, needs: Option<&SourcePreparationNeeds>, wall_ns: Option<u64>) {
        let index = classify(needs) as usize;
        let totals = self.completed[index]
            .checked_add(1)
            .zip(wall_ns.and_then(|ns| self.wall_ns[index].checked_add(ns)));
        if let Some((completed, wall_ns)) = totals {
            self.completed[index] = completed;
            self.wall_ns[index] = wall_ns;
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
        })
    }
}

#[test]
fn root_frontiers_keep_exact_completed_counts_and_bound_the_report() {
    let mut totals = RootFrontiers::default();
    totals.record(None, Some(7));
    totals.record(None, None);
    let index = Frontier::OtherOrComplete as usize;
    assert_eq!(totals.completed[index], 1);
    assert_eq!(totals.wall_ns[index], 7);
    assert!(totals.invalid);
    let maximal = RootFrontiers {
        completed: [u32::MAX; LABELS.len()],
        wall_ns: [u64::MAX; LABELS.len()],
        invalid: true,
    };
    assert!(maximal.report().to_string().len() < 512);
}
