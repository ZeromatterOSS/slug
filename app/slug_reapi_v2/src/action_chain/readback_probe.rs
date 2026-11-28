//! Detached attribution for one real remote staging ordinal.
use std::collections::BTreeSet;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Instant;

use slug_core_v2::runtime::source_admission_receipt::ReadbackProbeReceipt;
use slug_core_v2::runtime::source_admission_receipt::readback_probe_enabled;
use slug_reapi_cache_v2::cache_client::ReadbackProbe;

use super::*;

pub(super) fn next_session() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if !readback_probe_enabled() {
        return 0;
    }
    NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .unwrap_or(0)
}

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Bind = 0,
    FindMissing = 1,
    Upload = 2,
    ReaderDrain = 3,
    Readback = 4,
}

struct Read {
    route: usize,
    digest: ReapiDigest,
    probe: ReadbackProbe,
}

pub(super) struct StageProbe {
    receipt: ReadbackProbeReceipt,
    scope: u64,
    scope_left_us: u128,
    session: u64,
    ordinal: usize,
    status: &'static str,
    phase: Phase,
    phase_started: Instant,
    stage_ns: [u128; 5],
    action: Option<ReapiDigest>,
    required: [[u128; 2]; 2],
    required_sha256: String,
    missing: usize,
    uploaded: [u128; 2],
    reads: [[u128; 5]; 2],
    read_ns: [[u128; 4]; 2],
    active: Option<Read>,
}

impl StageProbe {
    pub(super) fn begin(session: &ActionChainReapiSession, ordinal: usize) -> Option<Self> {
        if session.probe_session == 0
            || !matches!(
                session.templates.get(ordinal),
                Some(Template::Spawn { .. } | Template::Write(_))
            )
        {
            return None;
        }
        let (scope, scope_left_us) = session.inputs.readback_probe_scope()?;
        if scope == 0 {
            return None;
        }
        Some(Self {
            receipt: ReadbackProbeReceipt::reserve()?,
            scope,
            scope_left_us,
            session: session.probe_session,
            ordinal,
            status: "cancelled",
            phase: Phase::Bind,
            phase_started: Instant::now(),
            stage_ns: [0; 5],
            action: None,
            required: [[0; 2]; 2],
            required_sha256: String::new(),
            missing: 0,
            uploaded: [0; 2],
            reads: [[0; 5]; 2],
            read_ns: [[0; 4]; 2],
            active: None,
        })
    }

    pub(super) fn enter(&mut self, phase: Phase) {
        let now = Instant::now();
        self.stage_ns[self.phase as usize] += (now - self.phase_started).as_nanos();
        self.phase = phase;
        self.phase_started = now;
    }

    pub(super) fn plan(
        &mut self,
        action: &ReapiDigest,
        required: &BTreeSet<ReapiDigest>,
        cache: &CacheClient,
    ) {
        self.action = Some(action.clone());
        (self.required, self.required_sha256) = cache.readback_probe_plan(required);
        self.enter(Phase::FindMissing);
    }

    pub(super) fn missing(&mut self, count: usize) {
        self.missing = count;
        self.enter(Phase::Upload);
    }

    pub(super) fn uploaded(&mut self, digest: &ReapiDigest) {
        self.uploaded[0] += 1;
        self.uploaded[1] += u128::from(digest.size_bytes());
    }

    pub(super) async fn read(
        &mut self,
        cache: &CacheClient,
        digest: &ReapiDigest,
    ) -> Result<(), slug_reapi_cache_v2::CacheError> {
        let route = cache.readback_probe_route(digest);
        self.reads[route][0] += 1;
        self.reads[route][1] += u128::from(digest.size_bytes());
        let active = self.active.insert(Read {
            route,
            digest: digest.clone(),
            probe: ReadbackProbe::default(),
        });
        cache
            .read_blob_verified_profiled(digest, &mut active.probe)
            .await?;
        let read = self.active.take().expect("verified read has its receipt");
        self.reads[route][2] += 1;
        self.reads[route][3] += u128::from(digest.size_bytes());
        self.absorb(&read);
        Ok(())
    }

    fn absorb(&mut self, read: &Read) -> (u64, Option<&'static str>) {
        let (bytes, ns, waiting) = read.probe.totals();
        self.reads[read.route][4] += u128::from(bytes);
        for (total, interval) in self.read_ns[read.route].iter_mut().zip(ns) {
            *total += interval;
        }
        (bytes, waiting)
    }

    pub(super) fn complete(
        &mut self,
        result: &std::io::Result<Result<StagedChainAction, RemoteExecutionError>>,
    ) {
        self.status = match result {
            Ok(Ok(_)) => "ready",
            Ok(Err(_)) => "refused",
            Err(_) => "scope_refused",
        };
    }
}

impl Drop for StageProbe {
    fn drop(&mut self) {
        self.stage_ns[self.phase as usize] += self.phase_started.elapsed().as_nanos();
        let action = self.action.as_ref().map(ToString::to_string);
        let active = self.active.take().map(|read| {
            let (bytes, waiting) = self.absorb(&read);
            let waiting = waiting.map_or("null".to_owned(), |name| format!("\"{name}\""));
            format!(
                "{{\"digest\":\"{}\",\"route\":{},\"consumed\":{bytes},\"waiting\":{waiting}}}",
                read.digest, read.route
            )
        });
        self.receipt.append(&format!(
            "WP425_CAS_READBACK {{\"pid\":{},\"scope\":{},\"scope_left_us\":{},\"session\":{},\"ordinal\":{},\"status\":\"{}\",\"phase\":{},\"stage_ns\":{:?},\"action\":{},\"required\":{:?},\"required_sha256\":\"{}\",\"missing\":{},\"uploaded\":{:?},\"reads\":{:?},\"read_ns\":{:?},\"active\":{}}}\n",
            std::process::id(),
            self.scope,
            self.scope_left_us,
            self.session,
            self.ordinal,
            self.status,
            self.phase as usize,
            self.stage_ns,
            action.map_or("null".to_owned(), |digest| format!("\"{digest}\"")),
            self.required,
            self.required_sha256,
            self.missing,
            self.uploaded,
            self.reads,
            self.read_ns,
            active.as_deref().unwrap_or("null"),
        ));
    }
}
