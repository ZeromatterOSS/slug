//! Request-local, bounded own-arena observations; never retained-memory accounting.
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use dice::DiceComputations;
use starlark::environment::FrozenModule;
use starlark::environment::Module;

use crate::source_parse_observation::SourceParseAllocationSample;
use crate::source_parse_observation::SourceParseDomain;
use crate::source_parse_observation::SourceParseRecorder;
use crate::source_parse_observation::SourceParseSnapshot;
use crate::source_parse_observation::SourceParseTicket;

const LIMITS: [usize; 4] = [8, 32, 8, 16];
const OFFSETS: [usize; 4] = [0, 8, 40, 48];
const RECORDS: usize = 192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ModuleArenaDomain {
    HostBzl = 0,
    ExternalBzl = 1,
    RootBuild = 2,
    RepositoryBuild = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ModuleArenaPhase {
    BeforeEval = 0,
    AfterEval = 1,
    AfterFreeze = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ModuleArenaDisposition {
    Unknown = 0,
    Success = 1,
    Error = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleArenaRecord {
    pub ordinal: usize,
    pub domain: ModuleArenaDomain,
    /// Per-domain offered ordinal, including sampling holes; not a storage index.
    pub attempt: usize,
    pub phase: ModuleArenaPhase,
    pub disposition: ModuleArenaDisposition,
    pub mutable_present: bool,
    pub mutable_allocated: usize,
    pub mutable_available: usize,
    pub frozen_allocated: usize,
    pub frozen_available: usize,
}

impl ModuleArenaRecord {
    const EMPTY: Self = Self {
        ordinal: 0,
        domain: ModuleArenaDomain::HostBzl,
        attempt: 0,
        phase: ModuleArenaPhase::BeforeEval,
        disposition: ModuleArenaDisposition::Unknown,
        mutable_present: false,
        mutable_allocated: 0,
        mutable_available: 0,
        frozen_allocated: 0,
        frozen_available: 0,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleArenaSnapshot {
    pub records: [ModuleArenaRecord; RECORDS],
    pub len: usize,
    pub admitted: [usize; 4],
    pub omitted: [usize; 4],
    pub overflow: bool,
}

#[derive(Debug)]
struct State {
    snapshot: ModuleArenaSnapshot,
    phases: [u8; 64],
}

/// Stores only scalar observations. It owns no runtime, source, value or heap.
#[derive(Debug)]
pub struct ModuleArenaObserver {
    state: Mutex<State>,
    pub(crate) source_parse: Option<Box<SourceParseRecorder>>,
}

impl Default for ModuleArenaObserver {
    fn default() -> Self {
        Self::new()
    }
}

impl ModuleArenaObserver {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State {
                snapshot: ModuleArenaSnapshot {
                    records: [ModuleArenaRecord::EMPTY; RECORDS],
                    len: 0,
                    admitted: [0; 4],
                    omitted: [0; 4],
                    overflow: false,
                },
                phases: [0; 64],
            }),
            source_parse: None,
        }
    }

    /// Explicit diagnostic installation; default observers have no parse recorder/callback.
    /// The caller must supply a trusted scalar-only snapshot function: no allocation,
    /// IO, recorder locking or panic. A function pointer alone does not enforce this.
    pub fn with_source_parse_sampler(sample: fn() -> SourceParseAllocationSample) -> Self {
        let mut observer = Self::new();
        observer.source_parse = Some(Box::new(SourceParseRecorder::new(sample)));
        observer
    }

    pub fn source_parse_snapshot(&self) -> Option<SourceParseSnapshot> {
        self.source_parse
            .as_ref()
            .map(|recorder| recorder.snapshot())
    }

    pub(crate) fn admit_source_parse(
        self: &Arc<Self>,
        domain: SourceParseDomain,
        source_bytes: usize,
    ) -> Option<SourceParseTicket> {
        let attempt = self.source_parse.as_ref()?.admit(domain, source_bytes)?;
        Some(SourceParseTicket::new(
            self.clone(),
            domain,
            attempt,
            source_bytes,
        ))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => {
                let mut state = poisoned.into_inner();
                state.snapshot.overflow = true;
                state
            }
        }
    }

    pub fn snapshot(&self) -> ModuleArenaSnapshot {
        self.lock().snapshot
    }

    pub(crate) fn from_context(ctx: &DiceComputations<'_>) -> Option<Arc<Self>> {
        ctx.per_transaction_data()
            .data
            .get_opt::<Arc<Self>>()
            .cloned()
    }

    pub(crate) fn admit(self: &Arc<Self>, domain: ModuleArenaDomain) -> Option<ModuleArenaTicket> {
        let index = domain as usize;
        let mut state = self.lock();
        let slot = state.snapshot.admitted[index];
        let Some(attempt) = slot.checked_add(state.snapshot.omitted[index]) else {
            state.snapshot.overflow = true;
            return None;
        };
        let selected = match domain {
            ModuleArenaDomain::HostBzl | ModuleArenaDomain::RootBuild => attempt < 8,
            ModuleArenaDomain::ExternalBzl => {
                attempt < 16 || (32..=512).contains(&attempt) && attempt % 32 == 0
            }
            ModuleArenaDomain::RepositoryBuild => {
                attempt < 8 || (16..=72).contains(&attempt) && attempt % 8 == 0
            }
        };
        if slot >= LIMITS[index] || !selected {
            let omitted = &mut state.snapshot.omitted[index];
            if let Some(next) = omitted.checked_add(1) {
                *omitted = next;
            } else {
                state.snapshot.overflow = true;
            }
            return None;
        }
        state.snapshot.admitted[index] += 1;
        Some(ModuleArenaTicket {
            observer: self.clone(),
            domain,
            attempt,
            slot,
        })
    }
}

/// A complete attempt's quota, retaining only its request observer.
pub(crate) struct ModuleArenaTicket {
    observer: Arc<ModuleArenaObserver>,
    domain: ModuleArenaDomain,
    attempt: usize,
    slot: usize,
}

impl ModuleArenaTicket {
    fn reserve_phase(&self, phase: ModuleArenaPhase) -> bool {
        if phase == ModuleArenaPhase::AfterFreeze
            && matches!(
                self.domain,
                ModuleArenaDomain::RootBuild | ModuleArenaDomain::RepositoryBuild
            )
        {
            return false;
        }
        let mut state = self.observer.lock();
        let slot = OFFSETS[self.domain as usize] + self.slot;
        let expected = match phase {
            ModuleArenaPhase::BeforeEval => 0,
            ModuleArenaPhase::AfterEval => 1,
            ModuleArenaPhase::AfterFreeze => 3,
        };
        if state.phases[slot] != expected {
            return false;
        }
        if state.snapshot.len == RECORDS {
            state.snapshot.overflow = true;
            return false;
        }
        // Reserve phase once; no lock crosses the ensuing arena reads.
        state.phases[slot] = expected | 0x80;
        true
    }

    fn append(&self, mut record: ModuleArenaRecord) {
        let mut state = self.observer.lock();
        let slot = OFFSETS[self.domain as usize] + self.slot;
        state.phases[slot] = (state.phases[slot] & 0x7f) | (1 << record.phase as u8);
        let next = state.snapshot.len;
        if next == RECORDS {
            state.snapshot.overflow = true;
            return;
        }
        record.ordinal = next;
        state.snapshot.records[next] = record;
        state.snapshot.len = next + 1;
    }

    pub(crate) fn observe_module(
        &self,
        module: &Module,
        phase: ModuleArenaPhase,
        disposition: ModuleArenaDisposition,
    ) {
        if phase == ModuleArenaPhase::AfterFreeze || !self.reserve_phase(phase) {
            return;
        }
        let record = ModuleArenaRecord {
            domain: self.domain,
            attempt: self.attempt,
            phase,
            disposition,
            mutable_present: true,
            mutable_allocated: module.heap().allocated_bytes(),
            mutable_available: module.heap().available_bytes(),
            frozen_allocated: module.frozen_heap().allocated_bytes(),
            frozen_available: module.frozen_heap().available_bytes(),
            ..ModuleArenaRecord::EMPTY
        };
        self.append(record);
    }

    pub(crate) fn observe_frozen(&self, module: &FrozenModule) {
        if !self.reserve_phase(ModuleArenaPhase::AfterFreeze) {
            return;
        }
        let record = ModuleArenaRecord {
            domain: self.domain,
            attempt: self.attempt,
            phase: ModuleArenaPhase::AfterFreeze,
            disposition: ModuleArenaDisposition::Success,
            frozen_allocated: module.frozen_heap().allocated_bytes(),
            frozen_available: module.frozen_heap().available_bytes(),
            ..ModuleArenaRecord::EMPTY
        };
        self.append(record);
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::task::Poll;

    use allocative::Allocative;
    use async_trait::async_trait;
    use dice::DetectCycles;
    use dice::Dice;
    use dice::Key;
    use dice::UserComputationData;
    use dice_futures::cancellation::CancellationContext;
    use tokio::sync::Semaphore;

    use super::*;

    #[test]
    fn bounded_phase_records_are_scalar_and_domain_local() {
        crate::source_parse_observation::check_source_parse_observation();
        assert!(std::mem::size_of::<ModuleArenaRecord>() <= 64);
        assert!(std::mem::size_of::<State>() <= 16 * 1024);
        assert!(std::mem::size_of::<ModuleArenaObserver>() <= 16 * 1024);
        let observer = Arc::new(ModuleArenaObserver::new());
        let unfinished = observer.admit(ModuleArenaDomain::HostBzl).unwrap();
        let external = observer.admit(ModuleArenaDomain::ExternalBzl).unwrap();
        let child = Module::new();
        child.set(
            "payload",
            child.heap().alloc("independent borrowed child storage"),
        );
        let child = child.freeze().unwrap();
        let module = Module::new();
        module.import_public_symbols(&child);
        let expected_mutable = module.heap().allocated_bytes();
        let expected_frozen = module.frozen_heap().allocated_bytes();
        external.observe_module(
            &module,
            ModuleArenaPhase::BeforeEval,
            ModuleArenaDisposition::Unknown,
        );
        external.observe_module(
            &module,
            ModuleArenaPhase::AfterEval,
            ModuleArenaDisposition::Success,
        );
        let frozen = module.freeze().unwrap();
        external.observe_frozen(&frozen);
        let build = observer.admit(ModuleArenaDomain::RootBuild).unwrap();
        let failed = Module::new();
        build.observe_module(
            &failed,
            ModuleArenaPhase::BeforeEval,
            ModuleArenaDisposition::Unknown,
        );
        build.observe_module(
            &failed,
            ModuleArenaPhase::AfterEval,
            ModuleArenaDisposition::Error,
        );
        build.observe_frozen(&frozen); // BUILD never reports a freeze.
        let snapshot = observer.snapshot();
        assert_eq!(snapshot.len, 5); // An unfinished earlier group creates no dense hole.
        assert_eq!(snapshot.admitted, [1, 1, 1, 0]);
        assert_eq!(snapshot.records[0].domain, ModuleArenaDomain::ExternalBzl);
        assert_eq!(snapshot.records[0].mutable_allocated, expected_mutable);
        assert_eq!(snapshot.records[0].frozen_allocated, expected_frozen);
        assert_eq!(
            snapshot.records[2].frozen_allocated,
            frozen.frozen_heap().allocated_bytes()
        );
        assert!(!snapshot.records[2].mutable_present);
        assert_eq!(
            snapshot.records[4].disposition,
            ModuleArenaDisposition::Error
        );
        for (ordinal, record) in snapshot.records[..snapshot.len].iter().enumerate() {
            assert_eq!(record.ordinal, ordinal);
        }
        drop(unfinished);
        for domain in [
            ModuleArenaDomain::HostBzl,
            ModuleArenaDomain::ExternalBzl,
            ModuleArenaDomain::RootBuild,
            ModuleArenaDomain::RepositoryBuild,
        ] {
            let index = domain as usize;
            let initial = observer.snapshot().admitted[index];
            let expected: Vec<usize> = match domain {
                ModuleArenaDomain::HostBzl | ModuleArenaDomain::RootBuild => (0..8).collect(),
                ModuleArenaDomain::ExternalBzl => (0..16)
                    .chain([
                        32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448, 480, 512,
                    ])
                    .collect(),
                ModuleArenaDomain::RepositoryBuild => {
                    (0..8).chain([16, 24, 32, 40, 48, 56, 64, 72]).collect()
                }
            };
            let mut admitted = expected[..initial].to_vec();
            for offered in initial..513 {
                let Some(ticket) = observer.admit(domain) else {
                    assert!(!expected.contains(&offered));
                    continue;
                };
                assert_eq!(ticket.attempt, offered);
                assert_eq!(ticket.slot, admitted.len());
                admitted.push(offered);
                let module = Module::new();
                module.set(
                    "payload",
                    module.heap().alloc("independent sampled storage"),
                );
                let mutable = module.heap().allocated_bytes();
                let frozen = module.frozen_heap().allocated_bytes();
                let row = observer.snapshot().len;
                ticket.observe_module(
                    &module,
                    ModuleArenaPhase::BeforeEval,
                    ModuleArenaDisposition::Unknown,
                );
                ticket.observe_module(
                    &module,
                    ModuleArenaPhase::AfterEval,
                    ModuleArenaDisposition::Success,
                );
                let snapshot = observer.snapshot();
                assert_eq!(snapshot.len, row + 2);
                assert_eq!(snapshot.records[row].phase, ModuleArenaPhase::BeforeEval);
                assert_eq!(snapshot.records[row + 1].phase, ModuleArenaPhase::AfterEval);
                assert_eq!(snapshot.records[row + 1].attempt, offered);
                assert_eq!(snapshot.records[row + 1].mutable_allocated, mutable);
                assert_eq!(snapshot.records[row + 1].frozen_allocated, frozen);
                assert_eq!(snapshot.records[row].attempt, offered);
                assert_eq!(snapshot.records[row].domain, domain);
                assert_eq!(snapshot.records[row].mutable_allocated, mutable);
                assert_eq!(snapshot.records[row].frozen_allocated, frozen);
                if matches!(
                    domain,
                    ModuleArenaDomain::HostBzl | ModuleArenaDomain::ExternalBzl
                ) {
                    let module = module.freeze().unwrap();
                    ticket.observe_frozen(&module);
                    assert_eq!(observer.snapshot().len, row + 3);
                    assert_eq!(
                        observer.snapshot().records[row + 2].phase,
                        ModuleArenaPhase::AfterFreeze
                    );
                    assert_eq!(
                        observer.snapshot().records[row + 2].frozen_allocated,
                        module.frozen_heap().allocated_bytes()
                    );
                }
            }
            assert_eq!(admitted, expected);
        }
        assert_eq!(observer.snapshot().admitted, LIMITS);
        assert_eq!(observer.snapshot().omitted, [505, 481, 505, 497]);
        let snapshot = observer.snapshot();
        assert!(!snapshot.overflow);
        assert_eq!(snapshot.len, 165); // All quotas observed, except the original unfinished Host ticket.
        assert!(snapshot.len <= RECORDS);
        for (ordinal, record) in snapshot.records[..snapshot.len].iter().enumerate() {
            assert_eq!(record.ordinal, ordinal);
        }
        assert!(snapshot.records[..snapshot.len].iter().any(|record| {
            record.domain == ModuleArenaDomain::ExternalBzl
                && record.attempt == 512
                && record.phase == ModuleArenaPhase::AfterFreeze
        }));
        let before = observer.snapshot();
        external.observe_module(
            &failed,
            ModuleArenaPhase::BeforeEval,
            ModuleArenaDisposition::Unknown,
        );
        assert_eq!(observer.snapshot(), before); // Duplicate phase refuses before getters.
        observer.lock().snapshot.omitted[3] = usize::MAX;
        assert!(observer.admit(ModuleArenaDomain::RepositoryBuild).is_none());
        assert_eq!(observer.snapshot().omitted[3], usize::MAX);
        assert!(observer.snapshot().overflow);
        let increment_overflow = Arc::new(ModuleArenaObserver::new());
        increment_overflow.lock().snapshot.omitted[0] = usize::MAX;
        assert!(
            increment_overflow
                .admit(ModuleArenaDomain::HostBzl)
                .is_none()
        );
        assert_eq!(increment_overflow.snapshot().omitted[0], usize::MAX);
        assert_eq!(increment_overflow.snapshot().admitted[0], 0);
        assert!(increment_overflow.snapshot().overflow);
        drop(external);
        drop(build);
        drop(frozen);
        drop(child);
        let weak = Arc::downgrade(&observer);
        drop(observer);
        assert!(weak.upgrade().is_none());
    }

    struct Gate {
        started: Semaphore,
        release: Semaphore,
        calls: AtomicUsize,
        finished: AtomicBool,
    }

    impl Gate {
        fn new(released: bool) -> Arc<Self> {
            Arc::new(Self {
                started: Semaphore::new(0),
                release: Semaphore::new(usize::from(released)),
                calls: AtomicUsize::new(0),
                finished: AtomicBool::new(false),
            })
        }
    }

    struct Finished(Arc<Gate>);
    impl Drop for Finished {
        fn drop(&mut self) {
            self.0.finished.store(true, Ordering::SeqCst);
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
    struct ControlledKey(usize);
    impl std::fmt::Display for ControlledKey {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "arena-test:{}", self.0)
        }
    }

    #[async_trait]
    impl Key for ControlledKey {
        type Value = usize;
        async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> usize {
            let gate = ctx
                .per_transaction_data()
                .data
                .get::<Arc<Gate>>()
                .unwrap()
                .clone();
            let _finished = Finished(gate.clone());
            gate.calls.fetch_add(1, Ordering::SeqCst);
            let observer = ModuleArenaObserver::from_context(ctx);
            let ticket = observer
                .as_ref()
                .and_then(|o| o.admit(ModuleArenaDomain::HostBzl));
            // End the real Module owner before awaiting the controlled worker gate.
            {
                let module = Module::new();
                if let Some(ticket) = &ticket {
                    ticket.observe_module(
                        &module,
                        ModuleArenaPhase::BeforeEval,
                        ModuleArenaDisposition::Unknown,
                    );
                }
            }
            gate.started.add_permits(1);
            gate.release.acquire().await.unwrap().forget();
            let module = Module::new();
            if let Some(ticket) = &ticket {
                ticket.observe_module(
                    &module,
                    ModuleArenaPhase::AfterEval,
                    ModuleArenaDisposition::Success,
                );
                ticket.observe_frozen(&module.freeze().unwrap());
            }
            self.0
        }
        fn equality(x: &usize, y: &usize) -> bool {
            x == y
        }
    }

    fn userdata(
        observer: Option<&Arc<ModuleArenaObserver>>,
        gate: &Arc<Gate>,
    ) -> UserComputationData {
        let mut data = UserComputationData::default();
        if let Some(observer) = observer {
            data.data.set(observer.clone());
        }
        data.data.set(gate.clone());
        data
    }

    #[tokio::test]
    async fn request_userdata_omits_cached_coalesced_and_cancelled_work() {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let first_observer = Arc::new(ModuleArenaObserver::new());
        let other_observer = Arc::new(ModuleArenaObserver::new());
        let gate = Gate::new(false);
        let other_gate = Gate::new(false);
        let mut first_tx = dice
            .updater_with_data(userdata(Some(&first_observer), &gate))
            .commit()
            .await;
        let mut other_tx = dice
            .updater_with_data(userdata(Some(&other_observer), &other_gate))
            .existing_state()
            .await;
        assert_eq!(first_tx.live_context_id(), other_tx.live_context_id());
        let key = ControlledKey(1);
        let mut first = Box::pin(first_tx.compute(&key));
        tokio::select! {
            result = &mut first => panic!("controlled key completed before release: {result:?}"),
            started = gate.started.acquire() => started.unwrap().forget(),
        }
        // A separate engine can finish while the first request remains suspended.
        let isolated = Dice::builder().build(DetectCycles::Enabled);
        let isolated_observer = Arc::new(ModuleArenaObserver::new());
        let isolated_gate = Gate::new(true);
        let mut isolated_tx = isolated
            .updater_with_data(userdata(Some(&isolated_observer), &isolated_gate))
            .commit()
            .await;
        assert_eq!(isolated_tx.compute(&key).await.unwrap(), 1);
        assert_eq!(isolated_observer.snapshot().len, 3);
        assert_eq!(first_observer.snapshot().len, 1);
        assert_eq!(other_observer.snapshot().len, 0);
        drop(isolated_tx);
        isolated.wait_for_idle().await;
        let isolated_weak = Arc::downgrade(&isolated_observer);
        drop(isolated_observer);
        assert!(isolated_weak.upgrade().is_none());
        let mut other = Box::pin(other_tx.compute(&key));
        std::future::poll_fn(|cx| {
            assert!(other.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        gate.release.add_permits(1);
        let (a, b) = tokio::join!(first, other);
        assert_eq!((a.unwrap(), b.unwrap()), (1, 1));
        assert_eq!(gate.calls.load(Ordering::SeqCst), 1);
        assert_eq!(other_gate.calls.load(Ordering::SeqCst), 0);
        assert_eq!(first_observer.snapshot().len, 3);
        assert_eq!(other_observer.snapshot().len, 0);
        assert_eq!(other_tx.compute(&key).await.unwrap(), 1); // Warm hit does not broadcast.
        assert_eq!(other_observer.snapshot().len, 0);
        drop(first_tx);
        drop(other_tx);
        dice.wait_for_idle().await;
        let weak = Arc::downgrade(&first_observer);
        drop(first_observer);
        assert!(weak.upgrade().is_none());

        let independent = Dice::builder().build(DetectCycles::Enabled);
        let fresh_gate = Gate::new(true);
        let mut tx = independent
            .updater_with_data(userdata(Some(&other_observer), &fresh_gate))
            .commit()
            .await;
        assert_eq!(tx.compute(&key).await.unwrap(), 1);
        assert_eq!(other_observer.snapshot().len, 3); // Independent engine owns a fresh bank.
        drop(tx);
        independent.wait_for_idle().await;
        let no_observer_gate = Gate::new(true);
        let mut tx = independent
            .updater_with_data(userdata(None, &no_observer_gate))
            .commit()
            .await;
        assert_eq!(tx.compute(&ControlledKey(2)).await.unwrap(), 2);
        assert_eq!(other_observer.snapshot().len, 3);
        drop(tx);
        independent.wait_for_idle().await;

        let cancelled_observer = Arc::new(ModuleArenaObserver::new());
        let cancelled_gate = Gate::new(false);
        let mut tx = independent
            .updater_with_data(userdata(Some(&cancelled_observer), &cancelled_gate))
            .commit()
            .await;
        let cancel_key = ControlledKey(3);
        let mut pending = Box::pin(tx.compute(&cancel_key));
        tokio::select! {
            result = &mut pending => panic!("cancelled key completed before release: {result:?}"),
            started = cancelled_gate.started.acquire() => started.unwrap().forget(),
        }
        assert_eq!(cancelled_observer.snapshot().len, 1);
        let weak = Arc::downgrade(&cancelled_observer);
        drop(pending);
        drop(tx);
        drop(cancelled_observer);
        independent.wait_for_idle().await;
        assert!(cancelled_gate.finished.load(Ordering::SeqCst));
        assert!(weak.upgrade().is_none());
    }
}
