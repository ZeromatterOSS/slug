//! Process-lifetime evidence for an isolated native source acquisition probe.
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum SourceAdmission {
    RegistryRemote,
    ScopedHttp,
    ArchiveRemote,
    RegistryFile,
    ArchiveFile,
    ArchiveDistdir,
}

static ADMISSIONS: [AtomicU64; SourceAdmission::ArchiveDistdir as usize + 1] =
    [const { AtomicU64::new(0) }; SourceAdmission::ArchiveDistdir as usize + 1];

pub(crate) fn record_source_admission(admission: SourceAdmission) {
    let counter = &ADMISSIONS[admission as usize];
    let _ = counter.fetch_update(Ordering::Release, Ordering::Relaxed, |count| {
        count.checked_add(1)
    });
}

/// Cumulative counts since process start. A saturated count invalidates a receipt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceAdmissionSnapshot {
    pub registry_remote: u64,
    pub scoped_http: u64,
    pub archive_remote: u64,
    pub registry_file: u64,
    pub archive_file: u64,
    pub archive_distdir: u64,
}

/// Read after the relevant isolated command and its producers have settled.
/// Sampling concurrent producers yields a cumulative count for each individual leaf.
pub fn source_admissions() -> SourceAdmissionSnapshot {
    use SourceAdmission::*;

    let load = |admission: SourceAdmission| ADMISSIONS[admission as usize].load(Ordering::Acquire);
    SourceAdmissionSnapshot {
        registry_remote: load(RegistryRemote),
        scoped_http: load(ScopedHttp),
        archive_remote: load(ArchiveRemote),
        registry_file: load(RegistryFile),
        archive_file: load(ArchiveFile),
        archive_distdir: load(ArchiveDistdir),
    }
}
