//! Detached attribution for one real remote staging ordinal.
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Instant;

use slug_core_v2::runtime::source_admission_receipt::ReadbackProbeReceipt;
use slug_core_v2::runtime::source_admission_receipt::readback_probe_enabled;
use slug_reapi_cache_v2::cache_client::ReadbackPlan;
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
    plan: Option<ReadbackPlan>,
    missing: usize,
    uploaded: [u128; 2],
    pub(super) readback: ReadbackProbe,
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
            plan: None,
            missing: 0,
            uploaded: [0; 2],
            readback: ReadbackProbe::default(),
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
        self.plan = Some(cache.readback_probe_plan(required));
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
        let mut row = format!(
            "WP425_CAS_READBACK {{\"pid\":{},\"scope\":{},\"scope_left_us\":{},\"session\":{},\"ordinal\":{},\"status\":\"{}\",\"phase\":{},\"stage_ns\":{:?},\"action\":{},\"missing\":{},\"uploaded\":{:?}",
            std::process::id(),
            self.scope,
            self.scope_left_us,
            self.session,
            self.ordinal,
            self.status,
            self.phase as usize,
            self.stage_ns,
            digest_json(self.action.as_ref()),
            self.missing,
            self.uploaded,
        );
        if let Some(plan) = &self.plan {
            let _ = write!(
                row,
                ",\"required\":{:?},\"required_sha256\":\"{}\",\"planned_rpcs\":{:?},\"group_shape_sha256\":\"{}\",\"group_limits\":{:?}",
                plan.required,
                plan.required_sha256,
                plan.planned_rpcs,
                plan.group_shape_sha256,
                plan.limits,
            );
        }
        let _ = self.readback.write_report(&mut row);
        row.push_str("}\n");
        self.receipt.append(&row);
    }
}

fn digest_json(digest: Option<&ReapiDigest>) -> String {
    digest.map_or("null".to_owned(), |digest| format!("\"{digest}\""))
}

#[derive(Clone, Copy)]
pub(crate) enum EffectPhase {
    Admission = 0,
    ActionCache = 1,
    Execute = 2,
    ResultFiles = 3,
    ResultTrees = 4,
    RequestedDownloads = 5,
}

pub(crate) struct EffectProbe {
    receipt: ReadbackProbeReceipt,
    scope: u64,
    scope_left_us: u128,
    session: u64,
    ordinal: Option<usize>,
    action: Option<ReapiDigest>,
    kind: &'static str,
    status: &'static str,
    phase: EffectPhase,
    since: Instant,
    phase_ns: [u128; 6],
    downloads: [u128; 2],
    active: Option<ReapiDigest>,
}

impl EffectProbe {
    pub(super) fn remote(
        session: &ActionChainReapiSession,
        ordinal: usize,
        staged: &StagedChainAction,
        kind: &'static str,
    ) -> Option<Self> {
        let StagedPayload::Remote { identity, .. } = &staged.payload else {
            return None;
        };
        Self::begin(session, Some(ordinal), Some(&identity.action_digest), kind)
    }

    pub(super) fn begin(
        session: &ActionChainReapiSession,
        ordinal: Option<usize>,
        action: Option<&ReapiDigest>,
        kind: &'static str,
    ) -> Option<Self> {
        if session.probe_session == 0 {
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
            action: action.cloned(),
            kind,
            status: "cancelled",
            phase: EffectPhase::Admission,
            since: Instant::now(),
            phase_ns: [0; 6],
            downloads: [0; 2],
            active: None,
        })
    }

    pub(crate) fn enter(&mut self, phase: EffectPhase) {
        let now = Instant::now();
        self.phase_ns[self.phase as usize] += (now - self.since).as_nanos();
        self.phase = phase;
        self.since = now;
    }

    pub(super) fn begin_download(
        &mut self,
        ordinal: usize,
        action: Option<&ReapiDigest>,
        digest: Option<&ReapiDigest>,
    ) {
        self.enter(EffectPhase::RequestedDownloads);
        self.ordinal = Some(ordinal);
        self.action = action.cloned();
        self.active = digest.cloned();
    }

    pub(super) fn finish_download(&mut self) {
        if let Some(digest) = self.active.take() {
            self.downloads[0] += 1;
            self.downloads[1] += u128::from(digest.size_bytes());
        }
        self.enter(EffectPhase::Admission);
    }

    pub(super) fn finish(&mut self, status: &'static str) {
        self.status = status;
    }

    pub(super) fn finish_scoped<T>(
        &mut self,
        result: &std::io::Result<Result<T, RemoteExecutionError>>,
        success: impl FnOnce(&T) -> &'static str,
    ) {
        self.finish(match result {
            Ok(Ok(value)) => success(value),
            Ok(Err(_)) => "refused",
            Err(_) => "scope_refused",
        });
    }
}

impl Drop for EffectProbe {
    fn drop(&mut self) {
        self.phase_ns[self.phase as usize] += self.since.elapsed().as_nanos();
        self.receipt.append(&format!(
            "WP425_CAS_EFFECT {{\"pid\":{},\"scope\":{},\"scope_left_us\":{},\"session\":{},\"ordinal\":{},\"action\":{},\"kind\":\"{}\",\"status\":\"{}\",\"phase\":{},\"phase_ns\":{:?},\"downloads\":{:?},\"active\":{}}}\n",
            std::process::id(),
            self.scope,
            self.scope_left_us,
            self.session,
            self.ordinal.map_or("null".to_owned(), |ordinal| ordinal.to_string()),
            digest_json(self.action.as_ref()),
            self.kind,
            self.status,
            self.phase as usize,
            self.phase_ns,
            self.downloads,
            digest_json(self.active.as_ref()),
        ));
    }
}
