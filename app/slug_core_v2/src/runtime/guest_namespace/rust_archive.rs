//! The first call from rules_rust 0.73.0 load_rust_compiler. This proves
//! the archive intent only. The caller binds the fresh tools transcript.
use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;
use slug_bzlmod_v2::GeneratedRepositoryArchiveOutput;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;

use super::NativeDemandSessionError;
use super::refused;

// MODULE.bazel:15–29 and rust/private/repository_utils.bzl:582,984.
const URL: &str =
    "https://static.rust-lang.org/dist/2025-09-14/rustc-nightly-x86_64-unknown-linux-gnu.tar.xz";
const SHA256: &str = "0aa143cf401827874af7114f6466c0c87d4e31dfd6a2355c50db2e0c71bd45c7";
const PREFIX: &str = "rustc-nightly-x86_64-unknown-linux-gnu/rustc";

pub(super) fn verify(
    demand: &RepositoryWorkspaceOperationDemand,
) -> Result<(), NativeDemandSessionError> {
    let request = demand.request();
    if request.index() != 0
        || !demand.selected_entries().is_empty()
        || !demand.declared_sources().is_empty()
        || !demand.file_tail().is_empty()
    {
        return Err(refused("unexpected_rust_archive_prefix"));
    }
    match request.operation() {
        RepositoryWorkspaceOperation::Archive(effect) if rustc(effect) => Ok(()),
        _ => Err(refused("unexpected_rustc_archive")),
    }
}

fn rustc(effect: &GeneratedRepositoryArchiveEffect) -> bool {
    matches!(effect.urls(), [url] if url.as_str() == URL)
        && effect.expected_sha256_hex().as_deref() == Some(SHA256)
        && effect.strip_prefix() == PREFIX
        && effect.format() == GeneratedRepositoryArchiveFormat::TarXz
        && effect.output() == GeneratedRepositoryArchiveOutput::RepositoryRoot
        && effect.canonical_id().is_empty()
        && effect.declared_integrity().is_empty()
}

#[test]
fn locked_toolchain_pair_requires_the_exact_first_rustc_archive() {
    use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat::TarGz;
    use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat::TarXz;

    let pin = Some(slug_bzlmod_v2::generated_repository_archive_parse_sha256(SHA256, "").unwrap());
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
    let exact = make(&[URL], pin, PREFIX, TarXz, "", "");
    assert!(rustc(&exact));
    let sri = exact.expected_sha256_sri().unwrap();
    for other in [
        make(&[URL, URL], pin, PREFIX, TarXz, "", ""),
        make(
            &["https://other.test/rustc.tar.xz"],
            pin,
            PREFIX,
            TarXz,
            "",
            "",
        ),
        make(&[URL], None, PREFIX, TarXz, "", ""),
        make(&[URL], Some([0; 32]), PREFIX, TarXz, "", ""),
        make(&[URL], pin, "rustc", TarXz, "", ""),
        make(&[URL], pin, PREFIX, TarGz, "", ""),
        make(&[URL], pin, PREFIX, TarXz, "rustc", ""),
        make(&[URL], pin, PREFIX, TarXz, "", &sri),
    ] {
        assert!(!rustc(&other));
    }
}
