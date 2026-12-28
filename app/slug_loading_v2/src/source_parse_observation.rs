//! Bounded request-local parse intervals; samples are process-wide, non-atomic diagnostics.
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use crate::module_arena_observation::ModuleArenaDisposition;
use crate::module_arena_observation::ModuleArenaObserver;

const LIMITS: [usize; 5] = [8, 8, 16, 2, 2];
const RECORDS: usize = 96;
const MIN_SOURCE_BYTES: [usize; 5] = [16384, 16384, 16384, 1048576, 1048576];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceParseAllocationSample {
    pub rust_live_bytes: usize,
    pub rust_observed_peak_bytes: usize,
    pub align1_live_bytes: usize,
    pub valid: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SourceParseDomain {
    RootDiscovery = 0,
    RootBuildEvaluation = 1,
    RepositoryBuildEvaluation = 2,
    ExternalBzlDiscovery = 3,
    ExternalBzlEvaluation = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SourceParsePhase {
    BeforeParse = 0,
    AfterParse = 1,
    AfterScratchDrop = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceParseRecord {
    pub ordinal: usize,
    pub domain: SourceParseDomain,
    /// Eligible offered ordinal; small sources are counted separately, not source identities.
    pub attempt: usize,
    pub source_bytes: usize,
    pub phase: SourceParsePhase,
    pub disposition: ModuleArenaDisposition,
    pub sample: SourceParseAllocationSample,
}

impl SourceParseRecord {
    const EMPTY: Self = Self {
        ordinal: 0,
        domain: SourceParseDomain::RootDiscovery,
        attempt: 0,
        source_bytes: 0,
        phase: SourceParsePhase::BeforeParse,
        disposition: ModuleArenaDisposition::Unknown,
        sample: SourceParseAllocationSample {
            rust_live_bytes: 0,
            rust_observed_peak_bytes: 0,
            align1_live_bytes: 0,
            valid: false,
        },
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceParseSnapshot {
    pub records: [SourceParseRecord; RECORDS],
    pub len: usize,
    pub admitted: [usize; 5],
    pub small_omitted: [usize; 5],
    pub quota_omitted: [usize; 5],
    pub overflow: bool,
}

#[derive(Debug)]
pub(crate) struct SourceParseRecorder {
    state: Mutex<SourceParseSnapshot>,
    sample: fn() -> SourceParseAllocationSample,
}

impl SourceParseRecorder {
    pub(crate) fn new(sample: fn() -> SourceParseAllocationSample) -> Self {
        Self {
            state: Mutex::new(SourceParseSnapshot {
                records: [SourceParseRecord::EMPTY; RECORDS],
                len: 0,
                admitted: [0; 5],
                small_omitted: [0; 5],
                quota_omitted: [0; 5],
                overflow: false,
            }),
            sample,
        }
    }

    fn lock(&self) -> MutexGuard<'_, SourceParseSnapshot> {
        match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => {
                let mut state = poisoned.into_inner();
                state.overflow = true;
                state
            }
        }
    }

    pub(crate) fn snapshot(&self) -> SourceParseSnapshot {
        *self.lock()
    }

    pub(crate) fn admit(&self, domain: SourceParseDomain, source_bytes: usize) -> Option<usize> {
        let mut state = self.lock();
        let index = domain as usize;
        let Some(attempt) = state.admitted[index].checked_add(state.quota_omitted[index]) else {
            state.overflow = true;
            return None;
        };
        let omitted = if source_bytes < MIN_SOURCE_BYTES[index] {
            Some(&mut state.small_omitted[index])
        } else if state.admitted[index] >= LIMITS[index] {
            Some(&mut state.quota_omitted[index])
        } else {
            None
        };
        if let Some(omitted) = omitted {
            if let Some(next) = omitted.checked_add(1) {
                *omitted = next;
            } else {
                state.overflow = true;
            }
            return None;
        }
        state.admitted[index] += 1;
        Some(attempt)
    }

    fn append(&self, mut record: SourceParseRecord) {
        // Independent atomic loads happen outside the scalar recorder lock.
        record.sample = (self.sample)();
        let mut state = self.lock();
        if state.len == RECORDS {
            state.overflow = true;
            return;
        }
        record.ordinal = state.len;
        let ordinal = state.len;
        state.records[ordinal] = record;
        state.len += 1;
    }
}

/// Mutable phase state prevents simultaneous calls on one ticket; no AST/source is retained.
pub(crate) struct SourceParseTicket {
    observer: Arc<ModuleArenaObserver>,
    domain: SourceParseDomain,
    attempt: usize,
    source_bytes: usize,
    phase: u8,
    disposition: ModuleArenaDisposition,
}

impl SourceParseTicket {
    pub(crate) fn new(
        observer: Arc<ModuleArenaObserver>,
        domain: SourceParseDomain,
        attempt: usize,
        source_bytes: usize,
    ) -> Self {
        let mut ticket = Self {
            observer,
            domain,
            attempt,
            source_bytes,
            phase: 0,
            disposition: ModuleArenaDisposition::Unknown,
        };
        ticket.observe(SourceParsePhase::BeforeParse);
        ticket
    }

    fn observe(&mut self, phase: SourceParsePhase) {
        if self.phase != phase as u8
            || phase == SourceParsePhase::AfterScratchDrop
                && !matches!(
                    self.domain,
                    SourceParseDomain::RootDiscovery | SourceParseDomain::ExternalBzlDiscovery
                )
        {
            return;
        }
        self.phase += 1;
        self.observer
            .source_parse
            .as_ref()
            .unwrap()
            .append(SourceParseRecord {
                domain: self.domain,
                attempt: self.attempt,
                source_bytes: self.source_bytes,
                phase,
                disposition: self.disposition,
                ..SourceParseRecord::EMPTY
            });
    }

    pub(crate) fn after_parse(&mut self, success: bool) {
        if self.phase == 1 {
            self.disposition = if success {
                ModuleArenaDisposition::Success
            } else {
                ModuleArenaDisposition::Error
            };
            self.observe(SourceParsePhase::AfterParse);
        }
    }

    pub(crate) fn after_scratch_drop(&mut self) {
        self.observe(SourceParsePhase::AfterScratchDrop);
    }
}

#[cfg(test)]
pub(crate) fn check_source_parse_observation() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    fn sample() -> SourceParseAllocationSample {
        let ordinal = CALLS.fetch_add(1, Ordering::Relaxed);
        SourceParseAllocationSample {
            rust_live_bytes: ordinal,
            rust_observed_peak_bytes: 1000,
            align1_live_bytes: 0,
            valid: true,
        }
    }
    assert!(std::mem::size_of::<SourceParseRecord>() <= 64);
    assert!(
        std::mem::size_of::<ModuleArenaObserver>() + std::mem::size_of::<SourceParseRecorder>()
            <= 32 * 1024
    );
    let start = CALLS.load(Ordering::Relaxed);
    let default = Arc::new(ModuleArenaObserver::new());
    assert!(
        default
            .admit_source_parse(SourceParseDomain::RootDiscovery, 16384)
            .is_none()
    );
    assert!(default.source_parse_snapshot().is_none());
    assert_eq!(CALLS.load(Ordering::Relaxed), start);
    let observer = Arc::new(ModuleArenaObserver::with_source_parse_sampler(sample));
    assert!(
        observer
            .admit_source_parse(SourceParseDomain::RootDiscovery, 16383)
            .is_none()
    );
    let mut discovery = observer
        .admit_source_parse(SourceParseDomain::RootDiscovery, 16384)
        .unwrap();
    discovery.after_scratch_drop(); // Out of order: no row/callback.
    discovery.after_parse(false);
    discovery.after_parse(true); // Duplicate cannot change the recorded error disposition.
    discovery.after_scratch_drop();
    discovery.after_scratch_drop();
    let mut evaluation = observer
        .admit_source_parse(SourceParseDomain::RootBuildEvaluation, 16384)
        .unwrap();
    evaluation.after_parse(true);
    evaluation.after_scratch_drop(); // Evaluation transfers AST; it never claims scratch drop.
    let unfinished = observer
        .admit_source_parse(SourceParseDomain::RootDiscovery, 16384)
        .unwrap();
    let snapshot = observer.source_parse_snapshot().unwrap();
    assert_eq!(snapshot.len, 6);
    assert_eq!(CALLS.load(Ordering::Relaxed) - start, 6);
    assert_eq!(snapshot.small_omitted, [1, 0, 0, 0, 0]);
    assert_eq!(snapshot.records[0].attempt, 0);
    assert_eq!(
        snapshot.records[2].phase,
        SourceParsePhase::AfterScratchDrop
    );
    assert_eq!(
        snapshot.records[2].disposition,
        ModuleArenaDisposition::Error
    );
    assert_eq!(snapshot.records[4].phase, SourceParsePhase::AfterParse);
    assert_eq!(
        snapshot.records[4].disposition,
        ModuleArenaDisposition::Success
    );
    for domain in [
        SourceParseDomain::RootDiscovery,
        SourceParseDomain::RootBuildEvaluation,
        SourceParseDomain::RepositoryBuildEvaluation,
    ] {
        let admitted = observer.source_parse_snapshot().unwrap().admitted[domain as usize];
        for attempt in admitted..LIMITS[domain as usize] {
            let ticket = observer.admit_source_parse(domain, 16384).unwrap();
            assert_eq!(ticket.attempt, attempt);
        }
        let calls = CALLS.load(Ordering::Relaxed);
        assert!(observer.admit_source_parse(domain, 16384).is_none());
        assert_eq!(CALLS.load(Ordering::Relaxed), calls);
    }
    let snapshot = observer.source_parse_snapshot().unwrap();
    assert_eq!(snapshot.admitted, [8, 8, 16, 0, 0]);
    assert_eq!(snapshot.quota_omitted, [1, 1, 1, 0, 0]);
    assert!(!snapshot.overflow);
    for (ordinal, row) in snapshot.records[..snapshot.len].iter().enumerate() {
        assert_eq!(row.ordinal, ordinal);
        assert_eq!(row.source_bytes, 16384);
    }
    let other = Arc::new(ModuleArenaObserver::with_source_parse_sampler(sample));
    assert_eq!(other.source_parse_snapshot().unwrap().len, 0);
    let invalid = Arc::new(ModuleArenaObserver::with_source_parse_sampler(|| {
        SourceParseRecord::EMPTY.sample
    }));
    let invalid_ticket = invalid
        .admit_source_parse(SourceParseDomain::RootDiscovery, 16384)
        .unwrap();
    assert!(
        !invalid.source_parse_snapshot().unwrap().records[0]
            .sample
            .valid
    );
    drop(invalid_ticket);
    other.source_parse.as_ref().unwrap().lock().small_omitted[0] = usize::MAX;
    assert!(
        other
            .admit_source_parse(SourceParseDomain::RootDiscovery, 1)
            .is_none()
    );
    assert!(other.source_parse_snapshot().unwrap().overflow);
    let eligible_overflow = Arc::new(ModuleArenaObserver::with_source_parse_sampler(sample));
    eligible_overflow
        .source_parse
        .as_ref()
        .unwrap()
        .lock()
        .quota_omitted[0] = usize::MAX;
    let mut ticket = eligible_overflow
        .admit_source_parse(SourceParseDomain::RootDiscovery, 16384)
        .unwrap();
    ticket.after_parse(true);
    ticket.after_scratch_drop();
    assert!(
        eligible_overflow
            .admit_source_parse(SourceParseDomain::RootDiscovery, 16384)
            .is_none()
    );
    assert!(eligible_overflow.source_parse_snapshot().unwrap().overflow);
    drop(discovery);
    drop(evaluation);
    let weak = Arc::downgrade(&observer);
    drop(observer);
    assert!(weak.upgrade().is_some());
    drop(unfinished);
    assert!(weak.upgrade().is_none());
    check_external_source_parse(sample, &CALLS);
}

#[cfg(test)]
fn check_external_source_parse(
    sample: fn() -> SourceParseAllocationSample,
    calls: &std::sync::atomic::AtomicUsize,
) {
    use std::sync::atomic::Ordering;
    let observer = Arc::new(ModuleArenaObserver::with_source_parse_sampler(sample));
    let start = calls.load(Ordering::Relaxed);
    for domain in [
        SourceParseDomain::ExternalBzlDiscovery,
        SourceParseDomain::ExternalBzlEvaluation,
    ] {
        assert!(observer.admit_source_parse(domain, 1048575).is_none());
        for (attempt, success) in [true, false].into_iter().enumerate() {
            let mut ticket = observer.admit_source_parse(domain, 1048576).unwrap();
            assert_eq!(ticket.attempt, attempt);
            ticket.after_scratch_drop(); // No callback before a parse result.
            ticket.after_parse(success);
            ticket.after_parse(!success); // A duplicate cannot replace the result.
            ticket.after_scratch_drop();
            ticket.after_scratch_drop();
        }
        assert!(observer.admit_source_parse(domain, 1048576).is_none());
    }
    let snapshot = observer.source_parse_snapshot().unwrap();
    assert_eq!(snapshot.admitted, [0, 0, 0, 2, 2]);
    assert_eq!(snapshot.small_omitted, [0, 0, 0, 1, 1]);
    assert_eq!(snapshot.quota_omitted, [0, 0, 0, 1, 1]);
    assert_eq!(snapshot.len, 10); // Two discoveries*3 and two evaluations*2.
    assert_eq!(calls.load(Ordering::Relaxed) - start, 10);
    assert_eq!(
        snapshot.records[2].phase,
        SourceParsePhase::AfterScratchDrop
    );
    assert_eq!(
        snapshot.records[2].disposition,
        ModuleArenaDisposition::Success
    );
    assert_eq!(
        snapshot.records[5].disposition,
        ModuleArenaDisposition::Error
    );
    assert!(
        snapshot.records[6..10]
            .iter()
            .all(|r| r.phase != SourceParsePhase::AfterScratchDrop)
    );
    let maximum = Arc::new(ModuleArenaObserver::with_source_parse_sampler(sample));
    for domain in [
        SourceParseDomain::RootDiscovery,
        SourceParseDomain::RootBuildEvaluation,
        SourceParseDomain::RepositoryBuildEvaluation,
        SourceParseDomain::ExternalBzlDiscovery,
        SourceParseDomain::ExternalBzlEvaluation,
    ] {
        for _ in 0..LIMITS[domain as usize] {
            let mut ticket = maximum
                .admit_source_parse(domain, MIN_SOURCE_BYTES[domain as usize])
                .unwrap();
            ticket.after_parse(true);
            ticket.after_scratch_drop();
        }
    }
    let snapshot = maximum.source_parse_snapshot().unwrap();
    assert_eq!(snapshot.admitted, LIMITS);
    assert_eq!(snapshot.len, 82);
    assert!(!snapshot.overflow);
    let incomplete = Arc::new(ModuleArenaObserver::with_source_parse_sampler(sample));
    let discovery = incomplete
        .admit_source_parse(SourceParseDomain::ExternalBzlDiscovery, 1048576)
        .unwrap();
    let evaluation = incomplete
        .admit_source_parse(SourceParseDomain::ExternalBzlEvaluation, 1048576)
        .unwrap();
    let weak = Arc::downgrade(&incomplete);
    drop(discovery);
    assert_eq!(incomplete.source_parse_snapshot().unwrap().len, 2);
    drop(incomplete);
    assert_eq!(
        weak.upgrade().unwrap().source_parse_snapshot().unwrap().len,
        2
    );
    drop(evaluation);
    assert!(weak.upgrade().is_none());
}
