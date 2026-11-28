//! Isolated protected-build diagnostic. Keep URL spellings and payloads private.
use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use sha2::Digest;
use sha2::Sha256;

use super::SourceHttpAdmission;

const MAX_ROWS: u64 = 16;
const MAX_LOG_BYTES: u64 = 8 * 1024;
static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
static NEXT_ORDINAL: AtomicU64 = AtomicU64::new(1);

fn receipt_path() -> Option<&'static Path> {
    PATH.get_or_init(|| {
        let path = PathBuf::from(std::env::var_os("SLUG_WP425_SCOPED_HTTP_ORIGIN_LOG")?);
        (path.is_absolute() && path.as_os_str().as_encoded_bytes().len() <= 4096).then_some(path)
    })
    .as_deref()
}

enum ArchiveSubject {
    BcrArchive,
    GeneratedArchive,
    Module,
    Overlay,
    Patch,
    SelectedExtensionArtifact,
    Other,
}
impl ArchiveSubject {
    fn new(subject: &str) -> Self {
        match subject {
            "archive" => Self::BcrArchive,
            "generated archive" => Self::GeneratedArchive,
            "MODULE" => Self::Module,
            "overlay" => Self::Overlay,
            "patch" => Self::Patch,
            "selected extension artifact" => Self::SelectedExtensionArtifact,
            _ => Self::Other,
        }
    }

    fn json(&self) -> &'static str {
        match self {
            Self::BcrArchive => r#""bcr_archive""#,
            Self::GeneratedArchive => r#""generated_archive""#,
            Self::Module => r#""module""#,
            Self::Overlay => r#""overlay""#,
            Self::Patch => r#""patch""#,
            Self::SelectedExtensionArtifact => r#""selected_extension_artifact""#,
            Self::Other => r#""other""#,
        }
    }
}

pub(in crate::runtime) struct ArchiveHttpOrigin {
    subject: ArchiveSubject,
    expected_sha256: bool,
    original_url_sha256: [u8; 32],
    pub(in crate::runtime) redirect: usize,
}
impl ArchiveHttpOrigin {
    pub(in crate::runtime) fn new(
        normalized: &url::Url,
        subject: &str,
        expected_sha256: bool,
    ) -> Option<Self> {
        receipt_path()?;
        Some(Self {
            subject: ArchiveSubject::new(subject),
            expected_sha256,
            original_url_sha256: url_digest(normalized),
            redirect: 0,
        })
    }
}

fn url_digest(normalized: &url::Url) -> [u8; 32] {
    Sha256::digest(normalized.as_str().as_bytes()).into()
}

pub(super) fn record(
    admission: SourceHttpAdmission,
    origin: Option<&ArchiveHttpOrigin>,
    actual: &url::Url,
) {
    let Some(path) = receipt_path() else { return };
    let Ok(ordinal) = NEXT_ORDINAL.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
        (next <= MAX_ROWS).then(|| next + 1)
    }) else {
        return;
    };
    let actual = url_digest(actual);
    let (kind, subject, expected, redirect, original) = match (admission, origin) {
        (SourceHttpAdmission::Registry, _) => ("registry", "null", "null", 0, actual),
        (SourceHttpAdmission::Archive, Some(origin)) => (
            "archive",
            origin.subject.json(),
            if origin.expected_sha256 {
                "true"
            } else {
                "false"
            },
            origin.redirect,
            origin.original_url_sha256,
        ),
        (SourceHttpAdmission::Archive, None) => ("archive", r#""unbound""#, "null", 0, actual),
    };
    let row = format!(
        "WP425_SCOPED_HTTP_ORIGIN {{\"pid\":{},\"ordinal\":{ordinal},\"kind\":\"{kind}\",\"subject\":{subject},\"expected_sha256\":{expected},\"redirect\":{redirect},\"original_url_sha256\":\"{}\",\"actual_url_sha256\":\"{}\"}}\n",
        std::process::id(),
        hex::encode(original),
        hex::encode(actual),
    );
    let Some(remaining) = MAX_LOG_BYTES.checked_sub(row.len() as u64) else {
        return;
    };
    let Ok(mut file) = OpenOptions::new()
        .append(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    else {
        return;
    };
    if !file
        .metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o077 == 0)
    {
        return;
    }
    // Only this bounded append runs under the nonblocking file lock.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return;
    }
    if file
        .metadata()
        .is_ok_and(|metadata| metadata.len() <= remaining)
    {
        let _ = file.write_all(row.as_bytes());
    }
}
