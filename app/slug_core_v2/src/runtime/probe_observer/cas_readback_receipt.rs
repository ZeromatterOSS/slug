//! Detached CAS attribution uses a precreated private regular log.
use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

const MAX_LOG_BYTES: u64 = 64 * 1024;
const MAX_ROW_BYTES: usize = 2048;
const MAX_ROWS: u64 = MAX_LOG_BYTES / MAX_ROW_BYTES as u64;

fn receipt_path() -> Option<&'static Path> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        let path = PathBuf::from(std::env::var_os("SLUG_WP425_CAS_READBACK_LOG")?);
        (path.is_absolute() && path.as_os_str().as_encoded_bytes().len() <= 4096).then_some(path)
    })
    .as_deref()
}

pub fn readback_probe_enabled() -> bool {
    receipt_path().is_some()
}

pub(in crate::runtime) fn next_readback_scope() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .unwrap_or(0)
}

fn reserve_row(rows: &AtomicU64) -> bool {
    rows.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
        (count < MAX_ROWS).then(|| count + 1)
    })
    .is_ok()
}

pub struct ReadbackProbeReceipt(&'static Path);

impl ReadbackProbeReceipt {
    pub fn reserve() -> Option<Self> {
        static ROWS: AtomicU64 = AtomicU64::new(0);
        let path = receipt_path()?;
        reserve_row(&ROWS).then_some(Self(path))
    }

    pub fn append(&self, row: &str) {
        if row.len() > MAX_ROW_BYTES {
            return;
        }
        let Ok(mut file) = OpenOptions::new()
            .append(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.0)
        else {
            return;
        };
        if !file.metadata().is_ok_and(|metadata| {
            metadata.is_file()
                && metadata.mode() & 0o077 == 0
                && metadata.uid() == unsafe { libc::geteuid() }
        }) {
            return;
        }
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return;
        }
        if file
            .metadata()
            .is_ok_and(|metadata| metadata.len() <= MAX_LOG_BYTES - row.len() as u64)
        {
            let _ = file.write_all(row.as_bytes());
        }
    }
}

#[cfg(test)]
#[test]
fn receipt_budget_refuses_instrumentation_after_the_last_slot() {
    let rows = AtomicU64::new(0);
    for _ in 0..MAX_ROWS {
        assert!(reserve_row(&rows));
    }
    assert!(!reserve_row(&rows));
    assert!(!reserve_row(&rows));
    assert_eq!(rows.load(Ordering::Relaxed), MAX_ROWS);
}
