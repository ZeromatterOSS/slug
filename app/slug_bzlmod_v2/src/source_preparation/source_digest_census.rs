
use crate::RepositoryWorkspaceState;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

type Row = (Weak<RepositoryWorkspaceState>, u64, u64, u64, u64);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static COUNTS: Mutex<Option<HashMap<usize, Row>>> = Mutex::new(None);

pub fn reset() {
    *COUNTS.lock().unwrap() = Some(HashMap::new());
    ACTIVE.store(true, Ordering::Release);
}
pub fn begin() -> Option<Instant> {
    ACTIVE.load(Ordering::Acquire).then(Instant::now)
}
pub fn record(state: &Arc<RepositoryWorkspaceState>, started: Option<Instant>) {
    let Some(started) = started else { return; };
    let elapsed = started.elapsed().as_nanos() as u64;
    let mut counts = COUNTS.lock().unwrap();
    let counts = counts.as_mut().unwrap();
    let key = Arc::as_ptr(state) as usize;
    let row = counts.entry(key).or_insert_with(|| {
        let mut bytes = 0;
        let mut packed = 0;
        for entry in state.entries() {
            if let crate::RepositoryWorkspaceNode::File(body) = entry.node() {
                bytes += body.len() as u64;
                if body.raw_arc().is_none() { packed += body.len() as u64; }
            }
        }
        (Arc::downgrade(state), bytes, packed, 0, 0)
    });
    row.3 += 1;
    row.4 += elapsed;
    assert!(counts.len() < 4096);
}
pub fn report() {
    ACTIVE.store(false, Ordering::Release);
    let rows = COUNTS.lock().unwrap().take().unwrap();
    let mut totals = [0u64; 7];
    let mut leaders = Vec::new();
    for (state, bytes, packed, calls, time) in rows.into_values() {
        totals[0] += 1;
        totals[1] += calls;
        totals[2] += bytes * calls;
        totals[3] += packed * calls;
        totals[4] += bytes * calls.saturating_sub(1);
        totals[5] += packed * calls.saturating_sub(1);
        totals[6] += time;
        let repo = state.upgrade().map(|state| state.reservation().repository().as_str().to_owned());
        leaders.push((calls * bytes, calls, bytes, packed, time, repo));
    }
    leaders.sort_unstable_by_key(|r| std::cmp::Reverse(r.0));
    leaders.truncate(10);
    eprintln!("PINNED_DIGEST_CENSUS totals={totals:?} top={leaders:?}");
}
