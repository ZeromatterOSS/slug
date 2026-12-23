//! rules_rust 0.73.0 rust/private/repositories.bzl:396–415 loads Rustc,
//! Clippy, then Cargo. Only the Rustc request may advance. The caller
//! binds the transcript and verifies the resulting record.
use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;
use slug_bzlmod_v2::GeneratedRepositoryArchiveOutput;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;

use super::NativeDemandSessionError;
use super::refused;

struct Call {
    index: usize,
    url: &'static str,
    sha256: &'static str,
    prefix: &'static str,
}

// MODULE.bazel:15–29 and rust/private/repository_utils.bzl:582–614,984.
const RUSTC: Call = Call {
    index: 0,
    url: "https://static.rust-lang.org/dist/2025-09-14/rustc-nightly-x86_64-unknown-linux-gnu.tar.xz",
    sha256: "0aa143cf401827874af7114f6466c0c87d4e31dfd6a2355c50db2e0c71bd45c7",
    prefix: "rustc-nightly-x86_64-unknown-linux-gnu/rustc",
};
const CLIPPY: Call = Call {
    index: 1,
    url: "https://static.rust-lang.org/dist/2025-09-14/clippy-nightly-x86_64-unknown-linux-gnu.tar.xz",
    sha256: "98bb5375ef6648d6e59fe8558e12df854e73653db2b6c7ee8891ffa0336f7622",
    prefix: "clippy-nightly-x86_64-unknown-linux-gnu/clippy-preview",
};

pub(super) fn verify(
    demand: &RepositoryWorkspaceOperationDemand,
) -> Result<(), NativeDemandSessionError> {
    verify_call(demand, &RUSTC, "unexpected_rustc_archive")
}

pub(super) fn verify_successor(
    demand: &RepositoryWorkspaceOperationDemand,
) -> Result<(), NativeDemandSessionError> {
    verify_call(demand, &CLIPPY, "unexpected_clippy_archive")
}

fn verify_call(
    demand: &RepositoryWorkspaceOperationDemand,
    call: &Call,
    mismatch: &'static str,
) -> Result<(), NativeDemandSessionError> {
    let request = demand.request();
    if request.index() != call.index
        || !demand.selected_entries().is_empty()
        || !demand.declared_sources().is_empty()
        || !demand.file_tail().is_empty()
    {
        return Err(refused("unexpected_rust_archive_prefix"));
    }
    match request.operation() {
        RepositoryWorkspaceOperation::Archive(effect) if matches_archive(effect, call) => Ok(()),
        _ => Err(refused(mismatch)),
    }
}

fn matches_archive(effect: &GeneratedRepositoryArchiveEffect, call: &Call) -> bool {
    matches!(effect.urls(), [url] if url.as_str() == call.url)
        && effect.expected_sha256_hex().as_deref() == Some(call.sha256)
        && effect.strip_prefix() == call.prefix
        && effect.format() == GeneratedRepositoryArchiveFormat::TarXz
        && effect.output() == GeneratedRepositoryArchiveOutput::RepositoryRoot
        && effect.canonical_id().is_empty()
        && effect.declared_integrity().is_empty()
}

#[test]
fn locked_toolchain_pair_requires_the_exact_first_rustc_archive() {
    assert_eq!(RUSTC.index, 0);
    check_archive(&RUSTC, &CLIPPY);
}

#[test]
fn locked_rustc_archive_requires_the_clippy_preview_successor() {
    assert_eq!(CLIPPY.index, 1);
    assert_eq!(
        CLIPPY.prefix,
        "clippy-nightly-x86_64-unknown-linux-gnu/clippy-preview"
    );
    check_archive(&CLIPPY, &RUSTC);
}

#[cfg(test)]
fn check_archive(call: &Call, other: &Call) {
    use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat::TarGz;
    use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat::TarXz;

    let pin =
        Some(slug_bzlmod_v2::generated_repository_archive_parse_sha256(call.sha256, "").unwrap());
    let make = |urls: &[&str], digest, prefix: &str, format, id: &str, integrity: &str| {
        GeneratedRepositoryArchiveEffect::new(
            urls.iter().map(|url| (*url).into()).collect(),
            digest,
            prefix.into(),
            format,
            id.into(),
            integrity.into(),
        )
        .unwrap()
    };
    let (url, prefix) = (call.url, call.prefix);
    let exact = make(&[url], pin, prefix, TarXz, "", "");
    assert!(matches_archive(&exact, call));
    assert!(!matches_archive(&exact, other));
    let sri = exact.expected_sha256_sri().unwrap();
    for changed in [
        make(&[url, url], pin, prefix, TarXz, "", ""),
        make(&[other.url], pin, prefix, TarXz, "", ""),
        make(&[url], None, prefix, TarXz, "", ""),
        make(&[url], Some([0; 32]), prefix, TarXz, "", ""),
        make(&[url], pin, other.prefix, TarXz, "", ""),
        make(&[url], pin, prefix, TarGz, "", ""),
        make(&[url], pin, prefix, TarXz, "rustc", ""),
        make(&[url], pin, prefix, TarXz, "", &sri),
    ] {
        assert!(!matches_archive(&changed, call));
    }
}
