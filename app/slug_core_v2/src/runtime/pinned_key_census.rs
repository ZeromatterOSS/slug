
use crate::runtime::probe_observer::Observer;
use crate::runtime::probe_observer::family_counts::{FAMILY_COUNT, FAMILY_LABELS, Snapshot};
use slug_bzlmod_v2::SourcePreparationNeeds;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::io::Write;

fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) }, 0);
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

const GROUPS: [&str; 7] = [
    "reservation", "many_paths", "one_path", "operation", "materialization", "mixed", "other",
];
struct Census {
    windows: Vec<(u64, u64, usize)>,
    rows: [[u64; 3]; GROUPS.len()],
    events: [[[u64; 3]; FAMILY_COUNT]; GROUPS.len()],
    // Number of requested reservations, by command-stable repository rule family.
    rules: BTreeMap<&'static str, u64>,
}
static CENSUS: Mutex<Census> = Mutex::new(Census {
    windows: Vec::new(),
    rows: [[0; 3]; GROUPS.len()],
    events: [[[0; 3]; FAMILY_COUNT]; GROUPS.len()],
    rules: BTreeMap::new(),
});
pub(super) fn enter(observer: Option<&Observer>) -> Option<(Snapshot, u64)> {
    Some((observer?.family_counts_for_test(), now_ns()))
}
pub(super) fn finish(
    observer: Option<&Observer>, start: Option<(Snapshot, u64)>, needs: &SourcePreparationNeeds,
) {
    let (Some(observer), Some((before, clock))) = (observer, start) else {
        return;
    };
    let wall = now_ns() - clock;
    let after = observer.family_counts_for_test();
    let reservations = needs.workspace_reservations();
    let (group, items) = if !reservations.is_empty() {
        (0, reservations.len())
    } else if let Some(paths) = needs.only_path_observations() {
        let len = paths.demands().len();
        (if len > 1 { 1 } else { 2 }, len)
    } else if !needs.repository_materializations().is_empty() {
        (4, needs.repository_materializations().len())
    } else if !needs.workspace_operations().is_empty() {
        (3, needs.workspace_operations().len())
    } else if let Some(paths) = needs.path_observations() {
        (5, paths.demands().len())
    } else {
        (6, 0)
    };
    let mut census = CENSUS.lock().unwrap();
    if group <= 1 && census.windows.len() < 384 {
        census.windows.push((clock, clock + wall, group));
    }
    census.rows[group][0] += 1;
    census.rows[group][1] += items as u64;
    census.rows[group][2] += wall;
    for family in 0..FAMILY_COUNT {
        for (i, event) in [0, 2, 4].into_iter().enumerate() {
            census.events[group][family][i] += after.counts[family][event]
                .checked_sub(before.counts[family][event]).unwrap();
        }
    }
    if group == 0 {
        for demand in reservations.values() {
            let rule = demand.repo_spec().rule_id.rule_name.as_str();
            let tag = match rule {
                "http_archive" => "http_archive",
                "cargo_repository" => "cargo_repository",
                "_http_archive" => "_http_archive",
                "_crate_repository" => "_crate_repository",
                "crate_repository" => "crate_repository",
                _ => "other",
            };
            *census.rules.entry(tag).or_default() += 1;
        }
    }
}
pub(super) fn reset() {
    let mut value = CENSUS.lock().unwrap();
    value.rows = [[0; 3]; GROUPS.len()];
    value.events = [[[0; 3]; FAMILY_COUNT]; GROUPS.len()];
    value.rules.clear();
    value.windows.clear();
}
pub(super) fn report() {
    let census = CENSUS.lock().unwrap();
    if let Some(path) = std::env::var_os("SLUG_PINNED_KEY_WINDOWS") {
        let mut output = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        for (start, stop, group) in &census.windows {
            writeln!(output, "{start},{stop},{group}").unwrap();
        }
        output.flush().unwrap();
    }
    let rows = GROUPS.into_iter().zip(census.rows).collect::<BTreeMap<_, _>>();
    eprintln!("PINNED_KEY_CENSUS {}", serde_json::json!({
        "groups": rows, "reservation_rules": census.rules, "families": FAMILY_LABELS,
        "reservation": census.events[0], "many_paths": census.events[1],
        "one_path": census.events[2], "operation": census.events[3],
    }));
}
