#[cfg(target_os = "linux")]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use super::repository_archive_checksum::ExpectedArchiveChecksum;
use super::repository_io::source_service::SourceCounter;
use super::repository_io::source_service::SourceServiceScope;
use super::repository_io::source_service::{self};

/// The selected-BCR file subset is deliberately narrower than URL parsing.
/// Inspect raw spelling first: url normalizes dot segments before to_file_path.
pub(super) fn file_path(value: &str) -> Result<PathBuf, String> {
    let invalid = || "BCR file URL is outside the admitted Linux path grammar".to_owned();
    if !cfg!(target_os = "linux")
        || value.len() > 16384
        || !value
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:///"))
        || value
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '?' | '#'))
    {
        return Err(invalid());
    }
    let raw_path = &value[7..];
    if raw_path.starts_with("//") || raw_path.ends_with('/') {
        return Err(invalid());
    }
    let bytes = raw_path.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let escape = bytes.get(index + 1..index + 3).ok_or_else(invalid)?;
            let high = (escape[0] as char).to_digit(16).ok_or_else(invalid)?;
            let low = (escape[1] as char).to_digit(16).ok_or_else(invalid)?;
            if matches!((high * 16 + low) as u8, b'/' | b'\\') {
                return Err(invalid());
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    for segment in raw_path.split('/') {
        // Decode only dots for the pre-normalization guard, not the pathname.
        let dots = segment.replace("%2e", ".").replace("%2E", ".");
        if matches!(dots.as_str(), "." | "..") {
            return Err(invalid());
        }
    }
    let parsed = url::Url::parse(value).map_err(|_| invalid())?;
    let path = parsed.to_file_path().map_err(|_| invalid())?;
    let text = path.to_str().ok_or_else(invalid)?;
    let first = text.trim_start_matches('/').as_bytes();
    if !path.is_absolute()
        || text.len() > 4095
        || text.bytes().any(|b| b.is_ascii_control() || b == b'\\')
        || (first.first().is_some_and(u8::is_ascii_alphabetic)
            && first.get(1).is_some_and(|b| matches!(b, b':' | b'|')))
    {
        return Err(invalid());
    }
    Ok(path)
}

#[cfg(not(target_os = "linux"))]
pub(super) fn capture_file(
    _original: &str,
    _capture: tempfile::NamedTempFile,
    _integrity: [u8; 32],
    _limit: u64,
    _subject: &str,
    _active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<tempfile::NamedTempFile, String> {
    let _ = scope;
    Err("BCR file capture is supported only on Linux".into())
}

#[cfg(target_os = "linux")]
pub(super) fn capture_file(
    original: &str,
    capture: tempfile::NamedTempFile,
    integrity: [u8; 32],
    limit: u64,
    subject: &str,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<tempfile::NamedTempFile, String> {
    let capture = capture_path(
        &file_path(original)?,
        capture,
        integrity,
        limit,
        subject,
        active,
        scope,
    )?;
    #[cfg(feature = "native-probe-observer")]
    crate::runtime::probe_observer::record_source_admission(
        crate::runtime::probe_observer::SourceAdmission::ArchiveFile,
    );
    Ok(capture)
}

/// Candidate failures may advance distdir lookup; fatal failures must not fall through.
#[derive(Debug)]
pub(super) enum FileCaptureError {
    Miss(String),
    Fatal(String),
}

impl FileCaptureError {
    fn into_message(self) -> String {
        match self {
            Self::Miss(message) | Self::Fatal(message) => message,
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn capture_path(
    path: &Path,
    capture: tempfile::NamedTempFile,
    integrity: [u8; 32],
    limit: u64,
    subject: &str,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<tempfile::NamedTempFile, String> {
    capture_path_typed(path, capture, integrity, limit, subject, active, scope)
        .map_err(FileCaptureError::into_message)
}

#[cfg(target_os = "linux")]
pub(super) fn capture_path_typed(
    path: &Path,
    capture: tempfile::NamedTempFile,
    integrity: [u8; 32],
    limit: u64,
    subject: &str,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<tempfile::NamedTempFile, FileCaptureError> {
    capture_path_with_expected(
        path,
        capture,
        Some(integrity),
        limit,
        subject,
        active,
        scope,
    )
}

/// Only the command-fresh General archive owner selects omitted expectation.
/// This does not make any natural Source or distdir consumer checksum-optional.
#[cfg(target_os = "linux")]
pub(super) fn capture_file_without_expected_checksum(
    original: &str,
    capture: tempfile::NamedTempFile,
    limit: u64,
    subject: &str,
    active: &dyn Fn() -> bool,
    scope: &Arc<SourceServiceScope>,
) -> Result<tempfile::NamedTempFile, String> {
    capture_path_with_expected(
        &file_path(original)?,
        capture,
        None,
        limit,
        subject,
        active,
        Some(scope),
    )
    .map_err(FileCaptureError::into_message)
}

#[cfg(not(target_os = "linux"))]
pub(super) fn capture_file_without_expected_checksum(
    _original: &str,
    _capture: tempfile::NamedTempFile,
    _limit: u64,
    _subject: &str,
    _active: &dyn Fn() -> bool,
    _scope: &Arc<SourceServiceScope>,
) -> Result<tempfile::NamedTempFile, String> {
    Err("command-fresh file archive capture is supported only on Linux".into())
}

#[cfg(target_os = "linux")]
fn capture_path_with_expected(
    path: &Path,
    mut capture: tempfile::NamedTempFile,
    expected: Option<[u8; 32]>,
    limit: u64,
    subject: &str,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<tempfile::NamedTempFile, FileCaptureError> {
    use std::fs::OpenOptions;
    use std::io::Read;
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::fs::OpenOptionsExt;

    let check_active = || {
        source_service::check(scope).map_err(FileCaptureError::Fatal)?;
        if active() {
            Ok(())
        } else {
            Err(FileCaptureError::Fatal(
                "repository session is no longer active".to_owned(),
            ))
        }
    };
    let oversized =
        || FileCaptureError::Fatal(format!("BCR {subject} exceeds {limit} byte capture limit"));
    check_active()?;
    // O_PATH does not open the object for data, even for a FIFO or device.
    // A symlink may select an inode; SRI, not its mutable pathname, binds bytes.
    let pin = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_CLOEXEC)
        .open(path)
        .map_err(|error| FileCaptureError::Miss(format!("pinning BCR {subject} file: {error}")))?;
    let pinned = pin
        .metadata()
        .map_err(|error| FileCaptureError::Miss(format!("stat pinned file: {error}")))?;
    if !pinned.is_file() {
        return Err(FileCaptureError::Miss(format!(
            "BCR {subject} source is not a regular file"
        )));
    }
    if pinned.len() > limit {
        return Err(oversized());
    }
    check_active()?;
    // Reopen the held descriptor, never the original path. No procfs fallback.
    let mut input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(format!("/proc/self/fd/{}", pin.as_raw_fd()))
        .map_err(|error| {
            FileCaptureError::Miss(format!("opening pinned BCR {subject} file: {error}"))
        })?;
    let readable = input
        .metadata()
        .map_err(|error| FileCaptureError::Miss(format!("stat readable file: {error}")))?;
    if !readable.is_file() || readable.dev() != pinned.dev() || readable.ino() != pinned.ino() {
        return Err(FileCaptureError::Miss(format!(
            "BCR {subject} pinned file identity changed"
        )));
    }
    check_active()?;
    if readable.len() > limit {
        return Err(oversized());
    }
    // Regular-file syscalls need responsive local storage; O_NONBLOCK cannot
    // interrupt a stuck filesystem. Cancellation is cooperative between reads.
    let _buffer_credit =
        source_service::buffer(scope, 64 * 1024).map_err(FileCaptureError::Fatal)?;
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    let mut checksum = ExpectedArchiveChecksum::new(expected);
    loop {
        check_active()?;
        let count = match source_service::read_counted(
            &mut input,
            &mut buffer,
            active,
            scope,
            SourceCounter::TransferBytes,
        ) {
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(FileCaptureError::Fatal(format!(
                    "reading BCR {subject} file: {error}"
                )));
            }
        };
        if count == 0 {
            break;
        }
        total = total
            .checked_add(count as u64)
            .filter(|total| *total <= limit)
            .ok_or_else(oversized)?;
        source_service::write_counted(&mut capture, &buffer[..count], active, scope)
            .map_err(|error| FileCaptureError::Fatal(format!("writing capture: {error}")))?;
        checksum.update(&buffer[..count]);
    }
    check_active()?;
    if !checksum.matches_expected() {
        return Err(FileCaptureError::Miss(format!(
            "BCR {subject} SHA-256 SRI mismatch"
        )));
    }
    if expected.is_none() {
        let after = input.metadata().map_err(|error| {
            FileCaptureError::Fatal(format!("stat acquired archive source: {error}"))
        })?;
        if total != readable.len()
            || readable.dev() != after.dev()
            || readable.ino() != after.ino()
            || readable.mode() != after.mode()
            || readable.len() != after.len()
            || readable.mtime() != after.mtime()
            || readable.mtime_nsec() != after.mtime_nsec()
            || readable.ctime() != after.ctime()
            || readable.ctime_nsec() != after.ctime_nsec()
        {
            return Err(FileCaptureError::Fatal(
                "archive source changed during fresh capture".into(),
            ));
        }
    }
    capture
        .flush()
        .map_err(|error| FileCaptureError::Fatal(format!("flushing capture: {error}")))?;
    check_active()?;
    Ok(capture)
}

#[cfg(all(test, target_os = "linux"))]
#[path = "tests/repository_archive_file_tests.rs"]
mod tests;
