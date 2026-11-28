//! Bounded command receipts from an isolated protected CLI qualification.
use std::fs::File;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use super::WorkspaceRuntime;
use super::probe_observer::SourceAdmissionSnapshot;
use super::probe_observer::source_admissions;

#[cfg(feature = "cas-readback-probe")]
#[path = "cas_readback_receipt.rs"]
mod cas_readback;
#[cfg(feature = "cas-readback-probe")]
pub use cas_readback::ReadbackProbeReceipt;
#[cfg(feature = "cas-readback-probe")]
pub(in crate::runtime) use cas_readback::next_readback_scope;
#[cfg(feature = "cas-readback-probe")]
pub use cas_readback::readback_probe_enabled;

const MAX_LOG_BYTES: u64 = 8 * 1024;
const MAX_TURNS: u64 = 8;
static NEXT_TURN: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
pub enum Role {
    OneShot,
    Daemon,
}

#[derive(Clone, Copy)]
pub enum Command {
    Build,
    Cquery,
}

/// The harness supplies a fresh, precreated regular file per isolated run.
/// A missing or partial receipt fails the external evidence gate.
pub struct Receipt {
    file: File,
    role: Role,
    command: Command,
    turn: u64,
    before: SourceAdmissionSnapshot,
    runtime_cursor: Option<u64>,
    settled: bool,
}

impl Receipt {
    pub fn begin(role: Role, command: Command) -> Option<Self> {
        let path = std::env::var_os("SLUG_WP425_SOURCE_ADMISSION_LOG")?;
        if !std::path::Path::new(&path).is_absolute() {
            return None;
        }
        let file = OpenOptions::new()
            .append(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let metadata = file.metadata().ok()?;
        if !metadata.is_file() || metadata.len() >= MAX_LOG_BYTES {
            return None;
        }
        let turn = NEXT_TURN
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                (next <= MAX_TURNS).then(|| next + 1)
            })
            .ok()?;
        Some(Self {
            file,
            role,
            command,
            turn,
            before: source_admissions(),
            runtime_cursor: None,
            settled: false,
        })
    }

    pub fn begin_runtime(&mut self, runtime: &WorkspaceRuntime) {
        self.runtime_cursor = Some(runtime.source_admission_lease_cursor());
    }

    pub fn finish_runtime(&mut self, runtime: &WorkspaceRuntime) {
        self.settled = self
            .runtime_cursor
            .is_some_and(|before| runtime.source_admission_settled(before));
    }
}

fn rows(snapshot: SourceAdmissionSnapshot) -> [u64; 6] {
    [
        snapshot.registry_remote,
        snapshot.scoped_http,
        snapshot.archive_remote,
        snapshot.registry_file,
        snapshot.archive_file,
        snapshot.archive_distdir,
    ]
}

impl Drop for Receipt {
    fn drop(&mut self) {
        let before = rows(self.before);
        let after = rows(source_admissions());
        let counts_valid = before
            .iter()
            .zip(after)
            .all(|(&initial, final_count)| initial <= final_count && final_count < u64::MAX);
        let role = match self.role {
            Role::OneShot => "one-shot",
            Role::Daemon => "daemon",
        };
        let command = match self.command {
            Command::Build => "build",
            Command::Cquery => "cquery",
        };
        let row = format!(
            "WP425_SOURCE_ADMISSION {{\"pid\":{},\"role\":\"{role}\",\"turn\":{},\"command\":\"{command}\",\"settled\":{},\"counts_valid\":{counts_valid},\"columns\":[\"registry_remote\",\"scoped_http\",\"archive_remote\",\"registry_file\",\"archive_file\",\"archive_distdir\"],\"before\":{before:?},\"after\":{after:?}}}\n",
            std::process::id(),
            self.turn,
            self.settled,
        );
        // The nonblocking file lock covers this bounded append only. Commands
        // never run while holding it.
        if unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return;
        }
        if let Some(remaining) = MAX_LOG_BYTES.checked_sub(row.len() as u64)
            && self
                .file
                .metadata()
                .is_ok_and(|metadata| metadata.len() <= remaining)
        {
            let _ = self.file.write_all(row.as_bytes());
        }
    }
}
