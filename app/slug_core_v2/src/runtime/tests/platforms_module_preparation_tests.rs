use std::mem::Discriminant;
use std::os::unix::ffi::OsStrExt;
use std::sync::Weak;

use sha2::Digest;
use slug_bzlmod_v2::HostRootRepositoryMappingObservationKey;
use slug_bzlmod_v2::ObservedHostRootRepositoryMapping;
use slug_bzlmod_v2::OverrideAttributeValue;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RootModuleCommandPolicyKey;
use slug_bzlmod_v2::RootModuleLoadingAnchorObservationKey;
use slug_bzlmod_v2::RootModuleRegistryUrls;
use slug_bzlmod_v2::RootModuleRegistryUrlsKey;
use slug_bzlmod_v2::SelectedSourceRefusal;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_workspace_v2::NeedPathObservations;
use slug_workspace_v2::ObservedPathFrontierError;

use super::*;
use crate::runtime::materialization_diagnostic::BorrowedHex;
use crate::runtime::materialization_diagnostic::ImmutableSpecDiagnostic;
use crate::runtime::materialization_diagnostic::MATERIALIZATION_AGGREGATE_BYTES;
use crate::runtime::materialization_diagnostic::MATERIALIZATION_FIELD_BYTES;
use crate::runtime::materialization_diagnostic::MATERIALIZATION_MARKER_BYTES;
use crate::runtime::materialization_diagnostic::MaterializationDiagnostic;
use crate::runtime::materialization_diagnostic::MaterializationWriter;

#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
#[path = "platforms_module_preparation_tests/allocation_callsites.rs"]
mod allocation_callsites;

#[cfg(target_os = "linux")]
mod allocation_diagnostics {
    use std::alloc::GlobalAlloc;
    use std::alloc::Layout;
    use std::alloc::System;
    use std::io::Write;
    use std::io::{self};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::thread::JoinHandle;
    use std::thread::{self};
    use std::time::Duration;

    use slug_loading_v2::ModuleArenaObserver;
    use slug_loading_v2::ModuleArenaSnapshot;
    use slug_loading_v2::SourceParseAllocationSample;
    use slug_loading_v2::SourceParseSnapshot;

    static LIVE: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);
    static ALIGN_ONE: AtomicUsize = AtomicUsize::new(0);
    static INVALID: AtomicBool = AtomicBool::new(false);

    pub(super) fn source_parse_sample() -> SourceParseAllocationSample {
        SourceParseAllocationSample {
            rust_live_bytes: LIVE.load(Ordering::Relaxed),
            rust_observed_peak_bytes: PEAK.load(Ordering::Relaxed),
            align1_live_bytes: ALIGN_ONE.load(Ordering::Relaxed),
            valid: !INVALID.load(Ordering::Relaxed),
        }
    }

    pub(super) fn write_parse_layout() {
        use starlark::syntax::ast::AstArgumentP;
        use starlark::syntax::ast::AstExprP;
        use starlark::syntax::ast::AstNoPayload;
        use starlark::syntax::ast::AstStmtP;
        println!(
            "WP1200_PARSE_LAYOUT expr={} argument={} stmt={}",
            std::mem::size_of::<AstExprP<AstNoPayload>>(),
            std::mem::size_of::<AstArgumentP<AstNoPayload>>(),
            std::mem::size_of::<AstStmtP<AstNoPayload>>(),
        );
    }

    // Test-only requested Rust bytes, excluding allocator/foreign/stack overhead.
    // Process-wide counters are never reset; alignment1 includes every such request,
    // including harness/sampler allocations, not just strings. Separate snapshots
    // and realloc transitions are not a heap census.
    struct CountedSystem;

    #[global_allocator]
    static ALLOCATOR: CountedSystem = CountedSystem;

    fn allocated(size: usize, align: usize) {
        let (live, overflow) = LIVE
            .fetch_add(size, Ordering::Relaxed)
            .overflowing_add(size);
        if overflow {
            INVALID.store(true, Ordering::Relaxed);
        }
        PEAK.fetch_max(live, Ordering::Relaxed);
        if align == 1 {
            let (_, overflow) = ALIGN_ONE
                .fetch_add(size, Ordering::Relaxed)
                .overflowing_add(size);
            if overflow {
                INVALID.store(true, Ordering::Relaxed);
            }
        }
    }

    fn deallocated(size: usize, align: usize) {
        if LIVE.fetch_sub(size, Ordering::Relaxed) < size {
            INVALID.store(true, Ordering::Relaxed);
        }
        if align == 1 && ALIGN_ONE.fetch_sub(size, Ordering::Relaxed) < size {
            INVALID.store(true, Ordering::Relaxed);
        }
    }

    // SAFETY: every pointer/layout/result is delegated unchanged to System.
    // Bookkeeping remains atomic-only. The explicitly enabled GNU test hook uses
    // warmed bounded C backtrace under its separate no-Rust-unwind/recursion contract.
    unsafe impl GlobalAlloc for CountedSystem {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let pointer = unsafe { System.alloc(layout) };
            if !pointer.is_null() {
                allocated(layout.size(), layout.align());
                #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
                super::allocation_callsites::record(
                    0,
                    0,
                    layout.size(),
                    layout.align(),
                    LIVE.load(Ordering::Relaxed),
                );
            }
            pointer
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            let pointer = unsafe { System.alloc_zeroed(layout) };
            if !pointer.is_null() {
                allocated(layout.size(), layout.align());
                #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
                super::allocation_callsites::record(
                    1,
                    0,
                    layout.size(),
                    layout.align(),
                    LIVE.load(Ordering::Relaxed),
                );
            }
            pointer
        }

        unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
            unsafe { System.dealloc(pointer, layout) };
            deallocated(layout.size(), layout.align());
        }

        unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            let result = unsafe { System.realloc(pointer, layout, size) };
            if !result.is_null() {
                deallocated(layout.size(), layout.align());
                allocated(size, layout.align());
                #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
                super::allocation_callsites::record(
                    2,
                    layout.size(),
                    size,
                    layout.align(),
                    LIVE.load(Ordering::Relaxed),
                );
            }
            result
        }
    }

    // Copy the fixed scalar snapshot first; no observer lock is held during IO.
    fn write_snapshot(
        output: &mut impl Write,
        snapshot: &ModuleArenaSnapshot,
        cursor: &mut usize,
        sample: usize,
    ) -> io::Result<()> {
        for row in &snapshot.records[*cursor..snapshot.len] {
            writeln!(
                output,
                "WP1186_ARENA row={} domain={} attempt={} phase={} disposition={} mutable_present={} mutable_allocated={} mutable_available={} frozen_allocated={} frozen_available={}",
                row.ordinal,
                row.domain as u8,
                row.attempt,
                row.phase as u8,
                row.disposition as u8,
                u8::from(row.mutable_present),
                row.mutable_allocated,
                row.mutable_available,
                row.frozen_allocated,
                row.frozen_available,
            )?;
            *cursor += 1;
        }
        writeln!(
            output,
            "WP1186_ARENA_QUOTA sample={sample} admitted0={} admitted1={} admitted2={} admitted3={} omitted0={} omitted1={} omitted2={} omitted3={} overflow={}",
            snapshot.admitted[0],
            snapshot.admitted[1],
            snapshot.admitted[2],
            snapshot.admitted[3],
            snapshot.omitted[0],
            snapshot.omitted[1],
            snapshot.omitted[2],
            snapshot.omitted[3],
            u8::from(snapshot.overflow),
        )
    }

    fn write_parse_snapshot(
        output: &mut impl Write,
        snapshot: &SourceParseSnapshot,
        cursor: &mut usize,
        sample: usize,
    ) -> io::Result<()> {
        for row in &snapshot.records[*cursor..snapshot.len] {
            writeln!(
                output,
                "WP1200_PARSE row={} domain={} attempt={} source_bytes={} phase={} disposition={} rust_live_bytes={} rust_observed_peak_bytes={} align1_live_bytes={} valid={}",
                row.ordinal,
                row.domain as u8,
                row.attempt,
                row.source_bytes,
                row.phase as u8,
                row.disposition as u8,
                row.sample.rust_live_bytes,
                row.sample.rust_observed_peak_bytes,
                row.sample.align1_live_bytes,
                u8::from(row.sample.valid),
            )?;
            *cursor += 1;
        }
        writeln!(
            output,
            "WP1200_PARSE_QUOTA sample={sample} admitted0={} admitted1={} admitted2={} admitted3={} admitted4={} small0={} small1={} small2={} small3={} small4={} omitted0={} omitted1={} omitted2={} omitted3={} omitted4={} overflow={}",
            snapshot.admitted[0],
            snapshot.admitted[1],
            snapshot.admitted[2],
            snapshot.admitted[3],
            snapshot.admitted[4],
            snapshot.small_omitted[0],
            snapshot.small_omitted[1],
            snapshot.small_omitted[2],
            snapshot.small_omitted[3],
            snapshot.small_omitted[4],
            snapshot.quota_omitted[0],
            snapshot.quota_omitted[1],
            snapshot.quota_omitted[2],
            snapshot.quota_omitted[3],
            snapshot.quota_omitted[4],
            u8::from(snapshot.overflow),
        )
    }

    fn drain(
        observer: &ModuleArenaObserver,
        cursor: &mut usize,
        parse_cursor: &mut usize,
        sample: usize,
    ) -> io::Result<()> {
        let snapshot = observer.snapshot();
        write_snapshot(&mut io::stdout().lock(), &snapshot, cursor, sample)?;
        if let Some(snapshot) = observer.source_parse_snapshot() {
            write_parse_snapshot(&mut io::stdout().lock(), &snapshot, parse_cursor, sample)?;
        }
        Ok(())
    }

    pub(super) struct Sampler {
        stop: Arc<AtomicBool>,
        observer: Arc<ModuleArenaObserver>,
        thread: Option<JoinHandle<(usize, usize, u8)>>,
        callsite_cursor: u8,
        profiled: bool,
        #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
        callsite_guard: Option<super::allocation_callsites::Guard>,
        cursor: usize,
        parse_cursor: usize,
        joined: bool,
        finalized: bool,
    }

    impl Sampler {
        pub(super) fn start(observer: Arc<ModuleArenaObserver>) -> Self {
            Self::start_inner(observer, false)
        }

        pub(super) fn start_profiled(observer: Arc<ModuleArenaObserver>) -> Self {
            #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
            {
                let guard = super::allocation_callsites::Guard::start();
                let mut sampler = Self::start_inner(observer, true);
                sampler.callsite_guard = Some(guard);
                sampler
            }
            #[cfg(not(all(target_env = "gnu", target_arch = "x86_64")))]
            Self::start(observer)
        }

        fn start_inner(observer: Arc<ModuleArenaObserver>, profiled: bool) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = stop.clone();
            let worker_observer = observer.clone();
            let thread = thread::Builder::new()
                .stack_size(128 << 10)
                .spawn(move || {
                    let mut cursor = 0;
                    let mut parse_cursor = 0;
                    #[allow(unused_mut)]
                    let mut callsite_cursor = 0;
                    for sample in 0..256 {
                        if worker_stop.load(Ordering::Acquire) {
                            break;
                        }
                        println!(
                            "WP1181_ALLOC sample={sample} rust_live_bytes={} rust_observed_peak_bytes={} align1_live_bytes={} valid={}",
                            LIVE.load(Ordering::Relaxed),
                            PEAK.load(Ordering::Relaxed),
                            ALIGN_ONE.load(Ordering::Relaxed),
                            !INVALID.load(Ordering::Relaxed),
                        );
                        drain(&worker_observer, &mut cursor, &mut parse_cursor, sample)
                            .expect("bounded arena diagnostic output");
                        #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
                        if profiled {
                            super::allocation_callsites::drain(&mut io::stdout().lock(), &mut callsite_cursor, sample)
                                .expect("bounded callsite diagnostic output");
                        }
                        // Requested delay can wake spuriously; sample is an ordinal, not time.
                        thread::park_timeout(Duration::from_millis(100));
                    }
                    (cursor, parse_cursor, callsite_cursor)
                })
                // Spawn/join failures are diagnostic prerequisites, not producer failures.
                .expect("bounded allocation sampler starts");
            Self {
                stop,
                observer,
                thread: Some(thread),
                callsite_cursor: 0,
                profiled,
                #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
                callsite_guard: None,
                cursor: 0,
                parse_cursor: 0,
                joined: false,
                finalized: false,
            }
        }

        fn stop_and_join(&mut self) -> thread::Result<()> {
            #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
            drop(self.callsite_guard.take());
            self.stop.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                thread.thread().unpark();
                (self.cursor, self.parse_cursor, self.callsite_cursor) = thread.join()?;
                self.joined = true;
            }
            Ok(())
        }

        fn final_drain(&mut self) -> io::Result<()> {
            if self.joined && !self.finalized {
                self.finalized = true;
                // The request runtime already dropped before this joining owner runs.
                // This also drains records published after the256-tick loop exhausted.
                drain(
                    &self.observer,
                    &mut self.cursor,
                    &mut self.parse_cursor,
                    256,
                )?;
                #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
                if self.profiled {
                    super::allocation_callsites::drain(
                        &mut io::stdout().lock(),
                        &mut self.callsite_cursor,
                        256,
                    )?;
                }
            }
            Ok(())
        }

        pub(super) fn finish(mut self) {
            self.stop_and_join().expect("allocation sampler joined");
            self.final_drain().expect("final arena diagnostic output");
        }
    }

    impl Drop for Sampler {
        fn drop(&mut self) {
            // Do not replace a body panic or fabricate a cursor after a worker panic.
            if self.stop_and_join().is_ok() {
                let _ = self.final_drain();
            }
        }
    }

    pub(super) fn verify_drain_and_retirement() {
        #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
        super::allocation_callsites::verify();
        use slug_loading_v2::ModuleArenaDisposition;
        use slug_loading_v2::ModuleArenaDomain;
        use slug_loading_v2::ModuleArenaPhase;
        use slug_loading_v2::ModuleArenaRecord;
        let row = ModuleArenaRecord {
            ordinal: 0,
            domain: ModuleArenaDomain::ExternalBzl,
            attempt: 31,
            phase: ModuleArenaPhase::BeforeEval,
            disposition: ModuleArenaDisposition::Unknown,
            mutable_present: true,
            mutable_allocated: usize::MAX,
            mutable_available: usize::MAX,
            frozen_allocated: usize::MAX,
            frozen_available: usize::MAX,
        };
        let mut snapshot = ModuleArenaSnapshot {
            records: [row; 192],
            len: 1,
            admitted: [8, 32, 8, 16],
            omitted: [usize::MAX; 4],
            overflow: true,
        };
        let mut output = Vec::new();
        let mut cursor = 0;
        write_snapshot(&mut output, &snapshot, &mut cursor, 255).unwrap();
        let text = std::str::from_utf8(&output).unwrap();
        assert_eq!(cursor, 1);
        assert!(text.lines().all(|line| line.len() + 1 <= 254));
        assert!(text.starts_with(
            "WP1186_ARENA row=0 domain=1 attempt=31 phase=0 disposition=0 mutable_present=1 "
        ));
        output.clear();
        // Dense phases arriving after a previous snapshot must drain exactly once.
        snapshot.len = 2;
        snapshot.records[1].ordinal = 1;
        snapshot.records[1].phase = ModuleArenaPhase::AfterEval;
        snapshot.records[1].disposition = ModuleArenaDisposition::Error;
        write_snapshot(&mut output, &snapshot, &mut cursor, 256).unwrap();
        assert_eq!(cursor, 2);
        assert_eq!(
            std::str::from_utf8(&output)
                .unwrap()
                .lines()
                .filter(|line| line.starts_with("WP1186_ARENA "))
                .count(),
            1
        );
        output.clear();
        write_snapshot(&mut output, &snapshot, &mut cursor, 256).unwrap();
        assert!(
            !std::str::from_utf8(&output)
                .unwrap()
                .contains("WP1186_ARENA ")
        );

        use slug_loading_v2::SourceParseDomain;
        use slug_loading_v2::SourceParsePhase;
        use slug_loading_v2::SourceParseRecord;
        let parse_row = SourceParseRecord {
            ordinal: 0,
            domain: SourceParseDomain::RootDiscovery,
            attempt: 7,
            source_bytes: usize::MAX,
            phase: SourceParsePhase::BeforeParse,
            disposition: ModuleArenaDisposition::Unknown,
            sample: SourceParseAllocationSample {
                rust_live_bytes: usize::MAX,
                rust_observed_peak_bytes: usize::MAX,
                align1_live_bytes: usize::MAX,
                valid: true,
            },
        };
        let mut parse_snapshot = SourceParseSnapshot {
            records: [parse_row; 96],
            len: 1,
            admitted: [8, 8, 16, 2, 2],
            small_omitted: [usize::MAX; 5],
            quota_omitted: [usize::MAX; 5],
            overflow: true,
        };
        let mut parse_cursor = 0;
        output.clear();
        write_parse_snapshot(&mut output, &parse_snapshot, &mut parse_cursor, 255).unwrap();
        assert_eq!(parse_cursor, 1);
        assert!(
            std::str::from_utf8(&output)
                .unwrap()
                .lines()
                .all(|line| line.len() + 1 <= 512)
        );
        parse_snapshot.len = 2;
        parse_snapshot.records[1].ordinal = 1;
        parse_snapshot.records[1].phase = SourceParsePhase::AfterParse;
        parse_snapshot.records[1].disposition = ModuleArenaDisposition::Error;
        parse_snapshot.records[1].sample.valid = false;
        output.clear();
        write_parse_snapshot(&mut output, &parse_snapshot, &mut parse_cursor, 256).unwrap();
        assert_eq!(parse_cursor, 2);
        assert!(std::str::from_utf8(&output).unwrap().contains("valid=0\n"));
        output.clear();
        write_parse_snapshot(&mut output, &parse_snapshot, &mut parse_cursor, 256).unwrap();
        assert!(
            !std::str::from_utf8(&output)
                .unwrap()
                .contains("WP1200_PARSE ")
        );
        let parse_observer = Arc::new(ModuleArenaObserver::with_source_parse_sampler(
            source_parse_sample,
        ));
        let parse_weak = Arc::downgrade(&parse_observer);
        Sampler::start(parse_observer.clone()).finish();
        assert_eq!(Arc::strong_count(&parse_observer), 1);
        drop(parse_observer);
        assert!(parse_weak.upgrade().is_none());

        let observer = Arc::new(ModuleArenaObserver::new());
        let weak = Arc::downgrade(&observer);
        Sampler::start(observer.clone()).finish();
        assert_eq!(Arc::strong_count(&observer), 1);
        {
            let _sampler = Sampler::start(observer.clone());
        }
        assert_eq!(Arc::strong_count(&observer), 1);
        drop(observer);
        assert!(weak.upgrade().is_none());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn module_arena_sampler_drains_and_retires() {
    allocation_diagnostics::verify_drain_and_retirement();
}

#[cfg(feature = "native-probe-observer")]
#[path = "platforms_module_preparation_tests/runtime_activity.rs"]
mod runtime_activity;

mod public_probe_preparation_tests {
    include!("platforms_module_preparation_tests/public_probe_preparation_tests.rs");
}
#[path = "platforms_module_preparation_tests/immutable_archive_preparation.rs"]
mod immutable_archive_preparation;
use public_probe_preparation_tests::CommandChoice;
use public_probe_preparation_tests::ObservationOutcome;
use public_probe_preparation_tests::ProbeReport;

use crate::runtime::dice::source_service::OfflineArchiveBacking;

const PLATFORMS_SHA: [u8; 32] = [
    0x1c, 0x0c, 0x09, 0xf5, 0xbd, 0xcf, 0x4b, 0x3f, 0x92, 0x47, 0x20, 0xd2, 0x47, 0x8a, 0x37, 0x11,
    0xcb, 0x39, 0xf4, 0x97, 0x70, 0x19, 0xca, 0x59, 0x88, 0x68, 0x5e, 0x5b, 0x7e, 0x18, 0xb3, 0xd2,
];
fn platforms_bytes(bytes: &[u8]) -> bool {
    bytes.len() == 416 && sha2::Sha256::digest(bytes).as_slice() == PLATFORMS_SHA
}

const ROOT_SHA: [u8; 32] = [
    0xa3, 0x57, 0x13, 0x30, 0x30, 0xb9, 0x43, 0x60, 0xb3, 0x70, 0x61, 0xf3, 0x80, 0x98, 0x4c, 0xaa,
    0x37, 0x4f, 0x73, 0x83, 0x84, 0x1f, 0xab, 0xdc, 0x8c, 0x5d, 0x26, 0xbc, 0x11, 0x4e, 0x3b, 0x10,
];
fn root_bytes(bytes: &[u8]) -> bool {
    bytes.len() == 426 && sha2::Sha256::digest(bytes).as_slice() == ROOT_SHA
}

const FEATURES_SHA: [u8; 32] = [
    0x20, 0x83, 0xef, 0x9c, 0x7a, 0x46, 0x9f, 0x52, 0x08, 0x90, 0x48, 0x3c, 0xcf, 0x8e, 0x01, 0x89,
    0xd6, 0xe7, 0x1e, 0x21, 0x17, 0xe7, 0x75, 0x2e, 0x15, 0xe6, 0x55, 0x44, 0x33, 0xd5, 0xae, 0x3e,
];
const RULES_SHA: [u8; 32] = [
    0x25, 0xe3, 0xb0, 0x77, 0x12, 0x86, 0x12, 0x75, 0x4c, 0x4a, 0xdd, 0x1b, 0x4c, 0x90, 0xd2, 0x0a,
    0x6b, 0xe0, 0x65, 0x66, 0xb6, 0x23, 0xde, 0xe6, 0xe3, 0x20, 0x38, 0xd0, 0xe8, 0xf9, 0x30, 0x62,
];
const SKYLIB_SHA: [u8; 32] = [
    0x69, 0xad, 0x69, 0x27, 0x09, 0x83, 0x16, 0x84, 0x8b, 0x34, 0xa9, 0x14, 0x2b, 0xcc, 0x97, 0x5e,
    0x01, 0x8b, 0xa2, 0x7f, 0x08, 0xc4, 0xff, 0x40, 0x3f, 0x50, 0xc1, 0xb6, 0xe6, 0x46, 0xca, 0x67,
];
// This exact local body declares 0.2.17; it is not the prior registry 0.2.4 source.
const CC_SHA: [u8; 32] = [
    0x18, 0x49, 0x60, 0x2c, 0x86, 0xcb, 0x60, 0xda, 0x86, 0x13, 0xd2, 0xde, 0x88, 0x7f, 0x95, 0x66,
    0xa6, 0xd3, 0x54, 0xa6, 0xdf, 0x6d, 0x70, 0x09, 0xf9, 0xd0, 0x4a, 0x14, 0x40, 0x2f, 0x9a, 0x84,
];
const LICENSE_SHA: [u8; 32] = [
    0xa7, 0xfd, 0xa6, 0x0e, 0xef, 0xdf, 0x3d, 0x8c, 0x82, 0x72, 0x62, 0xba, 0x49, 0x99, 0x57, 0xe4,
    0xdf, 0x06, 0xf6, 0x59, 0x33, 0x0b, 0xbe, 0x6c, 0xdb, 0xdb, 0x97, 0x5b, 0x76, 0x8b, 0xb6, 0x5c,
];
const SHELL_SHA: [u8; 32] = [
    0x72, 0xe7, 0x6b, 0x0e, 0xea, 0x4e, 0x81, 0x61, 0x1e, 0xf5, 0x45, 0x2a, 0xa8, 0x2b, 0x3d, 0xa3,
    0x4c, 0xac, 0xa0, 0xc8, 0xb7, 0xb5, 0xc0, 0xc9, 0x58, 0x43, 0x38, 0xaa, 0x93, 0xba, 0xe2, 0x6b,
];
// This Local body declares 1.24.2 and repo_name build_bazel_apple_support, not registry 1.24.1.
const APPLE_SUPPORT_SHA: [u8; 32] = [
    0x0e, 0x62, 0x47, 0x18, 0x18, 0xaf, 0xfb, 0x9f, 0x0b, 0x26, 0xf1, 0x28, 0x83, 0x1d, 0x5c, 0x40,
    0xb0, 0x74, 0xd3, 0x2e, 0x6d, 0xda, 0x5a, 0x0d, 0x38, 0x52, 0x84, 0x72, 0x15, 0xa4, 0x1c, 0xa4,
];
const PACKAGE_METADATA_SHA: [u8; 32] = [
    0x77, 0x89, 0x05, 0x52, 0xec, 0xea, 0x9e, 0x28, 0x4b, 0x54, 0x24, 0xc9, 0xde, 0x82, 0x7a, 0x58,
    0x09, 0x93, 0x48, 0x76, 0x3a, 0x43, 0x59, 0xe9, 0x75, 0xc3, 0x59, 0xa8, 0x3d, 0x4f, 0xaa, 0x83,
];
const BUILDOZER_SHA: [u8; 32] = [
    0xa3, 0x5d, 0x95, 0x61, 0xb3, 0xfc, 0x5b, 0x18, 0x79, 0x7c, 0x33, 0x07, 0x93, 0xe9, 0x9e, 0x3b,
    0x83, 0x4a, 0x47, 0x3d, 0x5f, 0xbd, 0x3d, 0x7d, 0x76, 0x34, 0xaa, 0xfc, 0x9b, 0xdb, 0x6f, 0x8f,
];
const ADDITIONAL_IDENTITIES: [(&str, &str); 8] = [
    ("bazel_features", "bazel_features+"),
    ("bazel_skylib", "bazel_skylib+"),
    ("rules_cc", "rules_cc+"),
    ("rules_license", "rules_license+"),
    ("rules_shell", "rules_shell+"),
    ("apple_support", "apple_support+"),
    ("package_metadata", "package_metadata+"),
    ("buildozer", "buildozer+"),
];
const ADDITIONAL_ENV: [&str; 8] = [
    "SLUG_NATIVE_BAZEL_FEATURES_ROOT",
    "SLUG_NATIVE_BAZEL_SKYLIB_ROOT",
    "SLUG_NATIVE_RULES_CC_ROOT",
    "SLUG_NATIVE_RULES_LICENSE_ROOT",
    "SLUG_NATIVE_RULES_SHELL_ROOT",
    "SLUG_NATIVE_APPLE_SUPPORT_ROOT",
    "SLUG_NATIVE_PACKAGE_METADATA_ROOT",
    "SLUG_NATIVE_BUILDOZER_ROOT",
];
const ADDITIONAL_MARKERS: [(&str, &str); 8] = [
    ("WP945", "bazel_features_root"),
    ("WP946", "bazel_skylib_root"),
    ("WP947", "rules_cc_root"),
    ("WP948", "rules_license_root"),
    ("WP949", "rules_shell_root"),
    ("WP950", "apple_support_root"),
    ("WP951", "package_metadata_root"),
    ("WP952", "buildozer_root"),
];
fn additional_bytes(slot: usize, bytes: &[u8]) -> bool {
    let (size, hash) = match slot {
        0 => (346, FEATURES_SHA),
        1 => (389, SKYLIB_SHA),
        2 => (1181, CC_SHA),
        3 => (753, LICENSE_SHA),
        4 => (485, SHELL_SHA),
        5 => (1104, APPLE_SUPPORT_SHA),
        6 => (235, PACKAGE_METADATA_SHA),
        7 => (1122, BUILDOZER_SHA),
        _ => unreachable!(),
    };
    bytes.len() == size && sha2::Sha256::digest(bytes).as_slice() == hash
}
#[derive(Clone, Copy)]
enum ModuleMode {
    Three,
    Four,
    Five,
    Six,
    Seven,
    Eight,
    Nine,
    Ten,
    Eleven,
}
impl ModuleMode {
    fn additional_count(self) -> usize {
        match self {
            Self::Three => 0,
            Self::Four => 1,
            Self::Five => 2,
            Self::Six => 3,
            Self::Seven => 4,
            Self::Eight => 5,
            Self::Nine => 6,
            Self::Ten => 7,
            Self::Eleven => 8,
        }
    }
}
#[derive(Clone, Copy)]
enum RegistryChoice {
    DefaultBcr,
    PreparedFile,
}
impl RegistryChoice {
    fn registry_attempts(self) -> u64 {
        match self {
            Self::DefaultBcr => 16,
            Self::PreparedFile => 128,
        }
    }
    fn urls(self, prepared: impl FnOnce() -> RegistryUrls) -> RegistryUrls {
        match self {
            Self::DefaultBcr => RegistryUrls::new(["https://bcr.bazel.build/"]),
            Self::PreparedFile => prepared(),
        }
    }
}
fn prepared_file_registry(spelling: &str, expected: &Path) -> Result<RegistryUrls, ()> {
    if spelling.len() > 1024
        || !spelling
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
    {
        return Err(());
    }
    let root = NormalizedAbsolutePath::new(Path::new(spelling)).map_err(|_| ())?;
    if root.as_path().as_os_str() != Path::new(spelling).as_os_str() || root.as_path() != expected {
        return Err(());
    }
    RegistryUrls::from_request(expected, &[format!("file://{spelling}")]).map_err(|_| ())
}
fn registry_policy_matches(actual: &RootModuleRegistryUrls, expected: &RegistryUrls) -> bool {
    actual == &RootModuleRegistryUrls::from(expected.dupe())
}
#[test]
fn prepared_file_registry_policy_is_opt_in_and_exact() {
    assert_eq!(RegistryChoice::DefaultBcr.registry_attempts(), 16);
    assert_eq!(RegistryChoice::PreparedFile.registry_attempts(), 128);
    let expected = Path::new("/task/registry");
    let file = prepared_file_registry("/task/registry", expected).unwrap();
    assert_eq!(file.as_slice().len(), 1);
    assert_eq!(file.as_slice()[0].as_str(), "file:///task/registry");
    let bcr = RegistryChoice::DefaultBcr.urls(|| panic!("default must not obtain prepared root"));
    assert_eq!(bcr.as_slice().len(), 1);
    assert_eq!(bcr.as_slice()[0].as_str(), "https://bcr.bazel.build");
    assert!(registry_policy_matches(
        &RootModuleRegistryUrls::from(file.dupe()),
        &file
    ));
    for wrong in [
        RegistryUrls::new(["file:///other/registry"]),
        bcr,
        RegistryUrls::new(["file:///task/registry", "file:///other/registry"]),
        RegistryUrls::new(std::iter::empty::<&str>()),
    ] {
        assert!(!registry_policy_matches(
            &RootModuleRegistryUrls::from(wrong),
            &file
        ));
    }
    for spelling in [
        "task/registry",
        "/task/../task/registry",
        "/task/registry/",
        "/task/other",
        "/task/reg istry",
        "/task/registry?",
        "/task/registry#",
        "/task/%workspace%",
        "",
    ] {
        assert!(prepared_file_registry(spelling, expected).is_err());
    }
    assert!(prepared_file_registry(&"a".repeat(1025), expected).is_err());
}
struct AdditionalModule {
    root: NormalizedAbsolutePath,
    file: NormalizedAbsolutePath,
}
// Finite imports declared by the observed defs/toolchain dependency family.
const RULES_RUST_DEFS_IMPORTS: [&str; 34] = [
    "rust/toolchain.bzl",
    "rust/private/clippy.bzl",
    "rust/private/common.bzl",
    "rust/private/lints.bzl",
    "rust/private/rust.bzl",
    "rust/private/rust_analyzer.bzl",
    "rust/private/rustc.bzl",
    "rust/private/rustdoc.bzl",
    "rust/private/rustdoc_test.bzl",
    "rust/private/rustfmt.bzl",
    "rust/private/unpretty.bzl",
    "rust/rust_analyzer_toolchain.bzl",
    "rust/rust_stdlib_filegroup.bzl",
    "rust/rust_toolchain.bzl",
    "rust/rustfmt_toolchain.bzl",
    "rust/platform/triple_mappings.bzl",
    "rust/platform/triple.bzl",
    "rust/private/lint_test.bzl",
    "rust/private/providers.bzl",
    "rust/private/utils.bzl",
    "rust/settings/incompatible.bzl",
    "rust/private/rust_allocator_libraries.bzl",
    "rust/private/pic_utils.bzl",
    "rust/private/toolchain.bzl",
    "rust/private/lto.bzl",
    "rust/private/semver.bzl",
    "rust/private/rustc_resource_set.bzl",
    "rust/private/stamp.bzl",
    "rust/extensions.bzl",
    "rust/private/repositories.bzl",
    "rust/private/repository_utils.bzl",
    "rust/private/nightly_versions.bzl",
    "rust/private/known_shas.bzl",
    "rust/BUILD.bazel",
];
const RULES_RUST_IMPORT_METADATA: [&str; 17] = [
    "rust/private",
    "rust/platform",
    "rust/settings",
    "rust/BUILD.bazel",
    "rust/BUILD",
    "rust/platform/BUILD.bazel",
    "rust/platform/BUILD",
    "rust/private/BUILD.bazel",
    "rust/private/BUILD",
    "rust/runfiles",
    "rust/rust_analyzer",
    "rust/rustfmt",
    "rust/settings/BUILD.bazel",
    "rust/toolchain/BUILD.bazel",
    "rust/runfiles/BUILD.bazel",
    "rust/rust_analyzer/BUILD.bazel",
    "rust/rustfmt/BUILD.bazel",
];
const BAZEL_FEATURES_IMPORTS: [&str; 8] = [
    "features.bzl",
    "private/util.bzl",
    "private/parse.bzl",
    "private/extensions.bzl",
    "private/repos.bzl",
    "private/globals.bzl",
    "private/globals_repo.bzl",
    "private/version_repo.bzl",
];
const BAZEL_FEATURES_IMPORT_METADATA: [&str; 1] = ["private"];
const BAZEL_SKYLIB_IMPORTS: [&str; 15] = [
    "lib/paths.bzl",
    "lib/selects.bzl",
    "lib/collections.bzl",
    "lib/structs.bzl",
    "rules/common_settings.bzl",
    "lib/modules.bzl",
    "toolchains/unittest/BUILD",
    "lib/BUILD",
    "lib/unittest.bzl",
    "lib/new_sets.bzl",
    "lib/partial.bzl",
    "lib/types.bzl",
    "lib/dicts.bzl",
    "bzl_library.bzl",
    "rules/private/bzl_library.bzl",
];
const BAZEL_SKYLIB_IMPORT_METADATA: [&str; 13] = [
    "lib",
    "rules",
    "toolchains",
    "toolchains/BUILD.bazel",
    "toolchains/BUILD",
    "toolchains/unittest",
    "toolchains/unittest/BUILD.bazel",
    "toolchains/unittest/BUILD",
    "lib/BUILD.bazel",
    "lib/BUILD",
    "rules/private",
    "rules/private/BUILD.bazel",
    "rules/private/BUILD",
];
const RULES_CC_ENVIRONMENT_NAMES: [&str; 14] = [
    "BAZEL_DO_NOT_DETECT_CPP_TOOLCHAIN",
    "BAZEL_VC",
    "BAZEL_VC_FULL_VERSION",
    "BAZEL_VS",
    "BAZEL_WINSDK_FULL_VERSION",
    "TEMP",
    "TMP",
    "VS100COMNTOOLS",
    "VS110COMNTOOLS",
    "VS120COMNTOOLS",
    "VS140COMNTOOLS",
    "VS150COMNTOOLS",
    "VS160COMNTOOLS",
    "VS90COMNTOOLS",
];
const RULES_SHELL_ENVIRONMENT_NAMES: [&str; 3] = ["BAZEL_SH", "PATH", "WINDIR"];
const RULES_JAVA_ENVIRONMENT_NAMES: [&str; 1] = ["JAVA_HOME"];
const OBSERVED_ENVIRONMENT_REQUEST_NAMES: [&str; 3] = ["CC", "Path", "ProgramData"];
const RULES_PYTHON_ENVIRONMENT_NAMES: [&str; 5] = [
    "NETRC",
    "PATH",
    "RULES_PYTHON_BZLMOD_DEBUG",
    "RULES_PYTHON_REPO_DEBUG",
    "RULES_PYTHON_REPO_DEBUG_VERBOSITY",
];
const APPLE_SUPPORT_ENVIRONMENT_NAMES: [&str; 2] = [
    "BAZEL_NO_APPLE_CPP_TOOLCHAIN",
    "BAZEL_USE_CPP_ONLY_TOOLCHAIN",
];
const RULES_CC_IMPORTS: [&str; 87] = [
    "cc/find_cc_toolchain.bzl",
    "cc/common/cc_common.bzl",
    "cc/common/cc_info.bzl",
    "cc/extensions.bzl",
    "cc/private/toolchain/cc_configure.bzl",
    "cc/private/toolchain/lib_cc_configure.bzl",
    "cc/private/toolchain/unix_cc_configure.bzl",
    "cc/private/toolchain/windows_cc_configure.bzl",
    "cc/private/cc_common.bzl",
    "cc/private/cc_info.bzl",
    "cc/private/cc_shared_library_info.bzl",
    "cc/private/debug_package_info.bzl",
    "cc/private/objc_info.bzl",
    "cc/private/toolchain_config/cc_toolchain_config_info.bzl",
    "cc/common/cc_helper_internal.bzl",
    "cc/private/cc_internal.bzl",
    "cc/private/cc_launcher_info.bzl",
    "cc/private/cc_shared_library_hint_info.bzl",
    "cc/private/compile/cc_compilation_outputs.bzl",
    "cc/private/compile/compile.bzl",
    "cc/private/compile/compile_build_variables.bzl",
    "cc/private/compile/linkstamp_compile.bzl",
    "cc/private/compile/lto_compilation_context.bzl",
    "cc/private/link/create_extra_link_time_library.bzl",
    "cc/private/link/create_library_to_link.bzl",
    "cc/private/link/create_linker_input.bzl",
    "cc/private/link/create_linking_context_from_compilation_outputs.bzl",
    "cc/private/link/create_linkstamp.bzl",
    "cc/private/link/link.bzl",
    "cc/private/link/link_build_variables.bzl",
    "cc/private/link/lto_backends.bzl",
    "cc/private/rules_impl/cc_toolchain_info.bzl",
    "cc/private/rules_impl/native_cc_common.bzl",
    "cc/private/toolchain_config/configure_features.bzl",
    "cc/private/toolchain_config/legacy_features.bzl",
    "cc/private/paths.bzl",
    "cc/action_names.bzl",
    "cc/common/semantics.bzl",
    "cc/private/compile/cc_compilation_helper.bzl",
    "cc/private/compile/compile_action_templates.bzl",
    "cc/private/link/cc_linking_helper.bzl",
    "cc/private/link/target_types.bzl",
    "cc/cc_toolchain_config_lib.bzl",
    "cc/private/link/cpp_link_action.bzl",
    "cc/private/link/lto_indexing_action.bzl",
    "cc/private/link/finalize_link_action.bzl",
    "cc/private/link/collect_solib_dirs.bzl",
    "cc/private/link/create_libraries_to_link_values.bzl",
    "cc/toolchains/BUILD",
    "cc/toolchains/toolchain_config_utils.bzl",
    "cc/private/toolchain/BUILD.toolchains.tpl",
    "cc/private/toolchain/test/BUILD",
    "cc/private/toolchain/test/default_test_runner.bzl",
    "cc/cc_library.bzl",
    "cc/private/rules_impl/cc_binary.bzl",
    "cc/private/rules_impl/cc_import.bzl",
    "cc/private/rules_impl/cc_library.bzl",
    "cc/private/rules_impl/cc_shared_library.bzl",
    "cc/private/rules_impl/cc_static_library.bzl",
    "cc/private/rules_impl/cc_test.bzl",
    "cc/private/rules_impl/objc_import.bzl",
    "cc/private/rules_impl/objc_library.bzl",
    "cc/private/rules_impl/fdo/fdo_prefetch_hints.bzl",
    "cc/private/rules_impl/fdo/fdo_profile.bzl",
    "cc/private/rules_impl/fdo/memprof_profile.bzl",
    "cc/private/rules_impl/fdo/propeller_optimize.bzl",
    "cc/private/rules_impl/cc_toolchain.bzl",
    "cc/private/rules_impl/cc_toolchain_alias.bzl",
    "cc/cc_postmark.bzl",
    "cc/common/cc_debug_helper.bzl",
    "cc/common/cc_helper.bzl",
    "cc/common/debug_package_info.bzl",
    "cc/private/rules_impl/attrs.bzl",
    "cc/common/cc_shared_library_hint_info.bzl",
    "cc/common/cc_shared_library_info.bzl",
    "cc/private/rules_impl/objc_attrs.bzl",
    "cc/private/rules_impl/objc_compilation_support.bzl",
    "cc/private/rules_impl/objc_common.bzl",
    "cc/private/rules_impl/objc_semantics.bzl",
    "cc/private/rules_impl/fdo/fdo_context.bzl",
    "cc/toolchains/cc_toolchain_config_info.bzl",
    "cc/private/rules_impl/cc_toolchain_provider_helper.bzl",
    "cc/common/visibility.bzl",
    "cc/private/rules_impl/objc_compilation_artifacts_info.bzl",
    "cc/private/rules_impl/objc_intermediate_artifacts.bzl",
    "cc/common/objc_info.bzl",
    "cc/private/rules_impl/objc_compilation_context_info.bzl",
];
const RULES_CC_IMPORT_METADATA: [&str; 28] = [
    "cc",
    "cc/common",
    "cc/private",
    "cc/private/toolchain",
    "cc/private/toolchain_config",
    "cc/private/compile",
    "cc/private/link",
    "cc/private/rules_impl",
    "cc/toolchains",
    "cc/toolchains/BUILD.bazel",
    "cc/toolchains/BUILD",
    "cc/toolchains/toolchain_config_utils.bzl",
    "cc/private/toolchain/BUILD.bazel",
    "cc/private/toolchain/BUILD",
    "cc/private/toolchain/BUILD.toolchains.tpl",
    "cc/private/toolchain/test",
    "cc/private/toolchain/test/BUILD.bazel",
    "cc/private/toolchain/test/BUILD",
    "cc/private/toolchain/test/default_test_runner.bzl",
    "cc/BUILD.bazel",
    "cc/BUILD",
    "cc/common/BUILD.bazel",
    "cc/common/BUILD",
    "cc/private/rules_impl/BUILD.bazel",
    "cc/private/rules_impl/BUILD",
    "cc/private/rules_impl/fdo",
    "cc/private/rules_impl/fdo/BUILD.bazel",
    "cc/private/rules_impl/fdo/BUILD",
];
const PLATFORMS_HOST_IMPORTS: [&str; 3] =
    ["host/constraints.bzl", "host/BUILD", "host/extension.bzl"];
const PLATFORMS_HOST_METADATA: [&str; 3] = ["host", "host/BUILD.bazel", "host/BUILD"];
const PLATFORMS_CPU_METADATA: [&str; 3] = ["cpu", "cpu/BUILD.bazel", "cpu/BUILD"];
// Only the regular, captured marker is eligible for body observations.
const PLATFORMS_CPU_SOURCES: [&str; 1] = ["cpu/BUILD"];
const PLATFORMS_OS_METADATA: [&str; 3] = ["os", "os/BUILD.bazel", "os/BUILD"];
// Only the strictly eligible observed OS marker is a body source.
const PLATFORMS_OS_SOURCES: [&str; 1] = ["os/BUILD"];
const RULES_SHELL_IMPORT_METADATA: [&str; 19] = [
    "shell",
    "shell/BUILD.bazel",
    "shell/BUILD",
    "shell/sh_binary.bzl",
    "shell/private",
    "shell/private/BUILD.bazel",
    "shell/private/BUILD",
    "shell/private/sh_binary.bzl",
    "shell/private/sh_executable.bzl",
    "shell/private/extensions",
    "shell/private/extensions/BUILD.bazel",
    "shell/private/extensions/BUILD",
    "shell/private/extensions/sh_configure.bzl",
    "shell/private/repositories",
    "shell/private/repositories/BUILD.bazel",
    "shell/private/repositories/BUILD",
    "shell/private/repositories/sh_config.bzl",
    "shell/toolchains",
    "shell/toolchains/sh_toolchain.bzl",
];
const RULES_SHELL_IMPORTS: [&str; 8] = [
    "shell/BUILD",
    "shell/sh_binary.bzl",
    "shell/private/BUILD",
    "shell/private/sh_binary.bzl",
    "shell/private/sh_executable.bzl",
    "shell/private/extensions/sh_configure.bzl",
    "shell/private/repositories/sh_config.bzl",
    RULES_SHELL_IMPORT_METADATA[18],
];
const APPLE_SUPPORT_CROSSTOOL_METADATA: [&str; 6] = [
    "crosstool",
    "crosstool/BUILD.bazel",
    "crosstool/BUILD",
    "crosstool/BUILD.toolchains",
    "configs",
    "configs/platforms.bzl",
];
const APPLE_GENERATED_DIAGNOSTIC_OWNER: (&str, &str, &str, &str, &str) = (
    "apple_support++apple_cc_configure_extension+local_config_apple_cc_toolchains",
    ADDITIONAL_IDENTITIES[5].1,
    APPLE_SUPPORT_CROSSTOOL_METADATA[0],
    "setup_internal.bzl",
    "apple_cc_autoconf_toolchains",
);
const SWIFT_GENERATED_DIAGNOSTIC_OWNER: (&str, &str, &str, &str, &str) = (
    "rules_swift++non_module_deps+build_bazel_rules_swift_local_config",
    "rules_swift+",
    "swift/internal",
    "swift_autoconfiguration.bzl",
    "swift_autoconfiguration",
);
const APPLE_SUPPORT_IMPORTS: [&str; 5] = [
    "crosstool/setup.bzl",
    "crosstool/setup_internal.bzl",
    "crosstool/osx_cc_configure.bzl",
    APPLE_SUPPORT_CROSSTOOL_METADATA[3],
    APPLE_SUPPORT_CROSSTOOL_METADATA[5],
];
struct Bodies {
    roots: [NormalizedAbsolutePath; 3],
    files: [NormalizedAbsolutePath; 3],
    additional: [Option<AdditionalModule>; 8],
    visible_lockfile_metadata: bool,
    repo_marker_metadata: bool,
    ignore_file_bytes: bool,
    rust_package_metadata: bool,
    platforms_host_metadata: bool,
    platforms_host_directory: bool,
    platforms_host_import_sources: bool,
    platforms_cpu_package_sources: bool,
    platforms_os_package_sources: bool,
    nightly_package_metadata: bool,
    nightly_build_source: bool,
    nightly_channel_source: bool,
    probe_package_source: bool,
    rules_rust_defs_source: bool,
    rules_rust_defs_import_sources: bool,
    bazel_features_import_sources: bool,
    generated_features_file_effects: bool,
    bazel_skylib_import_sources: bool,
    rules_cc_import_sources: bool,
    rules_shell_import_sources: bool,
    apple_support_crosstool_metadata: bool,
    apple_support_import_sources: bool,
    offline_archive: Option<Arc<OfflineArchiveBacking>>,
    offline_archive_module: Option<NormalizedAbsolutePath>,
    java_offline_archive: Option<immutable_archive_preparation::ArchiveBinding>,
    python_offline_archive: Option<immutable_archive_preparation::PatchedArchiveBinding>,
    kotlin_offline_archive: Option<immutable_archive_preparation::PatchedArchiveBinding>,
    swift_offline_archive: Option<immutable_archive_preparation::PatchedArchiveBinding>,
}
#[derive(Debug)]
struct Denied {
    family: &'static str,
    path: Option<NormalizedAbsolutePath>,
    operation: &'static str,
}
fn path_operation_code(operation: &PathObservationOperation) -> &'static str {
    match operation {
        PathObservationOperation::InputImage(_) => "input_image",
        PathObservationOperation::Lstat => "lstat",
        PathObservationOperation::ReadLink => "read_link",
        PathObservationOperation::FileBytes => "file_bytes",
        PathObservationOperation::FileDigest => "file_digest",
        PathObservationOperation::DirectoryEntries => "directory_entries",
        PathObservationOperation::WindowsLongPath => "windows_long_path",
        PathObservationOperation::WindowsOptionPathLongName => "windows_option_path_long_name",
    }
}
const GENERATED_PLAN_ROWS: usize = 8;
const GENERATED_PLAN_PATH_BYTES: usize = 512;
const GENERATED_PLAN_PATH_SUM: usize = 2048;
const GENERATED_PLAN_CONTENT_BYTES: usize = 1 << 20;
const GENERATED_PLAN_CONTENT_SUM: usize = 4 << 20;
const GENERATED_PLAN_MARKER_BYTES: usize = 16 << 10;
struct OptionalCount(Option<usize>);
impl fmt::Display for OptionalCount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(value) => write!(f, "{value}"),
            None => f.write_str("none"),
        }
    }
}
struct GeneratedPlanSummary {
    rows: usize,
    counts: Option<[usize; 3]>,
    paths: Option<usize>,
    content: Option<usize>,
    captured: bool,
}
struct GeneratedPlanDiagnostic<'a> {
    request: &'a slug_bzlmod_v2::RepositoryMaterializationRequest,
    plan: &'a slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan,
}
impl GeneratedPlanDiagnostic<'_> {
    fn mapping(&self) -> Option<&[u8]> {
        self.request
            .repo_spec
            .rule_id
            .bzl_file
            .mapping_id()
            .map(|id| id.as_str().as_bytes())
    }
    fn summary(&self) -> GeneratedPlanSummary {
        use slug_bzlmod_v2::GeneratedRepositoryOrderedEffectRef as Effect;
        let mut result = GeneratedPlanSummary {
            rows: 0,
            counts: Some([0; 3]),
            paths: Some(0),
            content: Some(0),
            captured: true,
        };
        for effect in self.plan.ordered_effects().take(GENERATED_PLAN_ROWS + 1) {
            result.rows += 1;
            if result.rows > GENERATED_PLAN_ROWS {
                return GeneratedPlanSummary {
                    rows: result.rows,
                    counts: None,
                    paths: None,
                    content: None,
                    captured: false,
                };
            }
            let kind = match effect {
                Effect::File(file) => {
                    result.paths = result
                        .paths
                        .and_then(|sum| sum.checked_add(file.path().len()));
                    result.content = result
                        .content
                        .and_then(|sum| sum.checked_add(file.content().len()));
                    result.captured &= file.path().len() <= GENERATED_PLAN_PATH_BYTES
                        && file.content().len() <= GENERATED_PLAN_CONTENT_BYTES;
                    0
                }
                Effect::Archive(_) => 1,
                Effect::Symlink(_) => 2,
                // This historical bounded diagnostic has no deletion schema.
                // Refuse its snapshot rather than silently omit new effects.
                Effect::Delete(_) => return GeneratedPlanSummary {
                    rows: result.rows, counts: None, paths: None,
                    content: None, captured: false,
                },
            };
            result.counts.as_mut().unwrap()[kind] += 1;
        }
        let owner = MaterializationDiagnostic::new(self.request, "generated_kind");
        let owner_sum = owner
            .fields
            .iter()
            .flatten()
            .try_fold(0usize, |sum, bytes| sum.checked_add(bytes.len()));
        let mapping = self.mapping();
        result.captured &= owner.captured()
            && mapping.is_none_or(|bytes| bytes.len() <= MATERIALIZATION_FIELD_BYTES)
            && owner_sum
                .and_then(|sum| sum.checked_add(mapping.map_or(0, <[u8]>::len)))
                .is_some_and(|sum| sum <= MATERIALIZATION_AGGREGATE_BYTES)
            && result
                .paths
                .is_some_and(|sum| sum <= GENERATED_PLAN_PATH_SUM)
            && result
                .content
                .is_some_and(|sum| sum <= GENERATED_PLAN_CONTENT_SUM);
        result
    }
}
impl fmt::Display for GeneratedPlanDiagnostic<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use fmt::Write;
        use slug_bzlmod_v2::GeneratedRepositoryOrderedEffectRef as Effect;
        let summary = self.summary();
        let mapping = self.mapping();
        let mut writer = MaterializationWriter {
            writer: f,
            bytes: 0,
            limit: GENERATED_PLAN_MARKER_BYTES,
        };
        write!(
            writer,
            "WP983_GENERATED_PLAN capture={} counts_complete={} ordered_rows={} file_count={} archive_count={} symlink_count={} path_bytes={} content_bytes={} mapping_len={} mapping_hex={} attribute_count={}",
            if summary.captured {
                "captured"
            } else {
                "bounds_refused"
            },
            summary.counts.is_some(),
            summary.rows,
            OptionalCount(summary.counts.map(|n| n[0])),
            OptionalCount(summary.counts.map(|n| n[1])),
            OptionalCount(summary.counts.map(|n| n[2])),
            OptionalCount(summary.paths),
            OptionalCount(summary.content),
            OptionalCount(mapping.map(<[u8]>::len)),
            RegistryHex(mapping.filter(|_| summary.captured)),
            self.request.repo_spec.attributes.len()
        )?;
        if summary.captured {
            for (ordinal, effect) in self.plan.ordered_effects().enumerate() {
                match effect {
                    Effect::File(file) => {
                        let mut digest = sha2::Sha256::new();
                        digest.update(file.content());
                        let digest = digest.finalize();
                        write!(
                            writer,
                            "\nWP983_GENERATED_EFFECT ordinal={ordinal} kind=file path_len={} path_hex={} content_len={} content_sha256={} executable={}",
                            file.path().len(),
                            RegistryHex(Some(file.path().as_bytes())),
                            file.content().len(),
                            RegistryHex(Some(digest.as_slice())),
                            file.executable()
                        )?;
                    }
                    Effect::Delete(_) => unreachable!("delete summaries are refused above"),
                    Effect::Archive(_) | Effect::Symlink(_) => {
                        let kind = if matches!(effect, Effect::Archive(_)) {
                            "archive"
                        } else {
                            "symlink"
                        };
                        write!(
                            writer,
                            "\nWP983_GENERATED_EFFECT ordinal={ordinal} kind={kind} path_len=none path_hex=none content_len=none content_sha256=none executable=none"
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
}
type GeneratedFileSignature = (&'static str, usize, bool, [u8; 32]);
static GENERATED_FEATURES_FILES: [GeneratedFileSignature; 2] = [
    (
        "BUILD.bazel",
        266,
        true,
        [
            0xab, 0x75, 0x99, 0x2e, 0xeb, 0xb5, 0xa7, 0x56, 0x5c, 0x45, 0x29, 0xc3, 0x50, 0x89,
            0x91, 0xf3, 0xc1, 0x2f, 0x20, 0x35, 0xe9, 0xa9, 0x35, 0xad, 0xca, 0x1f, 0x62, 0x1d,
            0x65, 0x1e, 0x3d, 0xcc,
        ],
    ),
    (
        "globals.bzl",
        1585,
        true,
        [
            0xe3, 0xd6, 0x78, 0x0b, 0xb1, 0xa8, 0x69, 0xff, 0x03, 0x2e, 0x2c, 0x2b, 0x88, 0x2b,
            0xa3, 0xea, 0xc6, 0x01, 0xb0, 0xd2, 0x12, 0x80, 0x50, 0x55, 0x59, 0xe7, 0x7a, 0xe2,
            0x77, 0x3e, 0x4a, 0x6f,
        ],
    ),
];
static GENERATED_FEATURES_VERSION_FILES: [GeneratedFileSignature; 2] = [
    (
        "BUILD.bazel",
        196,
        true,
        [
            0xc2, 0xb2, 0xa6, 0x61, 0x25, 0x5d, 0x1b, 0xa6, 0xa3, 0x78, 0x5f, 0x0f, 0xc6, 0x57,
            0x0d, 0x48, 0x76, 0x0d, 0xaf, 0x24, 0x97, 0x28, 0x55, 0x00, 0x19, 0x97, 0x47, 0x6f,
            0xe9, 0xb1, 0xec, 0xc9,
        ],
    ),
    (
        "version.bzl",
        17,
        true,
        [
            0x1a, 0x77, 0x53, 0xdd, 0x36, 0x88, 0x96, 0xd0, 0xcb, 0xc7, 0xce, 0xbc, 0x84, 0xd1,
            0x95, 0x02, 0xb9, 0x95, 0x20, 0x85, 0xc2, 0x56, 0x30, 0xaf, 0x57, 0x95, 0x06, 0xdf,
            0x10, 0x9b, 0xaa, 0x86,
        ],
    ),
];
static GENERATED_PLATFORMS_HOST_FILES: [GeneratedFileSignature; 2] = [
    (
        "BUILD.bazel",
        86,
        true,
        [
            0xd2, 0xd2, 0xd0, 0x73, 0x87, 0x3f, 0xac, 0x52, 0x40, 0x0b, 0x05, 0xa5, 0x6a, 0x0a,
            0xa2, 0x0f, 0xe8, 0x17, 0xbe, 0x45, 0x9a, 0x9c, 0xc9, 0x35, 0xff, 0x46, 0xf5, 0xd8,
            0x0a, 0x19, 0xd9, 0xd5,
        ],
    ),
    (
        "constraints.bzl",
        134,
        true,
        [
            0x63, 0x36, 0x45, 0xe0, 0x95, 0x27, 0xe5, 0x09, 0xd9, 0xde, 0x5d, 0x33, 0xb4, 0x2b,
            0x85, 0xe5, 0x08, 0xc6, 0x7f, 0x42, 0xeb, 0xbb, 0xb5, 0x0e, 0xc8, 0xb0, 0xb9, 0x53,
            0xcb, 0x8d, 0x4b, 0x44,
        ],
    ),
];
static GENERATED_RUST_TOOLCHAIN_HUB_FILES: [GeneratedFileSignature; 2] = [
    (
        "WORKSPACE.bazel",
        52,
        true,
        [
            0x26, 0x2c, 0xb8, 0x2e, 0x4a, 0xd0, 0x63, 0x64, 0x65, 0x78, 0x79, 0x41, 0xbe, 0x92,
            0x89, 0xd6, 0xa7, 0x01, 0x6d, 0x20, 0x30, 0xb8, 0x9b, 0xb7, 0x12, 0xfa, 0x65, 0xa4,
            0x30, 0x8b, 0x74, 0xf9,
        ],
    ),
    (
        "BUILD.bazel",
        34099,
        true,
        [
            0x84, 0x37, 0x35, 0x38, 0x71, 0xc6, 0xe3, 0x4d, 0x65, 0x0f, 0xf2, 0x65, 0xd3, 0x14,
            0x37, 0xde, 0x10, 0x46, 0x01, 0xec, 0x55, 0x01, 0xc8, 0xa3, 0x08, 0xd8, 0x0c, 0x1a,
            0x39, 0x8d, 0x69, 0x98,
        ],
    ),
];
static GENERATED_CC_PROXY_FILES: [GeneratedFileSignature; 3] = [
    (
        "BUILD",
        634,
        true,
        [
            0x58, 0x51, 0x58, 0xf0, 0x98, 0xdd, 0xc1, 0xbb, 0x1e, 0xc0, 0x21, 0x7d, 0xe7, 0xca,
            0x2c, 0xbe, 0x08, 0x98, 0x2e, 0xb8, 0x06, 0x03, 0xd2, 0x98, 0x98, 0x7a, 0xf2, 0xb0,
            0xa7, 0x39, 0x3c, 0x5e,
        ],
    ),
    (
        "proxy.bzl",
        1776,
        true,
        [
            0x81, 0xfb, 0x7b, 0xb1, 0x2b, 0x7a, 0xb4, 0xa5, 0x3a, 0x3d, 0x11, 0xfb, 0x8e, 0xc9,
            0xb2, 0x56, 0xfe, 0x7d, 0xc7, 0x65, 0x2a, 0x59, 0xb1, 0xbe, 0x41, 0x3e, 0xec, 0xf3,
            0x44, 0x04, 0xb8, 0xea,
        ],
    ),
    (
        "symbols.bzl",
        754,
        true,
        [
            0x2a, 0xde, 0xde, 0xea, 0xaa, 0xd8, 0xc0, 0xe6, 0x64, 0xdc, 0x35, 0xe9, 0xbf, 0x14,
            0x80, 0xb1, 0xd6, 0xdc, 0x3d, 0x78, 0x40, 0x03, 0x4f, 0x9e, 0xfe, 0x3e, 0xe7, 0x84,
            0x76, 0xfc, 0x59, 0x02,
        ],
    ),
];
#[cfg(target_os = "linux")]
static GENERATED_JAVA_PROXY_FILES: [GeneratedFileSignature; 2] = [
    (
        "BUILD.bazel",
        461,
        true,
        [
            0x5c, 0x7d, 0xf4, 0x20, 0x2f, 0x4f, 0x77, 0x62, 0x9a, 0xf3, 0x24, 0x74, 0x92, 0x1a,
            0xc5, 0x64, 0x8e, 0x23, 0xb9, 0x8b, 0xd0, 0x8a, 0x83, 0xdd, 0xd3, 0x78, 0x35, 0x8e,
            0xbb, 0x6e, 0x55, 0xa6,
        ],
    ),
    (
        "proxy.bzl",
        1778,
        true,
        [
            0x5c, 0xf2, 0xdb, 0x41, 0xa6, 0xd4, 0x54, 0xa9, 0xfb, 0x45, 0x25, 0xf2, 0x89, 0x91,
            0xa1, 0xbb, 0x42, 0xb8, 0xea, 0x44, 0x83, 0x29, 0x7c, 0x7b, 0xe3, 0xcf, 0x42, 0x63,
            0x02, 0x21, 0xa7, 0x8d,
        ],
    ),
];
static GENERATED_WINSDK_FILES: [GeneratedFileSignature; 2] = [
    (
        "BUILD",
        0,
        false,
        [
            0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f,
            0xb9, 0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b,
            0x78, 0x52, 0xb8, 0x55,
        ],
    ),
    (
        "toolchains.bzl",
        91,
        false,
        [
            0x40, 0x0a, 0x13, 0xe7, 0x5d, 0x46, 0x6f, 0x43, 0xbe, 0xe6, 0x43, 0xea, 0x12, 0x53,
            0x07, 0x6d, 0x1f, 0x5b, 0x1f, 0x51, 0x15, 0xd6, 0x7a, 0x68, 0x19, 0x2c, 0xdb, 0xaa,
            0x83, 0x68, 0xca, 0x7f,
        ],
    ),
];
static GENERATED_CC_TOOLCHAINS_FILES: [GeneratedFileSignature; 1] = [(
    "BUILD",
    641,
    true,
    [
        0xd5, 0x75, 0x8b, 0x82, 0xb9, 0x35, 0x6a, 0xe3, 0xc8, 0x51, 0x60, 0x67, 0xd8, 0xfb, 0xd8,
        0xa7, 0x39, 0xeb, 0x93, 0x6f, 0xc2, 0xaf, 0x37, 0x23, 0x9c, 0x9b, 0x83, 0x48, 0xa3, 0xc3,
        0x14, 0x43,
    ],
)];
static GENERATED_SHELL_CONFIG_FILES: [GeneratedFileSignature; 1] = [(
    "BUILD",
    1586,
    true,
    [
        0x4f, 0x58, 0x31, 0x37, 0xfa, 0x3a, 0x5d, 0xb8, 0xea, 0x71, 0x60, 0xd5, 0xae, 0x07, 0xf8,
        0x77, 0x31, 0x64, 0x29, 0xe0, 0x15, 0x13, 0x22, 0x2d, 0x93, 0xf3, 0xd7, 0x84, 0x41, 0x7b,
        0x2e, 0x4e,
    ],
)];
static GENERATED_APPLE_TOOLCHAINS_FILES: [GeneratedFileSignature; 1] = [(
    "BUILD",
    734,
    true,
    [
        0xd6, 0x34, 0xb8, 0x4b, 0x94, 0x48, 0xec, 0x60, 0xb6, 0x0d, 0xf1, 0xce, 0xce, 0x51, 0x07,
        0xdc, 0x48, 0x8b, 0xe4, 0x80, 0x0f, 0xd6, 0x13, 0x3c, 0x68, 0x58, 0x49, 0x6d, 0x76, 0x5a,
        0xcf, 0x2e,
    ],
)];
fn generated_features_plan_matches(
    plan: &slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan,
    expected: &[GeneratedFileSignature],
) -> bool {
    use slug_bzlmod_v2::GeneratedRepositoryOrderedEffectRef as Effect;
    if !matches!(expected.len(), 1 | 2 | 3) {
        return false;
    }
    let mut ordered = plan.ordered_effects();
    let mut files = [None; 3];
    // Check the complete bounded shape before inspecting any content digest.
    for (index, &(path, bytes, executable, _)) in expected.iter().enumerate() {
        let Some(Effect::File(file)) = ordered.next() else {
            return false;
        };
        if file.path() != path || file.content().len() != bytes || file.executable() != executable {
            return false;
        }
        files[index] = Some(file);
    }
    if ordered.next().is_some() {
        return false;
    }
    files.iter().zip(expected).all(|(file, expected)| {
        let mut digest = sha2::Sha256::new();
        digest.update(file.unwrap().content());
        digest.finalize().as_slice() == expected.3
    })
}
impl Bodies {
    fn first_denied_materialization<'a>(
        &self,
        needs: &'a SourcePreparationNeeds,
    ) -> Option<(
        &'a slug_bzlmod_v2::RepositoryMaterializationRequest,
        &'static str,
    )> {
        self.first_denied_materialization_with_plan_matcher(needs, &generated_features_plan_matches)
    }
    #[cfg(target_os = "linux")]
    fn qualified_java_file_plan<'a>(
        &self,
        request: &'a slug_bzlmod_v2::RepositoryMaterializationRequest,
    ) -> Option<&'a slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan> {
        let label = &request.repo_spec.rule_id.bzl_file;
        if !self.generated_features_file_effects
            || !self.rules_rust_defs_import_sources
            || request.id.workspace != self.roots[0]
            || label.mapping_id().is_some()
            || !matches!(
                (
                    request.id.canonical_repo.as_str(),
                    label.package().repo().as_str(),
                    label.package().package().as_str(),
                    label.target().as_str(),
                    request.repo_spec.rule_id.rule_name.as_str(),
                ),
                (
                    "rules_java++toolchains+local_jdk",
                    "rules_java+",
                    "toolchains",
                    "local_java_repository.bzl",
                    "_local_java_repository_rule",
                ) | (
                    _,
                    "rules_java+",
                    "toolchains",
                    "remote_java_repository.bzl",
                    "_toolchain_config",
                )
            )
            || !immutable_archive_preparation::native_java_proxy_binding(self)
        {
            return None;
        }
        Self::bounded_file_only_plan(request)
    }
    #[cfg(target_os = "linux")]
    fn qualified_python_file_plan<'a>(
        &self,
        request: &'a slug_bzlmod_v2::RepositoryMaterializationRequest,
    ) -> Option<&'a slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan> {
        let label = &request.repo_spec.rule_id.bzl_file;
        if !self.generated_features_file_effects
            || !self.rules_rust_defs_import_sources
            || request.id.workspace != self.roots[0]
            || label.mapping_id().is_some()
            || !matches!(
                (
                    request.id.canonical_repo.as_str(),
                    label.package().repo().as_str(),
                    label.package().package().as_str(),
                    label.target().as_str(),
                    request.repo_spec.rule_id.rule_name.as_str(),
                ),
                (
                    "rules_python++python+pythons_hub",
                    "rules_python+",
                    "python/private",
                    "pythons_hub.bzl",
                    "hub_repo",
                ) | (
                    "rules_python++uv+uv",
                    "rules_python+",
                    "python/uv/private",
                    "uv_toolchains_repo.bzl",
                    "uv_toolchains_repo",
                )
            )
            || !immutable_archive_preparation::native_python_environment_binding(self)
        {
            return None;
        }
        Self::bounded_file_only_plan(request)
    }
    #[cfg(target_os = "linux")]
    fn qualified_kotlin_file_plan<'a>(
        &self,
        request: &'a slug_bzlmod_v2::RepositoryMaterializationRequest,
    ) -> Option<&'a slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan> {
        let label = &request.repo_spec.rule_id.bzl_file;
        if !self.generated_features_file_effects
            || !self.rules_rust_defs_import_sources
            || request.id.workspace != self.roots[0]
            || label.mapping_id().is_some()
            || (
                request.id.canonical_repo.as_str(),
                label.package().repo().as_str(),
                label.package().package().as_str(),
                label.target().as_str(),
                request.repo_spec.rule_id.rule_name.as_str(),
            ) != (
                "rules_kotlin++rules_kotlin_extensions+com_github_jetbrains_kotlin",
                "rules_kotlin+",
                "src/main/starlark/core/repositories",
                "compiler.bzl",
                "kotlin_capabilities_repository",
            )
            || !immutable_archive_preparation::native_kotlin_capabilities_binding(self)
        {
            return None;
        }
        Self::bounded_file_only_plan(request)
    }
    #[cfg(target_os = "linux")]
    fn qualified_swift_file_plan<'a>(
        &self,
        request: &'a slug_bzlmod_v2::RepositoryMaterializationRequest,
    ) -> Option<&'a slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan> {
        let label = &request.repo_spec.rule_id.bzl_file;
        if !self.generated_features_file_effects
            || !self.rules_rust_defs_import_sources
            || request.id.workspace != self.roots[0]
            || label.mapping_id().is_some()
            || !request.repo_spec.attributes.is_empty()
            || (
                request.id.canonical_repo.as_str(),
                label.package().repo().as_str(),
                label.package().package().as_str(),
                label.target().as_str(),
                request.repo_spec.rule_id.rule_name.as_str(),
            ) != SWIFT_GENERATED_DIAGNOSTIC_OWNER
            || !immutable_archive_preparation::native_swift_environment_binding(self)
        {
            return None;
        }
        Self::bounded_file_only_plan(request)
    }
    #[cfg(target_os = "linux")]
    fn qualified_generated_file_plan<'a>(
        &self,
        request: &'a slug_bzlmod_v2::RepositoryMaterializationRequest,
    ) -> Option<&'a slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan> {
        self.qualified_java_file_plan(request)
            .or_else(|| self.qualified_python_file_plan(request))
            .or_else(|| self.qualified_kotlin_file_plan(request))
            .or_else(|| self.qualified_swift_file_plan(request))
    }
    #[cfg(target_os = "linux")]
    fn bounded_file_only_plan(
        request: &slug_bzlmod_v2::RepositoryMaterializationRequest,
    ) -> Option<&slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan> {
        use slug_bzlmod_v2::GeneratedRepositoryOrderedEffectRef as Effect;
        let RepositoryMaterializationKind::GeneratedFileEffects(plan) = &request.kind else {
            return None;
        };
        // Complete borrowed preflight also protects synthetic successful epochs.
        let mut paths = [None; GENERATED_PLAN_ROWS];
        let (mut count, mut path_sum, mut content_sum) = (0usize, 0usize, 0usize);
        for effect in plan.ordered_effects() {
            let Effect::File(file) = effect else {
                return None;
            };
            let raw = file.path();
            let path = Path::new(raw);
            if count == paths.len()
                || raw.len() > GENERATED_PLAN_PATH_BYTES
                || file.content().len() > GENERATED_PLAN_CONTENT_BYTES
                || raw.is_empty()
                || raw.contains('\\')
                || raw.contains('\0')
                || !raw
                    .split('/')
                    .all(|part| !part.is_empty() && part != "." && part != "..")
                || !path
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
            {
                return None;
            }
            path_sum = path_sum.checked_add(raw.len())?;
            content_sum = content_sum.checked_add(file.content().len())?;
            if path_sum > GENERATED_PLAN_PATH_SUM
                || content_sum > GENERATED_PLAN_CONTENT_SUM
                || paths[..count].iter().flatten().any(|other: &&str| {
                    path.starts_with(Path::new(other)) || Path::new(other).starts_with(path)
                })
            {
                return None;
            }
            paths[count] = Some(raw);
            count += 1;
        }
        (count != 0).then_some(plan)
    }
    fn generated_features_owner_signatures(
        &self,
        request: &slug_bzlmod_v2::RepositoryMaterializationRequest,
    ) -> Option<&'static [GeneratedFileSignature]> {
        let label = &request.repo_spec.rule_id.bzl_file;
        if !self.generated_features_file_effects
            || request.id.workspace != self.roots[0]
            || label.mapping_id().is_some()
        {
            return None;
        }
        let identity = (
            request.id.canonical_repo.as_str(),
            label.package().repo().as_str(),
            label.package().package().as_str(),
            label.target().as_str(),
            request.repo_spec.rule_id.rule_name.as_str(),
        );
        match identity {
            (
                "bazel_features++version_extension+bazel_features_globals",
                "bazel_features+",
                "private",
                "globals_repo.bzl",
                "globals_repo",
            ) if self.bazel_features_import_sources && self.additional[0].is_some() => {
                Some(&GENERATED_FEATURES_FILES)
            }
            (
                "bazel_features++version_extension+bazel_features_version",
                "bazel_features+",
                "private",
                "version_repo.bzl",
                "version_repo",
            ) if self.bazel_features_import_sources && self.additional[0].is_some() => {
                Some(&GENERATED_FEATURES_VERSION_FILES)
            }
            (
                "platforms+host_platform+host_platform",
                "platforms",
                "host",
                "extension.bzl",
                "host_platform_repo",
            ) if self.platforms_host_import_sources && request.repo_spec.attributes.is_empty() => {
                Some(&GENERATED_PLATFORMS_HOST_FILES)
            }
            (
                "rules_cc++compatibility_proxy+cc_compatibility_proxy",
                "rules_cc+",
                "cc",
                "extensions.bzl",
                "_compatibility_proxy_repo_rule",
            ) if self.rules_cc_import_sources
                && self.additional[2].is_some()
                && request.repo_spec.attributes.is_empty() =>
            {
                Some(&GENERATED_CC_PROXY_FILES)
            }
            #[cfg(target_os = "linux")]
            (
                "rules_java++compatibility_proxy+compatibility_proxy",
                "rules_java+",
                "java",
                "rules_java_deps.bzl",
                "_compatibility_proxy_repo_rule",
            ) if request.repo_spec.attributes.is_empty()
                && immutable_archive_preparation::native_java_proxy_binding(self) =>
            {
                Some(&GENERATED_JAVA_PROXY_FILES)
            }
            (
                "rules_rust++rust+rust_toolchains",
                "rules_rust+",
                "rust/private",
                "repository_utils.bzl",
                "toolchain_repository_hub",
            ) if self.rules_rust_defs_import_sources => Some(&GENERATED_RUST_TOOLCHAIN_HUB_FILES),
            (
                "bazel_tools+winsdk_configure+local_config_winsdk",
                "bazel_tools",
                "tools/res",
                "winsdk_configure.bzl",
                "winsdk_configure",
            ) if self.rules_cc_import_sources
                && self.additional[2].is_some()
                && request.repo_spec.attributes.is_empty() =>
            {
                Some(&GENERATED_WINSDK_FILES)
            }
            (
                "rules_cc++cc_configure_extension+local_config_cc_toolchains",
                "rules_cc+",
                "cc/private/toolchain",
                "cc_configure.bzl",
                "cc_autoconf_toolchains",
            ) if self.rules_cc_import_sources
                && self.additional[2].is_some()
                && request.repo_spec.attributes.is_empty() =>
            {
                Some(&GENERATED_CC_TOOLCHAINS_FILES)
            }
            (
                "rules_shell++sh_configure+local_config_shell",
                "rules_shell+",
                "shell/private/repositories",
                "sh_config.bzl",
                "sh_config",
            ) if self.rules_shell_import_sources
                && self.additional[4].is_some()
                && request.repo_spec.attributes.is_empty() =>
            {
                Some(&GENERATED_SHELL_CONFIG_FILES)
            }
            owner
                if owner == APPLE_GENERATED_DIAGNOSTIC_OWNER
                    && self.apple_support_import_sources
                    && self.additional[5].is_some()
                    && request.repo_spec.attributes.is_empty() =>
            {
                Some(&GENERATED_APPLE_TOOLCHAINS_FILES)
            }
            _ => None,
        }
    }

    fn first_denied_materialization_with_plan_matcher<'a>(
        &self,
        needs: &'a SourcePreparationNeeds,
        plan_matches: &impl Fn(
            &slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan,
            &[GeneratedFileSignature],
        ) -> bool,
    ) -> Option<(
        &'a slug_bzlmod_v2::RepositoryMaterializationRequest,
        &'static str,
    )> {
        for (_, request) in needs.repository_materializations().iter() {
            let logical_root = match &request.kind {
                RepositoryMaterializationKind::Local { logical_root } => logical_root,
                RepositoryMaterializationKind::Immutable => {
                    if immutable_archive_preparation::matches(self, request) {
                        continue;
                    }
                    return Some((request, "immutable_kind"));
                }
                RepositoryMaterializationKind::GeneratedFilesystemEffects(_) => {
                    return Some((request, "verified_archive_kind"));
                }
                RepositoryMaterializationKind::GeneratedFileEffects(plan) => {
                    #[cfg(target_os = "linux")]
                    if self.qualified_generated_file_plan(request).is_some() {
                        continue;
                    }
                    if self
                        .generated_features_owner_signatures(request)
                        .is_some_and(|expected| plan_matches(plan, expected))
                    {
                        continue;
                    }
                    return Some((request, "generated_kind"));
                }
            };
            let label = &request.repo_spec.rule_id.bzl_file;
            let attributes = &request.repo_spec.attributes;
            let checks = [
                (request.id.workspace == self.roots[0], "workspace"),
                (
                    self.bindings().any(|(name, canonical, root)| {
                        logical_root == root
                            && (request.id.canonical_repo.as_str() == canonical
                                || (name == "platforms"
                                    && request.id.canonical_repo.as_str() == "platforms"))
                    }),
                    "binding",
                ),
                (attributes.len() == 1, "attributes_count"),
                (
                    matches!(attributes.get("path"), Some(OverrideAttributeValue::String(path)) if Path::new(path.as_str()) == logical_root.as_path()),
                    "path_attribute",
                ),
                (
                    request.repo_spec.rule_id.rule_name == "local_repository",
                    "rule_name",
                ),
                (label.mapping_id().is_none(), "rule_mapping"),
                (
                    label.package().repo().as_str() == "bazel_tools",
                    "rule_repository",
                ),
                (
                    label.package().package().as_str() == "tools/build_defs/repo",
                    "rule_package",
                ),
                (label.target().as_str() == "local.bzl", "rule_target"),
            ];
            if let Some((_, reason)) = checks.into_iter().find(|(valid, _)| !valid) {
                return Some((request, reason));
            }
        }
        None
    }
    fn admits_repository_environment(
        &self,
        request: &slug_bzlmod_v2::NeedRepositoryEnvironmentNames,
    ) -> bool {
        if request.workspace() == &self.roots[0]
            && self.rules_rust_defs_import_sources
            && request.names().len() == OBSERVED_ENVIRONMENT_REQUEST_NAMES.len()
            && request
                .names()
                .iter()
                .zip(OBSERVED_ENVIRONMENT_REQUEST_NAMES)
                .all(|(actual, expected)| actual.as_str() == expected)
            && immutable_archive_preparation::native_swift_environment_binding(self)
        {
            return true;
        }
        request.workspace() == &self.roots[0]
            && !request.names().is_empty()
            && request.names().len()
                <= RULES_CC_ENVIRONMENT_NAMES.len()
                    + RULES_SHELL_ENVIRONMENT_NAMES.len()
                    + APPLE_SUPPORT_ENVIRONMENT_NAMES.len()
                    + RULES_JAVA_ENVIRONMENT_NAMES.len()
                    + RULES_PYTHON_ENVIRONMENT_NAMES.len()
            && request.names().iter().all(|name| {
                (self.rules_cc_import_sources
                    && self.additional[2].is_some()
                    && RULES_CC_ENVIRONMENT_NAMES.contains(&name.as_str()))
                    || (self.rules_shell_import_sources
                        && self.additional[4].is_some()
                        && RULES_SHELL_ENVIRONMENT_NAMES.contains(&name.as_str()))
                    || (self.apple_support_import_sources
                        && self.additional[5].is_some()
                        && APPLE_SUPPORT_ENVIRONMENT_NAMES.contains(&name.as_str()))
                    || (self.rules_rust_defs_import_sources
                        && immutable_archive_preparation::native_java_proxy_binding(self)
                        && RULES_JAVA_ENVIRONMENT_NAMES.contains(&name.as_str()))
                    || (self.rules_rust_defs_import_sources
                        && immutable_archive_preparation::native_python_environment_binding(self)
                        && RULES_PYTHON_ENVIRONMENT_NAMES.contains(&name.as_str()))
            })
    }
    fn environment_diagnostic<'a>(
        &self,
        needs: &'a SourcePreparationNeeds,
        denied: &Denied,
    ) -> Option<EnvironmentDiagnostic<'a>> {
        if denied.family != "environment" {
            return None;
        }
        let request = needs
            .repository_environment()
            .expect("environment refusal preserves its original typed Need");
        assert!(!request.names().is_empty());
        Some(EnvironmentDiagnostic {
            request,
            workspace_matches: request.workspace() == &self.roots[0],
        })
    }
    fn materialization_diagnostic<'a>(
        &self,
        needs: &'a SourcePreparationNeeds,
        denied: &Denied,
    ) -> Option<MaterializationDiagnostic<'a>> {
        if denied.family != "materialization" {
            return None;
        }
        let (request, reason) = self
            .first_denied_materialization(needs)
            .expect("materialization refusal preserves its original offender");
        Some(MaterializationDiagnostic::new(request, reason))
    }
    fn immutable_spec_diagnostic<'a>(
        &self,
        needs: &'a SourcePreparationNeeds,
        denied: &Denied,
    ) -> Option<ImmutableSpecDiagnostic<'a>> {
        if denied.family != "materialization" {
            return None;
        }
        let (request, reason) = self.first_denied_materialization(needs)?;
        (reason == "immutable_kind"
            && matches!(&request.kind, RepositoryMaterializationKind::Immutable))
        .then_some(ImmutableSpecDiagnostic { request })
    }
    fn generated_plan_diagnostic<'a>(
        &self,
        needs: &'a SourcePreparationNeeds,
        denied: &Denied,
    ) -> Option<GeneratedPlanDiagnostic<'a>> {
        if denied.family != "materialization" {
            return None;
        }
        let (request, reason) = self.first_denied_materialization(needs)?;
        let label = &request.repo_spec.rule_id.bzl_file;
        let exact_owner = matches!(
            (
                request.id.canonical_repo.as_str(),
                label.package().repo().as_str(),
                label.package().package().as_str(),
                label.target().as_str(),
                request.repo_spec.rule_id.rule_name.as_str()
            ),
            (
                "bazel_features++version_extension+bazel_features_globals",
                "bazel_features+",
                "private",
                "globals_repo.bzl",
                "globals_repo"
            ) | (
                "bazel_features++version_extension+bazel_features_version",
                "bazel_features+",
                "private",
                "version_repo.bzl",
                "version_repo"
            ) | (
                "platforms+host_platform+host_platform",
                "platforms",
                "host",
                "extension.bzl",
                "host_platform_repo"
            ) | (
                "rules_rust++rust+rust_toolchains",
                "rules_rust+",
                "rust/private",
                "repository_utils.bzl",
                "toolchain_repository_hub"
            ) | (
                "bazel_tools+winsdk_configure+local_config_winsdk",
                "bazel_tools",
                "tools/res",
                "winsdk_configure.bzl",
                "winsdk_configure"
            ) | (
                "rules_cc++cc_configure_extension+local_config_cc_toolchains",
                "rules_cc+",
                "cc/private/toolchain",
                "cc_configure.bzl",
                "cc_autoconf_toolchains"
            ) | (
                "rules_shell++sh_configure+local_config_shell",
                "rules_shell+",
                "shell/private/repositories",
                "sh_config.bzl",
                "sh_config"
            )
        ) || (
            request.id.canonical_repo.as_str(),
            label.package().repo().as_str(),
            label.package().package().as_str(),
            label.target().as_str(),
            request.repo_spec.rule_id.rule_name.as_str(),
        ) == APPLE_GENERATED_DIAGNOSTIC_OWNER
            || (self.rules_rust_defs_import_sources
                && immutable_archive_preparation::native_swift_environment_binding(self)
                && (
                    request.id.canonical_repo.as_str(),
                    label.package().repo().as_str(),
                    label.package().package().as_str(),
                    label.target().as_str(),
                    request.repo_spec.rule_id.rule_name.as_str(),
                ) == SWIFT_GENERATED_DIAGNOSTIC_OWNER);
        if reason != "generated_kind" || request.id.workspace != self.roots[0] || !exact_owner {
            return None;
        }
        let RepositoryMaterializationKind::GeneratedFileEffects(plan) = &request.kind else {
            unreachable!()
        };
        Some(GeneratedPlanDiagnostic { request, plan })
    }
    fn new(roots: [NormalizedAbsolutePath; 3]) -> Self {
        let files = roots
            .each_ref()
            .map(|root| NormalizedAbsolutePath::new(root.as_path().join("MODULE.bazel")).unwrap());
        Self {
            roots,
            files,
            additional: [None, None, None, None, None, None, None, None],
            visible_lockfile_metadata: false,
            repo_marker_metadata: false,
            ignore_file_bytes: false,
            rust_package_metadata: false,
            platforms_host_metadata: false,
            platforms_host_directory: false,
            platforms_host_import_sources: false,
            platforms_cpu_package_sources: false,
            platforms_os_package_sources: false,
            nightly_package_metadata: false,
            nightly_build_source: false,
            nightly_channel_source: false,
            probe_package_source: false,
            rules_rust_defs_source: false,
            rules_rust_defs_import_sources: false,
            bazel_features_import_sources: false,
            generated_features_file_effects: false,
            bazel_skylib_import_sources: false,
            rules_cc_import_sources: false,
            rules_shell_import_sources: false,
            apple_support_crosstool_metadata: false,
            apple_support_import_sources: false,
            offline_archive: None,
            offline_archive_module: None,
            java_offline_archive: None,
            python_offline_archive: None,
            kotlin_offline_archive: None,
            swift_offline_archive: None,
        }
    }
    fn with_visible_lockfile_metadata(mut self, choice: RegistryChoice) -> Self {
        self.visible_lockfile_metadata = matches!(choice, RegistryChoice::PreparedFile);
        self
    }
    fn with_repo_marker_metadata(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.repo_marker_metadata = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn with_ignore_file_bytes(mut self, registry: RegistryChoice, command: CommandChoice) -> Self {
        self.ignore_file_bytes = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn with_rust_package_metadata(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.rust_package_metadata = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn with_platforms_host_metadata(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.platforms_host_metadata = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_platforms_host_metadata(&self, path: &Path) -> bool {
        self.platforms_host_metadata
            && path
                .strip_prefix(self.roots[2].as_path())
                .is_ok_and(|relative| {
                    PLATFORMS_HOST_METADATA
                        .iter()
                        .any(|name| relative == Path::new(name))
                })
    }
    fn with_platforms_host_directory(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.platforms_host_directory = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_platforms_host_directory(&self, path: &Path) -> bool {
        self.platforms_host_directory
            && path
                .strip_prefix(self.roots[2].as_path())
                .is_ok_and(|relative| relative == Path::new("host"))
    }
    fn with_platforms_host_import_sources(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.platforms_host_import_sources = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_platforms_host_import_source(&self, path: &Path) -> bool {
        self.platforms_host_import_sources
            && path
                .strip_prefix(self.roots[2].as_path())
                .is_ok_and(|relative| {
                    PLATFORMS_HOST_IMPORTS
                        .iter()
                        .any(|name| relative == Path::new(name))
                })
    }
    fn with_platforms_cpu_package_sources(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.platforms_cpu_package_sources = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_platforms_cpu_package(&self, path: &Path, metadata: bool) -> bool {
        self.platforms_cpu_package_sources
            && path
                .strip_prefix(self.roots[2].as_path())
                .is_ok_and(|relative| {
                    let names = if metadata {
                        PLATFORMS_CPU_METADATA.as_slice()
                    } else {
                        PLATFORMS_CPU_SOURCES.as_slice()
                    };
                    names.iter().any(|name| relative == Path::new(name))
                })
    }
    fn with_platforms_os_package_sources(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.platforms_os_package_sources = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_platforms_os_package(&self, path: &Path, metadata: bool) -> bool {
        self.platforms_os_package_sources
            && path
                .strip_prefix(self.roots[2].as_path())
                .is_ok_and(|relative| {
                    let names = if metadata {
                        PLATFORMS_OS_METADATA.as_slice()
                    } else {
                        PLATFORMS_OS_SOURCES.as_slice()
                    };
                    names.iter().any(|name| relative == Path::new(name))
                })
    }
    fn admits_platforms_os_directory(&self, path: &Path) -> bool {
        self.platforms_os_package_sources
            && path
                .strip_prefix(self.roots[2].as_path())
                .is_ok_and(|relative| relative == Path::new("os"))
    }
    fn admits_platforms_cpu_directory(&self, path: &Path) -> bool {
        self.platforms_cpu_package_sources
            && path
                .strip_prefix(self.roots[2].as_path())
                .is_ok_and(|relative| relative == Path::new("cpu"))
    }
    fn with_nightly_package_metadata(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.nightly_package_metadata = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn with_nightly_build_source(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.nightly_build_source = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_nightly_build_source(&self, path: &Path) -> bool {
        self.nightly_build_source
            && path
                .strip_prefix(self.roots[1].as_path())
                .is_ok_and(|relative| {
                    relative == Path::new("rust/toolchain/channel/BUILD.bazel")
                        || relative == Path::new("rust/toolchain/channel/BUILD")
                })
    }
    fn with_nightly_channel_source(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.nightly_channel_source = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_nightly_channel_source(&self, path: &Path) -> bool {
        self.nightly_channel_source
            && path
                .strip_prefix(self.roots[1].as_path())
                .is_ok_and(|relative| relative == Path::new("rust/toolchain/channel/channel.bzl"))
    }
    fn with_probe_package_source(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.probe_package_source = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_probe_package_source(&self, path: &Path, metadata: bool) -> bool {
        self.probe_package_source
            && path
                .strip_prefix(self.roots[0].as_path())
                .is_ok_and(|relative| {
                    (metadata && relative == Path::new("pkg"))
                        || relative == Path::new("pkg/BUILD.bazel")
                        || relative == Path::new("pkg/BUILD")
                })
    }
    fn with_rules_rust_defs_source(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.rules_rust_defs_source = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_rules_rust_defs_source(&self, path: &Path) -> bool {
        self.rules_rust_defs_source
            && path
                .strip_prefix(self.roots[1].as_path())
                .is_ok_and(|relative| relative == Path::new("rust/defs.bzl"))
    }
    fn with_rules_rust_defs_import_sources(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.rules_rust_defs_import_sources = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_rules_rust_defs_import_source(&self, path: &Path, metadata: bool) -> bool {
        self.rules_rust_defs_import_sources
            && path
                .strip_prefix(self.roots[1].as_path())
                .is_ok_and(|relative| {
                    (metadata
                        && RULES_RUST_IMPORT_METADATA
                            .iter()
                            .any(|directory| relative == Path::new(directory)))
                        || RULES_RUST_DEFS_IMPORTS
                            .iter()
                            .any(|file| relative == Path::new(file))
                })
    }
    fn admits_rules_rust_defs_import_directory(&self, path: &Path) -> bool {
        self.rules_rust_defs_import_sources
            && path
                .strip_prefix(self.roots[1].as_path())
                .is_ok_and(|relative| relative == Path::new("rust"))
    }
    fn with_generated_features_file_effects(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.generated_features_file_effects = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn with_bazel_features_import_sources(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.bazel_features_import_sources = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_bazel_features_import_source(&self, path: &Path, metadata: bool) -> bool {
        self.bazel_features_import_sources
            && self.additional[0].as_ref().is_some_and(|module| {
                path.strip_prefix(module.root.as_path())
                    .is_ok_and(|relative| {
                        (metadata
                            && BAZEL_FEATURES_IMPORT_METADATA
                                .iter()
                                .any(|directory| relative == Path::new(directory)))
                            || BAZEL_FEATURES_IMPORTS
                                .iter()
                                .any(|file| relative == Path::new(file))
                    })
            })
    }
    fn with_bazel_skylib_import_sources(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.bazel_skylib_import_sources = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_bazel_skylib_import_source(&self, path: &Path, metadata: bool) -> bool {
        self.bazel_skylib_import_sources
            && self.additional[1].as_ref().is_some_and(|module| {
                path.strip_prefix(module.root.as_path())
                    .is_ok_and(|relative| {
                        (metadata
                            && BAZEL_SKYLIB_IMPORT_METADATA
                                .iter()
                                .any(|directory| relative == Path::new(directory)))
                            || BAZEL_SKYLIB_IMPORTS
                                .iter()
                                .any(|file| relative == Path::new(file))
                    })
            })
    }
    fn with_rules_cc_import_sources(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.rules_cc_import_sources = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_rules_cc_import_source(&self, path: &Path, metadata: bool) -> bool {
        self.rules_cc_import_sources
            && self.additional[2].as_ref().is_some_and(|module| {
                path.strip_prefix(module.root.as_path())
                    .is_ok_and(|relative| {
                        (metadata
                            && RULES_CC_IMPORT_METADATA
                                .iter()
                                .any(|directory| relative == Path::new(directory)))
                            || RULES_CC_IMPORTS
                                .iter()
                                .any(|file| relative == Path::new(file))
                    })
            })
    }
    fn with_rules_shell_import_sources(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.rules_shell_import_sources = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_rules_shell_import_source(&self, path: &Path, metadata: bool) -> bool {
        self.rules_shell_import_sources
            && self.additional[4].as_ref().is_some_and(|module| {
                path.strip_prefix(module.root.as_path())
                    .is_ok_and(|relative| {
                        (metadata
                            && RULES_SHELL_IMPORT_METADATA
                                .iter()
                                .any(|p| relative == Path::new(p)))
                            || RULES_SHELL_IMPORTS.iter().any(|p| relative == Path::new(p))
                    })
            })
    }
    fn with_apple_support_crosstool_metadata(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.apple_support_crosstool_metadata = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_apple_support_crosstool_metadata(&self, path: &Path) -> bool {
        self.apple_support_crosstool_metadata
            && self.additional[5].as_ref().is_some_and(|module| {
                path.strip_prefix(module.root.as_path())
                    .is_ok_and(|relative| {
                        APPLE_SUPPORT_CROSSTOOL_METADATA
                            .iter()
                            .any(|p| relative == Path::new(p))
                    })
            })
    }
    fn with_apple_support_import_sources(
        mut self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Self {
        self.apple_support_import_sources = matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe);
        self
    }
    fn admits_apple_support_import_source(&self, path: &Path) -> bool {
        self.apple_support_import_sources
            && self.additional[5].as_ref().is_some_and(|module| {
                path.strip_prefix(module.root.as_path())
                    .is_ok_and(|relative| {
                        APPLE_SUPPORT_IMPORTS
                            .iter()
                            .any(|p| relative == Path::new(p))
                    })
            })
    }
    fn source_limits(&self, registry: RegistryChoice) -> SourceServiceLimits {
        SourceServiceLimits {
            allow_network: false,
            registry_object_bytes: 1 << 20,
            registry_attempts: registry.registry_attempts(),
            registry_admitted_bytes: 16 << 20,
            source_attempts: if self.rules_rust_defs_import_sources {
                128
            } else {
                16
            },
            transferred_bytes: 16 << 20,
            decoded_bytes: 16 << 20,
            written_bytes: 16 << 20,
            live_buffer_bytes: 16 << 20,
            live_decoder_bytes: SourceServiceLimits::MAX_LIVE_DECODER_BYTES,
            blocking_threads: Some(2),
        }
    }
    // This explicit native continuation does not alter ordinary role profiles.
    fn native_source_limits(
        &self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> SourceServiceLimits {
        let mut limits = self.source_limits(registry);
        if matches!(registry, RegistryChoice::PreparedFile)
            && matches!(command, CommandChoice::PublicProbe)
            && self.rules_rust_defs_import_sources
        {
            limits.source_attempts = 256;
            if immutable_archive_preparation::native_byte_budget_backing(self) {
                limits.source_attempts = 512;
                limits.decoded_bytes = immutable_archive_preparation::PROTOBUF_NATIVE_BYTE_BUDGET;
                limits.written_bytes = immutable_archive_preparation::PROTOBUF_NATIVE_BYTE_BUDGET;
                if self.kotlin_offline_archive.is_some() {
                    limits.transferred_bytes =
                        immutable_archive_preparation::KOTLIN_NATIVE_TRANSFER_BUDGET;
                    limits.decoded_bytes = immutable_archive_preparation::KOTLIN_NATIVE_BYTE_BUDGET;
                    limits.written_bytes = immutable_archive_preparation::KOTLIN_NATIVE_BYTE_BUDGET;
                }
            }
        }
        limits
    }
    fn native_source_work_duration(
        &self,
        registry: RegistryChoice,
        command: CommandChoice,
    ) -> Duration {
        Duration::from_secs(
            if public_probe_preparation_tests::offline_archive_native_role(registry, command)
                && self.rules_rust_defs_import_sources
                && immutable_archive_preparation::native_byte_budget_backing(self)
            {
                26
            } else {
                5
            },
        )
    }
    fn source_scope(
        &self,
        workspace: NormalizedAbsolutePath,
        work_deadline: Instant,
        cleanup_deadline: Instant,
        limits: SourceServiceLimits,
    ) -> Result<Arc<SourceServiceScope>, SourceServiceError> {
        if self.offline_archive.is_some()
            || self.java_offline_archive.is_some()
            || self.python_offline_archive.is_some()
            || self.kotlin_offline_archive.is_some()
            || self.swift_offline_archive.is_some()
        {
            return SourceServiceScope::new_for_test_with_offline_archives(
                workspace,
                work_deadline,
                cleanup_deadline,
                limits,
                self.rules_rust_defs_import_sources
                    .then(|| self.roots[1].dupe()),
                [
                    self.offline_archive.clone(),
                    self.java_offline_archive
                        .as_ref()
                        .map(|b| b.backing.clone()),
                    self.python_offline_archive
                        .as_ref()
                        .map(|b| b.archive.backing.clone()),
                    self.kotlin_offline_archive
                        .as_ref()
                        .map(|b| b.archive.backing.clone()),
                    self.swift_offline_archive
                        .as_ref()
                        .map(|b| b.archive.backing.clone()),
                ],
                false,
            );
        }
        if self.rules_rust_defs_import_sources {
            SourceServiceScope::new_for_test_with_known_shas_allowance(
                workspace,
                work_deadline,
                cleanup_deadline,
                limits,
                self.roots[1].dupe(),
            )
        } else {
            SourceServiceScope::new_for_test(workspace, work_deadline, cleanup_deadline, limits)
        }
    }
    fn with_fourth(mut self, root: NormalizedAbsolutePath) -> Self {
        let file = NormalizedAbsolutePath::new(root.as_path().join("MODULE.bazel")).unwrap();
        self.additional[0] = Some(AdditionalModule { root, file });
        self
    }
    fn with_fifth(mut self, root: NormalizedAbsolutePath) -> Self {
        assert!(
            self.additional[0].is_some(),
            "fifth binding requires fourth"
        );
        let file = NormalizedAbsolutePath::new(root.as_path().join("MODULE.bazel")).unwrap();
        self.additional[1] = Some(AdditionalModule { root, file });
        self
    }
    fn with_sixth(mut self, root: NormalizedAbsolutePath) -> Self {
        assert!(
            self.additional[..2].iter().all(Option::is_some),
            "sixth binding requires fourth and fifth"
        );
        let file = NormalizedAbsolutePath::new(root.as_path().join("MODULE.bazel")).unwrap();
        self.additional[2] = Some(AdditionalModule { root, file });
        self
    }
    fn with_seventh(mut self, root: NormalizedAbsolutePath) -> Self {
        assert!(
            self.additional[..3].iter().all(Option::is_some),
            "seventh binding requires fourth, fifth and sixth"
        );
        let file = NormalizedAbsolutePath::new(root.as_path().join("MODULE.bazel")).unwrap();
        self.additional[3] = Some(AdditionalModule { root, file });
        self
    }
    fn with_eighth(mut self, root: NormalizedAbsolutePath) -> Self {
        assert!(
            self.additional[..4].iter().all(Option::is_some),
            "eighth binding requires fourth through seventh"
        );
        let file = NormalizedAbsolutePath::new(root.as_path().join("MODULE.bazel")).unwrap();
        self.additional[4] = Some(AdditionalModule { root, file });
        self
    }
    fn with_ninth(mut self, root: NormalizedAbsolutePath) -> Self {
        assert!(
            self.additional[..5].iter().all(Option::is_some),
            "ninth binding requires fourth through eighth"
        );
        let file = NormalizedAbsolutePath::new(root.as_path().join("MODULE.bazel")).unwrap();
        self.additional[5] = Some(AdditionalModule { root, file });
        self
    }
    fn with_tenth(mut self, root: NormalizedAbsolutePath) -> Self {
        assert!(
            self.additional[..6].iter().all(Option::is_some),
            "tenth binding requires fourth through ninth"
        );
        let file = NormalizedAbsolutePath::new(root.as_path().join("MODULE.bazel")).unwrap();
        self.additional[6] = Some(AdditionalModule { root, file });
        self
    }
    fn with_eleventh(mut self, root: NormalizedAbsolutePath) -> Self {
        assert!(
            self.additional[..7].iter().all(Option::is_some),
            "eleventh binding requires fourth through tenth"
        );
        let file = NormalizedAbsolutePath::new(root.as_path().join("MODULE.bazel")).unwrap();
        self.additional[7] = Some(AdditionalModule { root, file });
        self
    }
    fn roots(&self) -> impl Iterator<Item = &NormalizedAbsolutePath> {
        self.roots.iter().chain(
            self.additional
                .iter()
                .flatten()
                .map(|binding| &binding.root),
        )
    }
    fn files(&self) -> impl Iterator<Item = &NormalizedAbsolutePath> {
        self.files.iter().chain(
            self.additional
                .iter()
                .flatten()
                .map(|binding| &binding.file),
        )
    }
    fn bindings(
        &self,
    ) -> impl Iterator<Item = (&'static str, &'static str, &NormalizedAbsolutePath)> {
        [
            ("rules_rust", "rules_rust+", &self.roots[1]),
            ("platforms", "platforms+", &self.roots[2]),
        ]
        .into_iter()
        .chain(
            self.additional
                .iter()
                .enumerate()
                .filter_map(|(slot, binding)| {
                    binding.as_ref().map(|binding| {
                        (
                            ADDITIONAL_IDENTITIES[slot].0,
                            ADDITIONAL_IDENTITIES[slot].1,
                            &binding.root,
                        )
                    })
                }),
        )
    }
    fn admit(&self, needs: &SourcePreparationNeeds) -> Result<(), Denied> {
        self.admit_with_plan_matcher(needs, &generated_features_plan_matches)
    }
    fn admit_with_plan_matcher(
        &self,
        needs: &SourcePreparationNeeds,
        plan_matches: &impl Fn(
            &slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan,
            &[GeneratedFileSignature],
        ) -> bool,
    ) -> Result<(), Denied> {
        self.admit_with_matchers(needs, plan_matches, &|_| false)
    }
    fn admit_with_matchers(
        &self,
        needs: &SourcePreparationNeeds,
        plan_matches: &impl Fn(
            &slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan,
            &[GeneratedFileSignature],
        ) -> bool,
        namespace_matches: &impl Fn(&PathObservationDemand) -> bool,
    ) -> Result<(), Denied> {
        let refusal = |family| Denied {
            family,
            path: None,
            operation: "none",
        };
        if needs.scratch_elf_metadata_requests().is_some() {
            return Err(refusal("scratch"));
        }
        if needs
            .root_module_bootstrap_request()
            .is_some_and(|r| r.workspace != self.roots[0])
        {
            return Err(refusal("bootstrap"));
        }
        if needs
            .repository_environment()
            .is_some_and(|request| !self.admits_repository_environment(request))
        {
            return Err(refusal("environment"));
        }
        if !needs.selected_extension_downloads().is_empty() {
            return Err(refusal("download"));
        }
        if !needs.repository_executes().is_empty() {
            return Err(refusal("execute"));
        }
        if self
            .first_denied_materialization_with_plan_matcher(needs, plan_matches)
            .is_some()
        {
            return Err(refusal("materialization"));
        }
        if let Some((demand, family)) =
            self.first_denied_path_with_namespace_matcher(needs, namespace_matches)
        {
            return Err(Denied {
                family,
                path: Some(demand.path().dupe()),
                operation: path_operation_code(&demand.operation()),
            });
        }
        Ok(())
    }
    fn first_denied_path_with_namespace_matcher<'a>(
        &self,
        needs: &'a SourcePreparationNeeds,
        namespace_matches: &impl Fn(&PathObservationDemand) -> bool,
    ) -> Option<(&'a PathObservationDemand, &'static str)> {
        if let Some(paths) = needs.path_observations() {
            for demand in paths.demands() {
                let operation = demand.operation();
                if demand.namespace() != PathObservationNamespace::Host {
                    if namespace_matches(demand) {
                        continue;
                    }
                    return Some((demand, "namespace"));
                }
                let path = demand.path().as_path();
                let allowed = match operation {
                    PathObservationOperation::FileBytes | PathObservationOperation::FileDigest => {
                        self.files().any(|file| file.as_path() == path)
                            || (operation == PathObservationOperation::FileBytes
                                && (self.admits_nightly_build_source(path)
                                    || self.admits_nightly_channel_source(path)
                                    || self.admits_probe_package_source(path, false)
                                    || self.admits_rules_rust_defs_source(path)
                                    || self.admits_rules_rust_defs_import_source(path, false)
                                    || self.admits_bazel_features_import_source(path, false)
                                    || self.admits_bazel_skylib_import_source(path, false)
                                    || self.admits_rules_cc_import_source(path, false)
                                    || self.admits_rules_shell_import_source(path, false)
                                    || self.admits_apple_support_import_source(path)
                                    || self.admits_platforms_host_import_source(path)
                                    || self.admits_platforms_cpu_package(path, false)
                                    || self.admits_platforms_os_package(path, false)))
                            || (self.ignore_file_bytes
                                && operation == PathObservationOperation::FileBytes
                                && path.file_name().is_some_and(|name| name == ".bazelignore")
                                && self
                                    .roots()
                                    .any(|root| path.parent() == Some(root.as_path())))
                    }
                    PathObservationOperation::Lstat => {
                        self.files().any(|file| file.as_path().starts_with(path))
                            || self.admits_nightly_build_source(path)
                            || self.admits_nightly_channel_source(path)
                            || self.admits_probe_package_source(path, true)
                            || self.admits_rules_rust_defs_source(path)
                            || self.admits_rules_rust_defs_import_source(path, true)
                            || self.admits_bazel_features_import_source(path, true)
                            || self.admits_bazel_skylib_import_source(path, true)
                            || self.admits_rules_cc_import_source(path, true)
                            || self.admits_rules_shell_import_source(path, true)
                            || self.admits_apple_support_crosstool_metadata(path)
                            || self.admits_apple_support_import_source(path)
                            || (self.visible_lockfile_metadata
                                && path.parent() == Some(self.roots[0].as_path())
                                && path
                                    .file_name()
                                    .is_some_and(|name| name == "MODULE.bazel.lock"))
                            || (self.repo_marker_metadata
                                && path.file_name().is_some_and(|name| name == "REPO.bazel")
                                && self
                                    .roots()
                                    .any(|root| path.parent() == Some(root.as_path())))
                            || self.admits_platforms_host_import_source(path)
                            || self.admits_platforms_host_metadata(path)
                            || self.admits_platforms_cpu_package(path, true)
                            || self.admits_platforms_os_package(path, true)
                            || (self.rust_package_metadata
                                && path.parent() == Some(self.roots[1].as_path())
                                && path.file_name().is_some_and(|name| name == "rust"))
                            || (self.nightly_package_metadata
                                && path.strip_prefix(self.roots[1].as_path()).is_ok_and(
                                    |relative| {
                                        relative == Path::new("rust/toolchain")
                                            || relative == Path::new("rust/toolchain/channel")
                                    },
                                ))
                            || self.roots().any(|root| {
                                path.parent() == Some(root.as_path())
                                    && matches!(
                                        path.file_name().and_then(|n| n.to_str()),
                                        Some(".bazelignore" | "BUILD" | "BUILD.bazel")
                                    )
                            })
                    }
                    PathObservationOperation::DirectoryEntries
                        if self.admits_rules_rust_defs_import_directory(path)
                            || self.admits_platforms_host_directory(path)
                            || self.admits_platforms_cpu_directory(path)
                            || self.admits_platforms_os_directory(path) =>
                    {
                        true
                    }
                    _ => return Some((demand, "operation")),
                };
                if !allowed {
                    return Some((demand, "path"));
                }
            }
        }
        None
    }
}

#[derive(Default)]
struct Milestones {
    calls: u64,
    preparations: u64,
    effective_empty: bool,
    source: Option<Weak<[u8]>>,
    additional_source: [Option<Weak<[u8]>>; 8],
    additional_bytes: [Option<(usize, bool)>; 8],
    selected_reported: bool,
    registry_policy_checked: bool,
    bytes: usize,
    hash_match: bool,
    anchor: Option<&'static str>,
    anchor_outer: Option<Discriminant<ObservedPathFrontierError>>,
    mapping: Option<&'static str>,
    refusal: Option<SelectedSourceRefusal>,
    denied: Option<Denied>,
}
const ENVIRONMENT_NAME_LIMIT: usize = 32;
const ENVIRONMENT_FIELD_BYTES: usize = 1024;
const ENVIRONMENT_AGGREGATE_BYTES: usize = 4096;
const ENVIRONMENT_MARKER_BYTES: usize = 16384;
struct EnvironmentDiagnostic<'a> {
    request: &'a slug_bzlmod_v2::NeedRepositoryEnvironmentNames,
    workspace_matches: bool,
}
impl EnvironmentDiagnostic<'_> {
    fn bounds(&self) -> (bool, Option<usize>) {
        if self.request.names().len() > ENVIRONMENT_NAME_LIMIT {
            return (false, None);
        }
        let workspace = self.request.workspace().as_path().as_os_str().as_bytes();
        let mut fields_fit = workspace.len() <= ENVIRONMENT_FIELD_BYTES;
        let names_bytes = self.request.names().iter().fold(Some(0usize), |sum, name| {
            fields_fit &= name.len() <= ENVIRONMENT_FIELD_BYTES;
            sum.and_then(|sum| sum.checked_add(name.len()))
        });
        let aggregate_fits = names_bytes
            .and_then(|sum| sum.checked_add(workspace.len()))
            .is_some_and(|sum| sum <= ENVIRONMENT_AGGREGATE_BYTES);
        (fields_fit && aggregate_fits, names_bytes)
    }
}
impl fmt::Display for EnvironmentDiagnostic<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        use fmt::Write;
        // All bounded field checks precede any output; no clipped rows are emitted.
        let (captured, names_bytes) = self.bounds();
        let workspace = self.request.workspace().as_path().as_os_str().as_bytes();
        let mut writer = MaterializationWriter {
            writer: formatter,
            bytes: 0,
            limit: ENVIRONMENT_MARKER_BYTES,
        };
        write!(
            writer,
            "WP1024_ENVIRONMENT capture={} workspace_matches={} workspace_len={} workspace_hex={} names_count={} names_bytes=",
            if captured {
                "captured"
            } else {
                "bounds_refused"
            },
            self.workspace_matches,
            workspace.len(),
            BorrowedHex(captured.then_some(workspace)),
            self.request.names().len()
        )?;
        match names_bytes {
            Some(bytes) => write!(writer, "{bytes}")?,
            None => writer.write_str("none")?,
        }
        if captured {
            for (index, name) in self.request.names().iter().enumerate() {
                write!(
                    writer,
                    "\nWP1024_ENVIRONMENT_NAME ordinal={} name_len={} name_hex={}",
                    index + 1,
                    name.len(),
                    BorrowedHex(Some(name.as_bytes()))
                )?;
            }
        }
        Ok(())
    }
}
#[derive(Clone)]
struct ModuleRoot {
    bodies: Arc<Bodies>,
    expected_registry: Option<RegistryUrls>,
    milestones: Arc<Mutex<Milestones>>,
}
#[derive(Clone)]
struct ModuleTerminal {
    mapping: ObservedHostRootRepositoryMapping,
    source: Arc<[u8]>,
    certificate: SourceCertificate,
}
fn refusal() -> NativeDemandSessionError {
    NativeDemandSessionError::Computation(anyhow::anyhow!("bounded module prerequisite refusal"))
}
impl ModuleRoot {
    fn need(
        &self,
        needs: SourcePreparationNeeds,
    ) -> Result<SourcePreparationOutcome<ModuleTerminal>, NativeDemandSessionError> {
        if let Err(denied) = self.bodies.admit(&needs) {
            if let Some(diagnostic) = self.bodies.environment_diagnostic(&needs, &denied) {
                println!("{diagnostic}");
            }
            self.milestones.lock().unwrap().denied = Some(denied);
            return Err(refusal());
        }
        Ok(SourcePreparationOutcome::Need(needs))
    }
}
#[async_trait]
impl NativeCommandRoot for ModuleRoot {
    type Terminal = ModuleTerminal;
    fn initializes_request_revision(&self) -> bool {
        true
    }
    fn allows_empty_terminal(&self) -> bool {
        true
    }
    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        ObservedSelectionAssociation::SelectedDependencySuperset
    }
    fn event_reconciliation_policy(&self, _: &Self::Terminal) -> EventReconciliationPolicy {
        EventReconciliationPolicy::SourceCertifiedCurrentClosure
    }
    fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        Some(terminal.mapping.observations())
    }
    fn source_certificate<'a>(
        &self,
        terminal: &'a Self::Terminal,
    ) -> Option<&'a SourceCertificate> {
        Some(&terminal.certificate)
    }
    async fn compute(
        &self,
        tx: &mut dice::DiceTransaction,
    ) -> Result<SourcePreparationOutcome<ModuleTerminal>, NativeDemandSessionError> {
        self.milestones.lock().unwrap().calls += 1;
        let policy = tx
            .compute(&RootModuleCommandPolicyKey {
                workspace: self.bodies.roots[0].as_path().to_owned(),
            })
            .await
            .map_err(|_| refusal())?;
        let exact = self.bodies.bindings().all(|(name, _, root)| {
            policy
                .command_module_overrides()
                .any(|(actual, path)| actual == name && path == root.as_path())
        });
        let mode = tx
            .compute(&slug_bzlmod_v2::RootModuleLockfileModeKey {
                workspace: self.bodies.roots[0].as_path().to_owned(),
            })
            .await
            .map_err(|_| refusal())?;
        if !exact || mode != slug_bzlmod_v2::RootModuleLockfileMode::from(LockfileMode::Off) {
            return Err(refusal());
        }
        if let Some(expected) = &self.expected_registry {
            let actual = tx
                .compute(&RootModuleRegistryUrlsKey {
                    workspace: self.bodies.roots[0].as_path().to_owned(),
                })
                .await
                .map_err(|_| refusal())?;
            if !registry_policy_matches(&actual, expected) {
                return Err(refusal());
            }
            self.milestones.lock().unwrap().registry_policy_checked = true;
        }
        self.milestones.lock().unwrap().effective_empty = true;
        self.milestones.lock().unwrap().anchor = Some("need");
        let anchor = tx
            .compute(&RootModuleLoadingAnchorObservationKey::new(
                self.bodies.roots[0].dupe(),
            ))
            .await
            .map_err(|_| {
                self.milestones.lock().unwrap().anchor = Some("compute_refusal");
                refusal()
            })?;
        let anchor = match anchor {
            SourcePreparationOutcome::Need(needs) => return self.need(needs),
            SourcePreparationOutcome::Complete(Err(error)) => {
                let mut state = self.milestones.lock().unwrap();
                state.anchor = Some("outer_refusal");
                state.anchor_outer = Some(std::mem::discriminant(&error));
                return Err(refusal());
            }
            SourcePreparationOutcome::Complete(Ok(anchor)) => anchor,
        };
        if anchor.result().is_err() {
            self.milestones.lock().unwrap().anchor = Some("semantic_refusal");
            return Err(refusal());
        }
        let source = anchor
            .observations()
            .observations()
            .iter()
            .find_map(|(demand, value)| {
                if demand.namespace() == PathObservationNamespace::Host
                    && demand.path() == &self.bodies.files[0]
                    && demand.operation() == PathObservationOperation::FileBytes
                {
                    if let PathObservationResult::FileBytes(PathOperationResult::Present(bytes)) =
                        value.as_ref()
                    {
                        if root_bytes(bytes) {
                            return Some(bytes.clone());
                        }
                    }
                }
                None
            });
        let Some(source) = source else {
            self.milestones.lock().unwrap().anchor = Some("coverage_refusal");
            return Err(refusal());
        };
        {
            let mut state = self.milestones.lock().unwrap();
            state.preparations += 1;
            state.source.get_or_insert_with(|| Arc::downgrade(&source));
            state.bytes = source.len();
            state.hash_match = root_bytes(&source);
            state.anchor = Some("complete");
            if !state.hash_match {
                return Err(refusal());
            }
            state.mapping = Some("need");
        }
        let observed = tx
            .compute(&HostRootRepositoryMappingObservationKey::new(
                self.bodies.roots[0].dupe(),
            ))
            .await
            .map_err(|_| refusal())?;
        let mapping = match observed {
            SourcePreparationOutcome::Need(needs) => return self.need(needs),
            SourcePreparationOutcome::Complete(Err(error)) => {
                let mut state = self.milestones.lock().unwrap();
                state.mapping = Some("outer_refusal");
                state.refusal = Some(error.selected_source_refusal());
                return Err(refusal());
            }
            SourcePreparationOutcome::Complete(Ok(mapping)) => mapping,
        };
        for (slot, binding) in self.bodies.additional.iter().enumerate() {
            if let Some(bytes) = binding
                .as_ref()
                .and_then(|binding| observed_bytes(mapping.observations(), &binding.file))
            {
                let mut state = self.milestones.lock().unwrap();
                state.additional_source[slot].get_or_insert_with(|| Arc::downgrade(bytes));
                state.additional_bytes[slot] = Some((bytes.len(), additional_bytes(slot, bytes)));
            }
        }
        if let Err(error) = mapping.result().as_ref() {
            let mut state = self.milestones.lock().unwrap();
            state.mapping = Some("semantic_refusal");
            state.refusal = Some(error.selected_source_refusal());
            if self.bodies.additional[0].is_some() {
                state.selected_reported = true;
                drop(state);
                report_selected(error.selected_module_registry_file());
            }
            return Err(refusal());
        }
        let covered = mapping.observations().observations().iter().any(|(demand, value)| {
            demand.namespace() == PathObservationNamespace::Host && demand.path() == &self.bodies.files[2]
                && demand.operation() == PathObservationOperation::FileBytes
                && matches!(value.as_ref(), PathObservationResult::FileBytes(PathOperationResult::Present(bytes)) if platforms_bytes(bytes))
        });
        let root_covered = mapping.observations().observations().iter().any(|(demand, value)| {
            demand.namespace() == PathObservationNamespace::Host
                && demand.path() == &self.bodies.files[0]
                && demand.operation() == PathObservationOperation::FileBytes
                && matches!(value.as_ref(), PathObservationResult::FileBytes(PathOperationResult::Present(bytes)) if root_bytes(bytes) && Arc::ptr_eq(bytes, &source))
        });
        let additional_covered =
            self.bodies
                .additional
                .iter()
                .enumerate()
                .all(|(slot, binding)| {
                    binding.as_ref().is_none_or(|binding| {
                        observed_bytes(mapping.observations(), &binding.file)
                            .is_some_and(|bytes| additional_bytes(slot, bytes))
                    })
                })
                && (self.bodies.additional[0].is_none()
                    || observed_bytes(mapping.observations(), &self.bodies.files[1]).is_some_and(
                        |bytes| {
                            bytes.len() == 4481
                                && sha2::Sha256::digest(bytes).as_slice() == RULES_SHA
                        },
                    ));
        if !covered || !root_covered || !additional_covered {
            self.milestones.lock().unwrap().mapping = Some("coverage_refusal");
            return Err(refusal());
        }
        let certificate =
            SourceCertificate::from_epoch(mapping.observations().dupe()).map_err(|_| {
                self.milestones.lock().unwrap().mapping = Some("certificate_refusal");
                refusal()
            })?;
        self.milestones.lock().unwrap().mapping = Some("complete");
        Ok(SourcePreparationOutcome::Complete(ModuleTerminal {
            mapping,
            source,
            certificate,
        }))
    }
}

fn observed_bytes<'a>(
    epoch: &'a PathObservationEpoch,
    path: &NormalizedAbsolutePath,
) -> Option<&'a Arc<[u8]>> {
    epoch.observations().iter().find_map(|(demand, value)| {
        if demand.namespace() == PathObservationNamespace::Host
            && demand.path() == path
            && demand.operation() == PathObservationOperation::FileBytes
        {
            if let PathObservationResult::FileBytes(PathOperationResult::Present(bytes)) =
                value.as_ref()
            {
                return Some(bytes);
            }
        }
        None
    })
}
fn report_selected(selected: Option<(&str, &str, &slug_bzlmod_v2::RegistryFileUrl)>) {
    let Some((name, version, url)) = selected else {
        println!(
            "WP945_SELECTED capture=missing name_len=none name_hex=none version_len=none version_hex=none url_len=none url_hex=none"
        );
        return;
    };
    let values = [name.as_bytes(), version.as_bytes(), url.as_str().as_bytes()];
    let captured = values
        .iter()
        .all(|value| value.len() <= REGISTRY_IDENTITY_BYTES);
    println!(
        "WP945_SELECTED capture={} name_len={} name_hex={} version_len={} version_hex={} url_len={} url_hex={}",
        if captured {
            "captured"
        } else {
            "bounds_refused"
        },
        values[0].len(),
        RegistryHex(captured.then_some(values[0])),
        values[1].len(),
        RegistryHex(captured.then_some(values[1])),
        values[2].len(),
        RegistryHex(captured.then_some(values[2]))
    );
}

#[test]
fn visible_lockfile_metadata_need_is_opt_in_and_root_lstat_only() {
    let normalized = |path: &str| NormalizedAbsolutePath::new(Path::new(path)).unwrap();
    let make = || {
        Bodies::new([
            normalized("/fixture"),
            normalized("/rules"),
            normalized("/platforms"),
        ])
    };
    let need = |namespace, path: &str, operation| {
        let path = normalized(path);
        let demand = match operation {
            PathObservationOperation::WindowsLongPath => {
                assert_eq!(namespace, PathObservationNamespace::Host);
                PathObservationDemand::windows_long_path(path, Arc::from([b'x' as u16]))
            }
            PathObservationOperation::WindowsOptionPathLongName => {
                assert_eq!(namespace, PathObservationNamespace::Host);
                PathObservationDemand::windows_option_path_long_name(path, Arc::from([b'x' as u16]))
            }
            _ => PathObservationDemand::new(namespace, path, operation),
        };
        SourcePreparationNeeds::path(NeedPathObservations::singleton(demand))
    };
    let lock = need(
        PathObservationNamespace::Host,
        "/fixture/MODULE.bazel.lock",
        PathObservationOperation::Lstat,
    );
    assert!(make().admit(&lock).is_err());
    let closed = make().with_visible_lockfile_metadata(RegistryChoice::DefaultBcr);
    let denied = closed.admit(&lock).unwrap_err();
    assert_eq!((denied.family, denied.operation), ("path", "lstat"));
    let admitted = make().with_visible_lockfile_metadata(RegistryChoice::PreparedFile);
    assert!(admitted.admit(&lock).is_ok());
    let mut progress_calls = 0;
    for path in [
        "/other/MODULE.bazel.lock",
        "/rules/MODULE.bazel.lock",
        "/platforms/MODULE.bazel.lock",
        "/fixture/MODULE.bazel.lock.other",
        "/fixture/MODULE.bazel.lock/child",
    ] {
        let foreign = need(
            PathObservationNamespace::Host,
            path,
            PathObservationOperation::Lstat,
        );
        let mixed = lock.try_union(&foreign).unwrap();
        if admitted.admit(&mixed).is_ok() {
            progress_calls += 1;
        }
        let denied = admitted.admit(&mixed).unwrap_err();
        assert_eq!((denied.family, denied.operation), ("path", "lstat"));
        assert_eq!(denied.path.unwrap().as_path(), Path::new(path));
    }
    for operation in [
        PathObservationOperation::FileBytes,
        PathObservationOperation::FileDigest,
        PathObservationOperation::ReadLink,
        PathObservationOperation::DirectoryEntries,
        PathObservationOperation::WindowsLongPath,
        PathObservationOperation::WindowsOptionPathLongName,
    ] {
        let code = path_operation_code(&operation);
        let denied = admitted
            .admit(&need(
                PathObservationNamespace::Host,
                "/fixture/MODULE.bazel.lock",
                operation,
            ))
            .unwrap_err();
        assert_eq!(denied.operation, code);
        assert_eq!(
            denied.path.unwrap().as_path(),
            Path::new("/fixture/MODULE.bazel.lock")
        );
    }
    let denied = admitted
        .admit(&need(
            PathObservationNamespace::Materialization(
                slug_workspace_v2::PathObservationInstanceId::new(1),
            ),
            "/fixture/MODULE.bazel.lock",
            PathObservationOperation::Lstat,
        ))
        .unwrap_err();
    assert_eq!((denied.family, denied.operation), ("namespace", "lstat"));
    let mixed = lock
        .try_union(&SourcePreparationNeeds::root_module_bootstrap(
            slug_bzlmod_v2::RootModuleBootstrapRequest {
                workspace: normalized("/other"),
            },
        ))
        .unwrap();
    if admitted.admit(&mixed).is_ok() {
        progress_calls += 1;
    }
    let denied = admitted.admit(&mixed).unwrap_err();
    assert_eq!((denied.family, denied.operation), ("bootstrap", "none"));
    assert!(denied.path.is_none());
    assert_eq!(progress_calls, 0);
}

#[test]
fn complete_need_admission_refuses_mixed_and_wrong_operation_before_progress() {
    let normalized = |path: &str| NormalizedAbsolutePath::new(Path::new(path)).unwrap();
    let bodies = Bodies::new([
        normalized("/fixture"),
        normalized("/rules"),
        normalized("/platforms"),
    ]);
    let paths = |path: &str, operation| {
        SourcePreparationNeeds::path(NeedPathObservations::singleton(PathObservationDemand::new(
            PathObservationNamespace::Host,
            normalized(path),
            operation,
        )))
    };
    let body = paths(
        "/platforms/MODULE.bazel",
        PathObservationOperation::FileBytes,
    );
    assert!(bodies.admit(&body).is_ok());
    for path in [
        "/",
        "/platforms",
        "/platforms/MODULE.bazel",
        "/rules/BUILD.bazel",
        "/fixture/.bazelignore",
    ] {
        assert!(
            bodies
                .admit(&paths(path, PathObservationOperation::Lstat))
                .is_ok()
        );
    }
    assert!(
        bodies
            .admit(&paths(
                "/rules/MODULE.bazel",
                PathObservationOperation::FileDigest
            ))
            .is_ok()
    );
    let mut progress_calls = 0;
    for excluded in [
        paths("/platforms/REPO.bazel", PathObservationOperation::Lstat),
        paths(
            "/platforms/BUILD.bazel",
            PathObservationOperation::FileBytes,
        ),
        paths(
            "/platforms/MODULE.bazel",
            PathObservationOperation::ReadLink,
        ),
        paths("/platforms", PathObservationOperation::DirectoryEntries),
        paths(
            "/platforms/MODULE.bazel",
            PathObservationOperation::FileBytes,
        )
        .try_union(&SourcePreparationNeeds::root_module_bootstrap(
            slug_bzlmod_v2::RootModuleBootstrapRequest {
                workspace: normalized("/other"),
            },
        ))
        .unwrap(),
        SourcePreparationNeeds::path(NeedPathObservations::singleton(PathObservationDemand::new(
            PathObservationNamespace::Materialization(
                slug_workspace_v2::PathObservationInstanceId::new(1),
            ),
            normalized("/platforms/MODULE.bazel"),
            PathObservationOperation::FileBytes,
        ))),
    ] {
        let mixed = body.try_union(&excluded).unwrap();
        if bodies.admit(&mixed).is_ok() {
            progress_calls += 1;
        }
        assert!(bodies.admit(&mixed).is_err());
    }
    let mut local = (*local_native_request(&bodies.roots[0], "platforms", "/platforms")).clone();
    assert!(
        bodies
            .admit(&SourcePreparationNeeds::repository(local.clone()))
            .is_ok()
    );
    local.id.canonical_repo = slug_identity_v2::CanonicalRepoName::new("platforms++").unwrap();
    assert!(
        bodies
            .admit(
                &body
                    .try_union(&SourcePreparationNeeds::repository(local.clone()))
                    .unwrap()
            )
            .is_err()
    );
    local.id.canonical_repo = slug_identity_v2::CanonicalRepoName::new("platforms").unwrap();
    local.kind = RepositoryMaterializationKind::Immutable;
    assert!(
        bodies
            .admit(&SourcePreparationNeeds::repository(local.clone()))
            .is_err()
    );
    local.kind = RepositoryMaterializationKind::Local {
        logical_root: normalized("/other"),
    };
    assert!(
        bodies
            .admit(&SourcePreparationNeeds::repository(local.clone()))
            .is_err()
    );
    local.kind = RepositoryMaterializationKind::Local {
        logical_root: normalized("/platforms"),
    };
    local.id.workspace = normalized("/other");
    assert!(
        bodies
            .admit(&SourcePreparationNeeds::repository(local.clone()))
            .is_err()
    );
    local.id.workspace = normalized("/fixture");
    local.repo_spec.rule_id.rule_name = "http_archive".into();
    assert!(
        bodies
            .admit(&SourcePreparationNeeds::repository(local))
            .is_err()
    );
    let budget = slug_workspace_v2::ImageDescriptorBudget::new(4096);
    let anchor =
        slug_workspace_v2::ImageChargedPath::pin_existing(normalized("/platforms"), &budget)
            .unwrap();
    let leaf = slug_workspace_v2::ImageChargedPath::pin_existing(
        normalized("/platforms/MODULE.bazel"),
        &budget,
    )
    .unwrap();
    let image = PathObservationDemand::input_image(
        PathObservationNamespace::Host,
        leaf,
        slug_workspace_v2::ImageObservationRequest::new(
            anchor,
            slug_workspace_v2::ImageObservationOperation::Lstat,
        ),
    )
    .unwrap();
    assert!(
        bodies
            .admit(
                &body
                    .try_union(&SourcePreparationNeeds::path(
                        NeedPathObservations::singleton(image)
                    ))
                    .unwrap()
            )
            .is_err()
    );
    assert_eq!(progress_calls, 0);
    assert!(
        bodies
            .admit(&SourcePreparationNeeds::root_module_bootstrap(
                slug_bzlmod_v2::RootModuleBootstrapRequest {
                    workspace: normalized("/fixture")
                }
            ))
            .is_ok()
    );
}

#[test]
fn fourth_module_need_admission_is_opt_in_and_exact() {
    let normalized = |path: &str| NormalizedAbsolutePath::new(Path::new(path)).unwrap();
    let bodies = Bodies::new([
        normalized("/fixture"),
        normalized("/rules"),
        normalized("/platforms"),
    ]);
    let need = |path: &str, operation| {
        SourcePreparationNeeds::path(NeedPathObservations::singleton(PathObservationDemand::new(
            PathObservationNamespace::Host,
            normalized(path),
            operation,
        )))
    };
    let body = need(
        "/features/MODULE.bazel",
        PathObservationOperation::FileBytes,
    );
    let local = (*local_native_request(&bodies.roots[0], "bazel_features+", "/features")).clone();
    assert!(bodies.admit(&body).is_err());
    assert!(
        bodies
            .admit(&SourcePreparationNeeds::repository(local.clone()))
            .is_err()
    );
    let bodies = bodies.with_fourth(normalized("/features"));
    assert!(bodies.admit(&body).is_ok());
    assert!(
        bodies
            .admit(&need(
                "/features/MODULE.bazel",
                PathObservationOperation::FileDigest
            ))
            .is_ok()
    );
    for path in [
        "/features",
        "/features/MODULE.bazel",
        "/features/BUILD",
        "/features/BUILD.bazel",
        "/features/.bazelignore",
    ] {
        assert!(
            bodies
                .admit(&need(path, PathObservationOperation::Lstat))
                .is_ok()
        );
    }
    assert!(
        bodies
            .admit(&SourcePreparationNeeds::repository(local.clone()))
            .is_ok()
    );
    let original = need("/fixture/MODULE.bazel", PathObservationOperation::FileBytes);
    let foreign =
        SourcePreparationNeeds::path(NeedPathObservations::singleton(PathObservationDemand::new(
            PathObservationNamespace::Materialization(
                slug_workspace_v2::PathObservationInstanceId::new(2),
            ),
            normalized("/features/MODULE.bazel"),
            PathObservationOperation::FileBytes,
        )));
    let mut progress_calls = 0;
    for excluded in [
        need(
            "/features_extra/MODULE.bazel",
            PathObservationOperation::FileBytes,
        ),
        need("/features/BUILD.bazel", PathObservationOperation::FileBytes),
        need("/features/REPO.bazel", PathObservationOperation::Lstat),
        need("/features/MODULE.bazel", PathObservationOperation::ReadLink),
        need("/features", PathObservationOperation::DirectoryEntries),
        foreign,
    ] {
        let mixed = original.try_union(&excluded).unwrap();
        if bodies.admit(&mixed).is_ok() {
            progress_calls += 1;
        }
        assert!(bodies.admit(&mixed).is_err());
    }
    for case in 0..7 {
        let mut wrong = local.clone();
        match case {
            0 => {
                wrong.id.canonical_repo =
                    slug_identity_v2::CanonicalRepoName::new("bazel_features").unwrap()
            }
            1 => wrong.id.workspace = normalized("/other"),
            2 => wrong.kind = RepositoryMaterializationKind::Immutable,
            3 => {
                wrong.kind = RepositoryMaterializationKind::Local {
                    logical_root: normalized("/other"),
                }
            }
            4 => wrong.repo_spec.rule_id.rule_name = "http_archive".into(),
            5 => {
                Arc::make_mut(&mut wrong.repo_spec.attributes).insert(
                    "path".into(),
                    OverrideAttributeValue::String("/other".into()),
                );
            }
            6 => {
                wrong.repo_spec.rule_id.bzl_file =
                    CanonicalLabel::parse("@@other//tools/build_defs/repo:local.bzl").unwrap()
            }
            _ => unreachable!(),
        }
        let mixed = original
            .try_union(&SourcePreparationNeeds::repository(wrong))
            .unwrap();
        if bodies.admit(&mixed).is_ok() {
            progress_calls += 1;
        }
        assert!(bodies.admit(&mixed).is_err());
    }
    assert_eq!(progress_calls, 0);
}

#[test]
fn fifth_module_need_admission_is_opt_in_and_exact() {
    additional_module_need_admission(ModuleMode::Five);
}

#[test]
fn sixth_module_need_admission_is_opt_in_and_exact() {
    additional_module_need_admission(ModuleMode::Six);
}

#[test]
fn seventh_module_need_admission_is_opt_in_and_exact() {
    additional_module_need_admission(ModuleMode::Seven);
}

#[test]
fn eighth_module_need_admission_is_opt_in_and_exact() {
    additional_module_need_admission(ModuleMode::Eight);
    public_probe_preparation_tests::rules_shell_import_sources_matrix();
}

#[test]
fn ninth_module_need_admission_is_opt_in_and_exact() {
    additional_module_need_admission(ModuleMode::Nine);
}

#[test]
fn tenth_module_need_admission_is_opt_in_and_exact() {
    additional_module_need_admission(ModuleMode::Ten);
}

#[test]
fn eleventh_module_need_admission_is_opt_in_and_exact() {
    additional_module_need_admission(ModuleMode::Eleven);
}

fn additional_module_need_admission(mode: ModuleMode) {
    let slot = match mode {
        ModuleMode::Five => 1,
        ModuleMode::Six => 2,
        ModuleMode::Seven => 3,
        ModuleMode::Eight => 4,
        ModuleMode::Nine => 5,
        ModuleMode::Ten => 6,
        ModuleMode::Eleven => 7,
        _ => unreachable!(),
    };
    let roots = [
        "/features",
        "/skylib",
        "/cc",
        "/license",
        "/shell",
        "/apple",
        "/metadata",
        "/buildozer",
    ];
    let paths = match mode {
        ModuleMode::Five => [
            "/",
            "/skylib",
            "/skylib/MODULE.bazel",
            "/skylib/BUILD",
            "/skylib/BUILD.bazel",
            "/skylib/.bazelignore",
        ],
        ModuleMode::Six => [
            "/",
            "/cc",
            "/cc/MODULE.bazel",
            "/cc/BUILD",
            "/cc/BUILD.bazel",
            "/cc/.bazelignore",
        ],
        ModuleMode::Seven => [
            "/",
            "/license",
            "/license/MODULE.bazel",
            "/license/BUILD",
            "/license/BUILD.bazel",
            "/license/.bazelignore",
        ],
        ModuleMode::Eight => [
            "/",
            "/shell",
            "/shell/MODULE.bazel",
            "/shell/BUILD",
            "/shell/BUILD.bazel",
            "/shell/.bazelignore",
        ],
        ModuleMode::Nine => [
            "/",
            "/apple",
            "/apple/MODULE.bazel",
            "/apple/BUILD",
            "/apple/BUILD.bazel",
            "/apple/.bazelignore",
        ],
        ModuleMode::Ten => [
            "/",
            "/metadata",
            "/metadata/MODULE.bazel",
            "/metadata/BUILD",
            "/metadata/BUILD.bazel",
            "/metadata/.bazelignore",
        ],
        ModuleMode::Eleven => [
            "/",
            "/buildozer",
            "/buildozer/MODULE.bazel",
            "/buildozer/BUILD",
            "/buildozer/BUILD.bazel",
            "/buildozer/.bazelignore",
        ],
        _ => unreachable!(),
    };
    let excluded_paths = match mode {
        ModuleMode::Five => [
            "/skylib_extra/MODULE.bazel",
            "/skylib/BUILD.bazel",
            "/skylib/REPO.bazel",
            "/skylib/MODULE.bazel",
        ],
        ModuleMode::Six => [
            "/cc_extra/MODULE.bazel",
            "/cc/BUILD.bazel",
            "/cc/REPO.bazel",
            "/cc/MODULE.bazel",
        ],
        ModuleMode::Seven => [
            "/license_extra/MODULE.bazel",
            "/license/BUILD.bazel",
            "/license/REPO.bazel",
            "/license/MODULE.bazel",
        ],
        ModuleMode::Eight => [
            "/shell_extra/MODULE.bazel",
            "/shell/BUILD.bazel",
            "/shell/REPO.bazel",
            "/shell/MODULE.bazel",
        ],
        ModuleMode::Nine => [
            "/apple_extra/MODULE.bazel",
            "/apple/BUILD.bazel",
            "/apple/REPO.bazel",
            "/apple/MODULE.bazel",
        ],
        ModuleMode::Ten => [
            "/metadata_extra/MODULE.bazel",
            "/metadata/BUILD.bazel",
            "/metadata/REPO.bazel",
            "/metadata/MODULE.bazel",
        ],
        ModuleMode::Eleven => [
            "/buildozer_extra/MODULE.bazel",
            "/buildozer/BUILD.bazel",
            "/buildozer/REPO.bazel",
            "/buildozer/MODULE.bazel",
        ],
        _ => unreachable!(),
    };
    let (name, canonical) = ADDITIONAL_IDENTITIES[slot];
    let normalized = |path: &str| NormalizedAbsolutePath::new(Path::new(path)).unwrap();
    let base = || {
        Bodies::new([
            normalized("/fixture"),
            normalized("/rules"),
            normalized("/platforms"),
        ])
    };
    let need = |path: &str, operation| {
        SourcePreparationNeeds::path(NeedPathObservations::singleton(PathObservationDemand::new(
            PathObservationNamespace::Host,
            normalized(path),
            operation,
        )))
    };
    let configured = |count| {
        let mut bodies = base();
        if count >= 1 {
            bodies = bodies.with_fourth(normalized(roots[0]));
        }
        if count >= 2 {
            bodies = bodies.with_fifth(normalized(roots[1]));
        }
        if count >= 3 {
            bodies = bodies.with_sixth(normalized(roots[2]));
        }
        if count >= 4 {
            bodies = bodies.with_seventh(normalized(roots[3]));
        }
        if count >= 5 {
            bodies = bodies.with_eighth(normalized(roots[4]));
        }
        if count >= 6 {
            bodies = bodies.with_ninth(normalized(roots[5]));
        }
        if count >= 7 {
            bodies = bodies.with_tenth(normalized(roots[6]));
        }
        if count >= 8 {
            bodies = bodies.with_eleventh(normalized(roots[7]));
        }
        bodies
    };
    let body = need(paths[2], PathObservationOperation::FileBytes);
    let local = (*local_native_request(&normalized("/fixture"), canonical, roots[slot])).clone();
    for count in 0..=slot {
        let bodies = configured(count);
        assert!(bodies.admit(&body).is_err());
        assert!(
            bodies
                .admit(&SourcePreparationNeeds::repository(local.clone()))
                .is_err()
        );
    }
    for count in 0..slot {
        assert!(
            std::panic::catch_unwind(|| match mode {
                ModuleMode::Five => configured(count).with_fifth(normalized(roots[slot])),
                ModuleMode::Six => configured(count).with_sixth(normalized(roots[slot])),
                ModuleMode::Seven => configured(count).with_seventh(normalized(roots[slot])),
                ModuleMode::Eight => configured(count).with_eighth(normalized(roots[slot])),
                ModuleMode::Nine => configured(count).with_ninth(normalized(roots[slot])),
                ModuleMode::Ten => configured(count).with_tenth(normalized(roots[slot])),
                ModuleMode::Eleven => configured(count).with_eleventh(normalized(roots[slot])),
                _ => unreachable!(),
            })
            .is_err()
        );
    }
    let bodies = configured(slot + 1);
    assert!(bodies.admit(&body).is_ok());
    assert!(
        bodies
            .admit(&need(paths[2], PathObservationOperation::FileDigest))
            .is_ok()
    );
    for path in paths {
        assert!(
            bodies
                .admit(&need(path, PathObservationOperation::Lstat))
                .is_ok()
        );
    }
    assert!(
        bodies
            .admit(&SourcePreparationNeeds::repository(local.clone()))
            .is_ok()
    );
    let original = need("/fixture/MODULE.bazel", PathObservationOperation::FileBytes);
    for excluded in [
        need(excluded_paths[0], PathObservationOperation::FileBytes),
        need(excluded_paths[1], PathObservationOperation::FileBytes),
        need(excluded_paths[2], PathObservationOperation::Lstat),
        need(excluded_paths[3], PathObservationOperation::ReadLink),
    ] {
        assert!(
            bodies
                .admit(&original.try_union(&excluded).unwrap())
                .is_err()
        );
    }
    let reject_local = |wrong| {
        assert!(
            bodies
                .admit(
                    &original
                        .try_union(&SourcePreparationNeeds::repository(wrong))
                        .unwrap()
                )
                .is_err()
        );
    };
    for case in [0, 1, 2, 3, 4, 5, 6, 9] {
        let mut wrong = local.clone();
        match case {
            0 => wrong.id.canonical_repo = slug_identity_v2::CanonicalRepoName::new(name).unwrap(),
            1 => wrong.id.workspace = normalized("/other"),
            2 => wrong.kind = RepositoryMaterializationKind::Immutable,
            3 => {
                let path = "/other";
                wrong.kind = RepositoryMaterializationKind::Local {
                    logical_root: normalized(path),
                };
                Arc::make_mut(&mut wrong.repo_spec.attributes)
                    .insert("path".into(), OverrideAttributeValue::String(path.into()));
            }
            4 => wrong.repo_spec.rule_id.rule_name = "http_archive".into(),
            5 => {
                Arc::make_mut(&mut wrong.repo_spec.attributes).insert(
                    "path".into(),
                    OverrideAttributeValue::String("/other".into()),
                );
            }
            6 => {
                wrong.repo_spec.rule_id.bzl_file =
                    CanonicalLabel::parse("@@other//tools/build_defs/repo:local.bzl").unwrap()
            }
            9 => {
                Arc::make_mut(&mut wrong.repo_spec.attributes)
                    .insert("extra".into(), OverrideAttributeValue::String("x".into()));
            }
            _ => unreachable!(),
        }
        reject_local(wrong);
    }
    for prior in 0..slot {
        let mut wrong = local.clone();
        wrong.id.canonical_repo =
            slug_identity_v2::CanonicalRepoName::new(ADDITIONAL_IDENTITIES[prior].1).unwrap();
        reject_local(wrong);
        let mut wrong = local.clone();
        wrong.kind = RepositoryMaterializationKind::Local {
            logical_root: normalized(roots[prior]),
        };
        Arc::make_mut(&mut wrong.repo_spec.attributes).insert(
            "path".into(),
            OverrideAttributeValue::String(roots[prior].into()),
        );
        reject_local(wrong);
    }
}

#[test]
#[ignore = "frozen scoped native MODULE preparation observation"]
fn native_root_module_and_normal_mapping_prerequisite() {
    observe_native_modules(ModuleMode::Three);
}

#[test]
#[ignore = "frozen scoped four-root native MODULE readiness observation"]
fn native_four_root_local_module_and_mapping_prerequisite() {
    observe_native_modules(ModuleMode::Four);
}

#[test]
#[ignore = "frozen scoped five-root native MODULE readiness observation"]
fn native_five_root_local_module_and_mapping_prerequisite() {
    observe_native_modules(ModuleMode::Five);
}

#[test]
#[ignore = "frozen scoped six-root explicit local MODULE readiness observation"]
fn native_six_root_local_module_and_mapping_prerequisite() {
    observe_native_modules(ModuleMode::Six);
}

#[test]
#[ignore = "frozen scoped seven-root normal Local MODULE readiness observation"]
fn native_seven_root_local_module_and_mapping_prerequisite() {
    observe_native_modules(ModuleMode::Seven);
}

#[test]
#[ignore = "frozen scoped eight-root normal Local MODULE readiness observation"]
fn native_eight_root_local_module_and_mapping_prerequisite() {
    observe_native_modules(ModuleMode::Eight);
}

#[test]
#[ignore = "frozen scoped nine-root explicit Local MODULE readiness observation"]
fn native_nine_root_local_module_and_mapping_prerequisite() {
    observe_native_modules(ModuleMode::Nine);
}

#[test]
#[ignore = "frozen scoped ten-root normal Local MODULE readiness observation"]
fn native_ten_root_local_module_and_mapping_prerequisite() {
    observe_native_modules(ModuleMode::Ten);
}

#[test]
#[ignore = "frozen scoped eleven-root normal Local MODULE readiness observation"]
fn native_eleven_root_local_module_and_mapping_prerequisite() {
    observe_native_modules(ModuleMode::Eleven);
}

#[test]
#[ignore = "frozen scoped eleven-root prepared file-registry readiness observation"]
fn native_eleven_root_prepared_file_registry_and_mapping_prerequisite() {
    observe_native_modules_with_registry(ModuleMode::Eleven, RegistryChoice::PreparedFile);
}
fn observe_native_modules(mode: ModuleMode) {
    observe_native_modules_with_registry(mode, RegistryChoice::DefaultBcr);
}
fn observe_native_modules_with_registry(mode: ModuleMode, registry_choice: RegistryChoice) {
    observe_native_command(mode, registry_choice, CommandChoice::Modules);
}
fn observe_native_command(
    mode: ModuleMode,
    registry_choice: RegistryChoice,
    command: CommandChoice,
) {
    observe_native_command_inner(mode, registry_choice, command, None);
}
fn observe_native_command_inner(
    mode: ModuleMode,
    registry_choice: RegistryChoice,
    command: CommandChoice,
    module_arena_observer: Option<Arc<slug_loading_v2::ModuleArenaObserver>>,
) {
    phase("baseline");
    let host_directory_requested = match std::env::var("SLUG_NATIVE_PLATFORMS_HOST_DIRECTORY") {
        Ok(value) if value == "true" => true,
        Ok(value) if value == "false" => false,
        Err(std::env::VarError::NotPresent) => false,
        _ => panic!("host directory opt-in must be exactly true or false"),
    };
    let apple_crosstool_requested =
        match std::env::var("SLUG_NATIVE_APPLE_SUPPORT_CROSSTOOL_METADATA") {
            Ok(value) if value == "true" => true,
            Ok(value) if value == "false" => false,
            Err(std::env::VarError::NotPresent) => false,
            _ => panic!("Apple metadata opt-in must be exactly true or false"),
        };
    let apple_imports_requested = match std::env::var("SLUG_NATIVE_APPLE_SUPPORT_IMPORT_SOURCES") {
        Ok(value) if value == "true" => true,
        Ok(value) if value == "false" => false,
        Err(std::env::VarError::NotPresent) => false,
        _ => panic!("Apple source opt-in must be exactly true or false"),
    };
    let offline_archive_requested = match std::env::var("SLUG_NATIVE_PROTOBUF_OFFLINE_ARCHIVE") {
        Ok(value) if value == "true" => true,
        Ok(value) if value == "false" => false,
        Err(std::env::VarError::NotPresent) => false,
        _ => panic!("offline archive opt-in must be exactly true or false"),
    };
    assert!(
        !offline_archive_requested
            || public_probe_preparation_tests::offline_archive_native_role(
                registry_choice,
                command
            ),
        "offline archive requires PreparedFile/PublicProbe"
    );
    let workspace = NormalizedAbsolutePath::new(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/v2_oracle/fixtures/rules-rust-073-toolchain-owner/workspace"),
    )
    .unwrap();
    let registry_urls = registry_choice.urls(|| {
        let expected = NormalizedAbsolutePath::new(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/wp954/registry"),
        )
        .unwrap();
        prepared_file_registry(
            &std::env::var("SLUG_NATIVE_FILE_REGISTRY_ROOT").expect("frozen registry root"),
            expected.as_path(),
        )
        .expect("exact prepared file registry")
    });
    let request_registry = match registry_choice {
        RegistryChoice::DefaultBcr => "https://bcr.bazel.build/",
        RegistryChoice::PreparedFile => registry_urls.as_slice()[0].as_str(),
    };
    let root = |name| {
        let spelling = std::env::var(name).expect("frozen supervisor root");
        assert!(spelling.len() <= 1024 && !spelling.chars().any(char::is_whitespace));
        let normalized = NormalizedAbsolutePath::new(Path::new(&spelling)).unwrap();
        assert_eq!(normalized.as_path(), Path::new(&spelling));
        normalized
    };
    let mut bodies = Bodies::new([
        workspace.clone(),
        root("SLUG_NATIVE_RULES_RUST_ROOT"),
        root("SLUG_NATIVE_PLATFORMS_ROOT"),
    ])
    .with_visible_lockfile_metadata(registry_choice)
    .with_repo_marker_metadata(registry_choice, command)
    .with_ignore_file_bytes(registry_choice, command)
    .with_rust_package_metadata(registry_choice, command)
    .with_platforms_host_metadata(registry_choice, command)
    .with_platforms_host_import_sources(registry_choice, command)
    .with_platforms_cpu_package_sources(registry_choice, command)
    .with_platforms_os_package_sources(registry_choice, command)
    .with_nightly_package_metadata(registry_choice, command)
    .with_nightly_build_source(registry_choice, command)
    .with_nightly_channel_source(registry_choice, command)
    .with_probe_package_source(registry_choice, command)
    .with_rules_rust_defs_source(registry_choice, command)
    .with_rules_rust_defs_import_sources(registry_choice, command)
    .with_bazel_features_import_sources(registry_choice, command)
    .with_generated_features_file_effects(registry_choice, command)
    .with_bazel_skylib_import_sources(registry_choice, command)
    .with_rules_cc_import_sources(registry_choice, command)
    .with_rules_shell_import_sources(registry_choice, command);
    if host_directory_requested {
        bodies = bodies.with_platforms_host_directory(registry_choice, command);
    }
    if apple_crosstool_requested {
        bodies = bodies.with_apple_support_crosstool_metadata(registry_choice, command);
    }
    if apple_imports_requested {
        bodies = bodies.with_apple_support_import_sources(registry_choice, command);
    }
    for slot in 0..mode.additional_count() {
        let extra_root = root(ADDITIONAL_ENV[slot]);
        bodies = match slot {
            0 => bodies.with_fourth(extra_root),
            1 => bodies.with_fifth(extra_root),
            2 => bodies.with_sixth(extra_root),
            3 => bodies.with_seventh(extra_root),
            4 => bodies.with_eighth(extra_root),
            5 => bodies.with_ninth(extra_root),
            6 => bodies.with_tenth(extra_root),
            7 => bodies.with_eleventh(extra_root),
            _ => unreachable!(),
        };
        let (prefix, field) = ADDITIONAL_MARKERS[slot];
        println!(
            "{prefix}_REQUEST {field}={}",
            bodies.additional[slot]
                .as_ref()
                .unwrap()
                .root
                .as_path()
                .display()
        );
    }
    if offline_archive_requested {
        let archive = root("SLUG_NATIVE_PROTOBUF_ARCHIVE_PATH");
        let module = root("SLUG_NATIVE_PROTOBUF_MODULE_PATH");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/v2_oracle/fixtures/configured-cli-authentic/mirror/github.com/protocolbuffers/protobuf/releases/download/v33.4/protobuf-33.4.bazel.tar.gz");
        let prepared = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/wp954/registry/modules/protobuf/33.4/MODULE.bazel");
        assert_eq!(
            archive,
            NormalizedAbsolutePath::new(fixture).unwrap(),
            "qualified original archive backing"
        );
        assert_eq!(
            module,
            NormalizedAbsolutePath::new(prepared).unwrap(),
            "qualified original MODULE backing"
        );
        let backing = OfflineArchiveBacking::new(
            immutable_archive_preparation::PROTOBUF_URL,
            immutable_archive_preparation::PROTOBUF_DIGEST,
            archive,
        );
        bodies = immutable_archive_preparation::configure(
            bodies,
            registry_choice,
            command,
            backing,
            module,
        );
        let project = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let archive = NormalizedAbsolutePath::new(
            project
                .join("tests/v2_oracle/fixtures/configured-cli-authentic/mirror")
                .join(
                    immutable_archive_preparation::JAVA_URL
                        .strip_prefix("https://")
                        .unwrap(),
                ),
        )
        .unwrap();
        let module = NormalizedAbsolutePath::new(
            project.join(immutable_archive_preparation::JAVA_PREPARED_MODULE),
        )
        .unwrap();
        bodies = immutable_archive_preparation::configure_java(
            bodies,
            registry_choice,
            command,
            OfflineArchiveBacking::new(
                immutable_archive_preparation::JAVA_URL,
                immutable_archive_preparation::JAVA_DIGEST,
                archive,
            ),
            module,
        );
        bodies = immutable_archive_preparation::configure_python(
            bodies,
            registry_choice,
            command,
            OfflineArchiveBacking::new(
                immutable_archive_preparation::PYTHON_URL,
                immutable_archive_preparation::PYTHON_DIGEST,
                NormalizedAbsolutePath::new(
                    project
                        .join("tests/v2_oracle/fixtures/configured-cli-authentic/mirror")
                        .join(
                            immutable_archive_preparation::PYTHON_URL
                                .strip_prefix("https://")
                                .unwrap(),
                        ),
                )
                .unwrap(),
            ),
            NormalizedAbsolutePath::new(
                project.join(immutable_archive_preparation::PYTHON_PREPARED_MODULE),
            )
            .unwrap(),
            NormalizedAbsolutePath::new(
                project.join(immutable_archive_preparation::PYTHON_PREPARED_PATCH),
            )
            .unwrap(),
        );
        bodies = immutable_archive_preparation::configure_kotlin(
            bodies,
            registry_choice,
            command,
            OfflineArchiveBacking::new(
                immutable_archive_preparation::KOTLIN_URL,
                immutable_archive_preparation::KOTLIN_DIGEST,
                NormalizedAbsolutePath::new(
                    project
                        .join("tests/v2_oracle/fixtures/configured-cli-authentic/mirror")
                        .join(
                            immutable_archive_preparation::KOTLIN_URL
                                .strip_prefix("https://")
                                .unwrap(),
                        ),
                )
                .unwrap(),
            ),
            NormalizedAbsolutePath::new(
                project.join(immutable_archive_preparation::KOTLIN_PREPARED_MODULE),
            )
            .unwrap(),
            NormalizedAbsolutePath::new(
                project.join(immutable_archive_preparation::KOTLIN_PREPARED_PATCH),
            )
            .unwrap(),
        );
        bodies = immutable_archive_preparation::configure_swift(
            bodies,
            registry_choice,
            command,
            OfflineArchiveBacking::new(
                immutable_archive_preparation::SWIFT_URL,
                immutable_archive_preparation::SWIFT_DIGEST,
                NormalizedAbsolutePath::new(
                    project
                        .join("tests/v2_oracle/fixtures/configured-cli-authentic/mirror")
                        .join(
                            immutable_archive_preparation::SWIFT_URL
                                .strip_prefix("https://")
                                .unwrap(),
                        ),
                )
                .unwrap(),
            ),
            NormalizedAbsolutePath::new(
                project.join(immutable_archive_preparation::SWIFT_PREPARED_MODULE),
            )
            .unwrap(),
            NormalizedAbsolutePath::new(
                project.join(immutable_archive_preparation::SWIFT_PREPARED_PATCH),
            )
            .unwrap(),
        );
    }
    let bodies = Arc::new(bodies);
    println!(
        "WP942_REQUEST workspace={} rules_root={} platforms_root={} registry={} lockfile=off local_overrides=true",
        workspace.as_path().display(),
        bodies.roots[1].as_path().display(),
        bodies.roots[2].as_path().display(),
        request_registry
    );
    let visible_lockfile_metadata = bodies.visible_lockfile_metadata;
    let platforms_host_metadata = bodies.platforms_host_metadata;
    let platforms_host_directory = bodies.platforms_host_directory;
    let platforms_host_import_sources = bodies.platforms_host_import_sources;
    let rules_shell_import_sources = bodies.rules_shell_import_sources;
    let apple_support_crosstool_metadata = bodies.apple_support_crosstool_metadata;
    let apple_support_import_sources = bodies.apple_support_import_sources;
    let platforms_cpu_package_sources = bodies.platforms_cpu_package_sources;
    let platforms_os_package_sources = bodies.platforms_os_package_sources;
    let features_import_sources = bodies.bazel_features_import_sources;
    let features_root_present = bodies.additional[0].is_some();
    let start = Instant::now();
    let work_duration = bodies.native_source_work_duration(registry_choice, command);
    let limits = bodies.native_source_limits(registry_choice, command);
    let scope = SourceServiceScope::new_for_test_with_offline_archives(
        workspace.clone(),
        start + work_duration,
        start + work_duration + Duration::from_secs(3),
        limits,
        bodies
            .rules_rust_defs_import_sources
            .then(|| bodies.roots[1].dupe()),
        [
            bodies.offline_archive.clone(),
            bodies
                .java_offline_archive
                .as_ref()
                .map(|b| b.backing.clone()),
            bodies
                .python_offline_archive
                .as_ref()
                .map(|b| b.archive.backing.clone()),
            bodies
                .kotlin_offline_archive
                .as_ref()
                .map(|b| b.archive.backing.clone()),
            bodies
                .swift_offline_archive
                .as_ref()
                .map(|b| b.archive.backing.clone()),
        ],
        true,
    )
    .unwrap();
    scope.arm_copy_counts_for_test();
    let allowance = scope.known_shas_allowance_for_test();
    assert_eq!(allowance.is_some(), bodies.rules_rust_defs_import_sources);
    if let Some((selected_root, _)) = allowance {
        assert_eq!(selected_root, &bodies.roots[1]);
        assert!(std::ptr::eq(
            selected_root.as_path(),
            bodies.roots[1].as_path()
        ));
    }
    println!(
        "WP1017_HOST_OBJECT default_bytes=1048576 selected_bytes={} root_slot=1 relative=rust/private/known_shas.bzl enabled={}",
        allowance.map_or(1 << 20, |(_, maximum)| maximum),
        allowance.is_some(),
    );
    if matches!(registry_choice, RegistryChoice::PreparedFile) {
        println!(
            "WP955_LIMITS registry_attempts={} source_attempts={} live_buffer_bytes={}",
            limits.registry_attempts, limits.source_attempts, limits.live_buffer_bytes
        );
    }
    let scope_weak = Arc::downgrade(&scope);
    let (recorder, arm_error) = match scope.arm_registry_association_for_test() {
        Ok(r) => (Some(r), None),
        Err(e) => (None, Some(e)),
    };
    let recorder_weak = recorder.as_ref().map(Arc::downgrade);
    #[cfg(feature = "native-probe-observer")]
    let activity = runtime_activity::RuntimeActivity::install();
    #[cfg(feature = "native-probe-observer")]
    let construction = activity.construction();
    let (mut runtime, constructor_error) = if arm_error.is_none() {
        match WorkspaceRuntime::new_with_source_services(
            workspace.as_path(),
            ProcessHostOwner::native(),
            WorkspaceSourceServices::Diagnostic(scope.clone()),
        ) {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(e)),
        }
    } else {
        (None, None)
    };
    // Declared after runtime: unwind disables capture before runtime destruction.
    // Earlier scratch locals can still drop first on panic; no cleanup-owner claim.
    #[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
    let _callsite_teardown = allocation_callsites::teardown_guard();
    #[cfg(feature = "native-probe-observer")]
    construction.finish();
    #[cfg(feature = "native-probe-observer")]
    if let Some(runtime) = &mut runtime {
        activity.attach(runtime);
    }
    if let Some(runtime) = &mut runtime {
        runtime.module_arena_observer = module_arena_observer;
    }
    let budgets = runtime.as_mut().map(|runtime| {
        let descriptor = slug_workspace_v2::ImageDescriptorBudget::new(16 << 20);
        runtime.image_resources =
            crate::runtime::input_image::WorkspaceImageResources::new(descriptor.clone(), 16 << 20);
        runtime.scratch_resources = slug_bzlmod_v2::SelectedScratchResources::new(
            slug_bzlmod_v2::SelectedScratchPayloadBudget::new(16 << 20),
            descriptor,
        );
        assert!(
            runtime
                .image_resources
                .descriptor_budget()
                .same_instance(runtime.scratch_resources.descriptor_budget())
        );
        (
            runtime.image_resources.clone(),
            runtime.scratch_resources.clone(),
        )
    });
    phase("after_runtime");
    resources("before_command", budgets.as_ref());
    let milestones = Arc::new(Mutex::new(Milestones::default()));
    let mut policy_error = false;
    let mut outcome = None;
    let mut probe_report = ProbeReport::default();
    if matches!(command, CommandChoice::PublicProbe) {
        assert!(matches!(mode, ModuleMode::Eleven));
        assert!(matches!(registry_choice, RegistryChoice::PreparedFile));
        println!("WP958_REQUEST role=public_probe target=//pkg:probe channel=nightly");
    }
    if let Some(runtime) = &runtime {
        let mut overrides: [Option<String>; 10] = Default::default();
        for (slot, (name, _, root)) in bodies.bindings().enumerate() {
            overrides[slot] = Some(format!("{name}={}", root.as_path().display()));
        }
        match BzlmodCommandPolicyKey::from_flags_with_module_overrides(
            None,
            false,
            workspace.as_path(),
            overrides.iter().filter_map(Option::as_deref),
        ) {
            Err(_) => policy_error = true,
            Ok(policy) => {
                if matches!(command, CommandChoice::PublicProbe) {
                    outcome = Some(ObservationOutcome::Probe(
                        public_probe_preparation_tests::prepare_and_drive(
                            runtime,
                            bodies,
                            policy,
                            &registry_urls,
                            milestones.clone(),
                            &mut probe_report,
                        ),
                    ));
                } else {
                    let mut request = NativeDemandRequestInputBundle::normalized_initial();
                    request.command_policy = policy;
                    request.lockfile_mode = LockfileMode::Off;
                    request.registry_urls = registry_urls.dupe();
                    outcome = Some(ObservationOutcome::Modules(
                        runtime.drive_command(
                            request,
                            ModuleRoot {
                                bodies,
                                expected_registry: matches!(
                                    registry_choice,
                                    RegistryChoice::PreparedFile
                                )
                                .then(|| registry_urls.dupe()),
                                milestones: milestones.clone(),
                            },
                        ),
                    ));
                }
            }
        }
    }
    phase("after_command");
    let stage = if arm_error.is_some() {
        "arm_refusal"
    } else if constructor_error.is_some() {
        "constructor_refusal"
    } else if policy_error {
        "policy_refusal"
    } else if matches!(command, CommandChoice::PublicProbe) {
        outcome.as_ref().unwrap().stage()
    } else if outcome.as_ref().is_some_and(ObservationOutcome::is_ok) {
        "mapping_complete"
    } else {
        "native_refusal"
    };
    println!("WP942_STAGE {stage}");
    if let Some(outcome) = &outcome {
        outcome.report_native();
    } else {
        println!("WP942_NATIVE kind=unavailable attempts=unavailable roots=unavailable");
    }
    if matches!(command, CommandChoice::PublicProbe) {
        let early_kind = if arm_error.is_some() {
            "source_service"
        } else if let Some(error) = &constructor_error {
            if error.downcast_ref::<SourceServiceError>().is_some() {
                "source_service"
            } else if error.downcast_ref::<std::io::Error>().is_some() {
                "io"
            } else {
                "anyhow"
            }
        } else if policy_error {
            "module_overrides"
        } else {
            "unavailable"
        };
        probe_report.report(stage, early_kind, outcome.as_ref());
        println!(
            "WP1021_RULES_SHELL_SOURCES enabled={} policy_checked={} additional_slot=4 metadata_count=19 source_count=8 cohort=shell_package_imports kind=unobserved body=unobserved",
            rules_shell_import_sources,
            probe_report.policy_checked()
        );
        println!(
            "WP1062_APPLE_CROSSTOOL_METADATA enabled={} policy_checked={} additional_slot=5 metadata_count={} source_count=0 cohort=crosstool_metadata kind=unobserved body=unobserved",
            apple_support_crosstool_metadata,
            probe_report.policy_checked(),
            APPLE_SUPPORT_CROSSTOOL_METADATA.len()
        );
        println!(
            "WP1063_APPLE_IMPORTS enabled={} policy_checked={} additional_slot=5 metadata_count={} source_count={} cohort=setup_import kind=unobserved body=unobserved",
            apple_support_import_sources,
            probe_report.policy_checked(),
            APPLE_SUPPORT_IMPORTS.len(),
            APPLE_SUPPORT_IMPORTS.len()
        );
        println!(
            "WP1012_PLATFORMS_CPU_PACKAGE enabled={} policy_checked={} root_slot=2 metadata_operation=lstat metadata_count=3 source_operation=file_bytes source_count=1 metadata_cohort=cpu,cpu/BUILD.bazel,cpu/BUILD source_cohort=cpu/BUILD kind=unobserved body=unobserved",
            platforms_cpu_package_sources,
            probe_report.policy_checked()
        );
        println!(
            "WP1014_PLATFORMS_OS_PACKAGE enabled={} policy_checked={} root_slot=2 metadata_operation=lstat metadata_count=3 source_operation=file_bytes source_count=1 metadata_cohort=os,os/BUILD.bazel,os/BUILD source_cohort=os/BUILD kind=unobserved body=unobserved",
            platforms_os_package_sources,
            probe_report.policy_checked()
        );
        println!(
            "WP1015_PLATFORMS_OS_DIRECTORY enabled={} policy_checked={} root_slot=2 operation=directory_entries cohort=os entry_limit={} name_limit={} names_limit={} kind=unobserved body=unobserved",
            platforms_os_package_sources,
            probe_report.policy_checked(),
            crate::runtime::path_observation::scoped_directory::ENTRY_LIMIT,
            crate::runtime::path_observation::scoped_directory::NAME_LIMIT,
            crate::runtime::path_observation::scoped_directory::NAMES_LIMIT,
        );
        println!(
            "WP1013_PLATFORMS_CPU_DIRECTORY enabled={} policy_checked={} root_slot=2 operation=directory_entries cohort=cpu entry_limit={} name_limit={} names_limit={} kind=unobserved body=unobserved",
            platforms_cpu_package_sources,
            probe_report.policy_checked(),
            crate::runtime::path_observation::scoped_directory::ENTRY_LIMIT,
            crate::runtime::path_observation::scoped_directory::NAME_LIMIT,
            crate::runtime::path_observation::scoped_directory::NAMES_LIMIT,
        );
        println!(
            "WP1011_PLATFORMS_HOST_DIRECTORY enabled={} policy_checked={} root_slot=2 operation=directory_entries cohort=host entry_limit={} name_limit={} names_limit={} kind=unobserved body=unobserved",
            platforms_host_directory,
            probe_report.policy_checked(),
            crate::runtime::path_observation::scoped_directory::ENTRY_LIMIT,
            crate::runtime::path_observation::scoped_directory::NAME_LIMIT,
            crate::runtime::path_observation::scoped_directory::NAMES_LIMIT,
        );
        println!(
            "WP1003_PLATFORMS_HOST_IMPORT_SOURCES enabled={} policy_checked={} root_slot=2 operations=lstat,file_bytes source_count=3 cohort=host/constraints.bzl,host/BUILD,host/extension.bzl kind=unobserved body=unobserved",
            platforms_host_import_sources,
            probe_report.policy_checked()
        );
        println!(
            "WP1001_PLATFORMS_HOST_METADATA enabled={} policy_checked={} root_slot=2 operation=lstat cohort=host,host/BUILD.bazel,host/BUILD kind=unobserved body=unobserved",
            platforms_host_metadata,
            probe_report.policy_checked()
        );
        println!(
            "WP980_FEATURES_IMPORT_SOURCES enabled={} policy_checked={} additional0_present={} source_attempt_limit={} bodies_size={}",
            features_import_sources,
            probe_report.policy_checked(),
            features_root_present,
            limits.source_attempts,
            std::mem::size_of::<Bodies>()
        );
    }
    let (source_weak, additional_weak) = {
        let state = milestones.lock().unwrap();
        if matches!(registry_choice, RegistryChoice::PreparedFile) {
            let url = registry_urls.as_slice()[0].as_str().as_bytes();
            println!(
                "WP954_REGISTRY choice=file url_len={} url_hex={} policy_checked={}",
                url.len(),
                RegistryHex((url.len() <= REGISTRY_IDENTITY_BYTES).then_some(url)),
                state.registry_policy_checked
            );
        }
        for (slot, (prefix, _)) in ADDITIONAL_MARKERS
            .into_iter()
            .take(mode.additional_count())
            .enumerate()
        {
            match state.additional_bytes[slot] {
                Some((bytes, hash_match)) => {
                    println!("{prefix}_SOURCE seen=true bytes={bytes} hash_match={hash_match}")
                }
                None => {
                    println!("{prefix}_SOURCE seen=false bytes=unavailable hash_match=unavailable")
                }
            }
        }
        if mode.additional_count() >= 1 && !state.selected_reported {
            report_selected(None);
        }
        println!(
            "WP942_ROOT_SOURCE seen={} calls={} policy_checked={} bytes={} hash_match={} anchor={} outer_variant={:?}",
            state.preparations != 0,
            state.calls,
            state.effective_empty,
            state.bytes,
            state.hash_match,
            state.anchor.unwrap_or("not_started"),
            state.anchor_outer
        );
        print!(
            "WP942_MAPPING state={} codes=",
            state.mapping.unwrap_or("not_started")
        );
        if let Some(refusal) = state.refusal {
            if refusal.codes().is_empty() {
                print!("none");
            }
            for (i, code) in refusal.codes().iter().enumerate() {
                if i != 0 {
                    print!(",");
                }
                print!("{code:?}");
            }
            println!(
                " termination={:?} native_detail={}",
                refusal.termination(),
                refusal.native_detail_observed()
            );
        } else {
            println!("none termination=none native_detail=false");
        }
        let bytes = state
            .denied
            .as_ref()
            .and_then(|d| d.path.as_ref())
            .map(|path| path.as_path().as_os_str().as_bytes());
        let captured = bytes.is_some_and(|bytes| bytes.len() <= REGISTRY_IDENTITY_BYTES);
        println!(
            "WP942_DENIED family={} path_len={} path_hex={} capture={}",
            state.denied.as_ref().map_or("none", |d| d.family),
            bytes.map_or_else(|| "none".to_owned(), |b| b.len().to_string()),
            RegistryHex(bytes.filter(|_| captured)),
            if captured {
                "captured"
            } else if bytes.is_some() {
                "bounds_refused"
            } else {
                "missing"
            }
        );
        if matches!(registry_choice, RegistryChoice::PreparedFile) {
            println!(
                "WP957_METADATA enabled={} denied_operation={}",
                visible_lockfile_metadata,
                state.denied.as_ref().map_or("none", |d| d.operation)
            );
        }
        (state.source.clone(), state.additional_source.clone())
    };
    let counters = scope.snapshot();
    println!(
        "WP938_SCOPE {:?} {} {} {} {} {} {} {} {}",
        scope.first_error_for_test(),
        counters.registry_attempts,
        counters.registry_admitted_bytes,
        counters.source_attempts,
        counters.transferred_bytes,
        counters.decoded_bytes,
        counters.written_bytes,
        counters.live_buffer_bytes,
        counters.peak_buffer_bytes
    );
    println!("WP940_ARM {arm_error:?}");
    if let Some(recorder) = &recorder {
        report_registry_association(recorder, &counters, scope.first_error_for_test());
    } else {
        println!("WP940_ASSOCIATION unavailable");
        println!("WP940_FIRST_ROW unavailable");
    }
    #[cfg(feature = "native-probe-observer")]
    runtime_activity::report_timeout(recorder.as_deref());
    resources("after_command", budgets.as_ref());
    scope
        .copy_counts_for_test()
        .write(&mut std::io::stdout().lock())
        .unwrap();
    #[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
    allocation_callsites::disable();
    drop(outcome);
    drop(constructor_error);
    drop(milestones);
    phase("after_terminal_drop");
    drop(runtime);
    phase("after_runtime_drop");
    resources("after_runtime_drop", budgets.as_ref());
    drop(recorder);
    let deadline = Instant::now() + Duration::from_secs(2);
    #[cfg(feature = "native-probe-observer")]
    let activity_pending = || !activity.listeners_released();
    #[cfg(not(feature = "native-probe-observer"))]
    let activity_pending = || false;
    while (budgets.as_ref().is_some_and(|(image, scratch)| {
        image.descriptor_budget().used_bytes() != 0
            || image.logical_bytes_used() != 0
            || scratch.payload_budget().used_bytes() != 0
    }) || scope.snapshot().live_buffer_bytes != 0
        || source_weak
            .as_ref()
            .is_some_and(|weak| weak.upgrade().is_some())
        || additional_weak
            .iter()
            .flatten()
            .any(|weak| weak.upgrade().is_some())
        || recorder_weak
            .as_ref()
            .is_some_and(|weak| weak.upgrade().is_some())
        || activity_pending())
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(scope.snapshot().live_buffer_bytes, 0);
    assert!(
        source_weak
            .as_ref()
            .is_none_or(|weak| weak.upgrade().is_none())
    );
    assert!(
        recorder_weak
            .as_ref()
            .is_none_or(|weak| weak.upgrade().is_none())
    );
    assert!(
        additional_weak
            .iter()
            .flatten()
            .all(|weak| weak.upgrade().is_none())
    );
    if let Some((image, scratch)) = &budgets {
        assert_eq!(image.descriptor_budget().used_bytes(), 0);
        assert_eq!(image.logical_bytes_used(), 0);
        assert_eq!(scratch.payload_budget().used_bytes(), 0);
    }
    scope.report_source_charge_summary_for_test();
    drop(scope);
    while scope_weak.upgrade().is_some() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(1));
    }
    assert!(scope_weak.upgrade().is_none());
    #[cfg(feature = "native-probe-observer")]
    activity.report_and_retire();
    phase("after_scope_drop");
    println!(
        "WP942_RETIREMENT source_weak_seen={} source_weak_expired=true live_buffer_zero=true scope_weak_expired=true recorder_weak_expired=true",
        source_weak.is_some()
    );
    for (slot, (prefix, _)) in ADDITIONAL_MARKERS
        .into_iter()
        .take(mode.additional_count())
        .enumerate()
    {
        println!(
            "{prefix}_RETIREMENT source_weak_seen={} source_weak_expired=true",
            additional_weak[slot].is_some()
        );
    }
}
