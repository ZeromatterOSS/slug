//! Ordered calls from rules_rust 0.73.0 rust/private/repositories.bzl:396–462.
//! The caller binds each request to its transcript and checks the result.
use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;
use slug_bzlmod_v2::GeneratedRepositoryArchiveOutput;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;

use super::NativeDemandSessionError;
use super::refused;

#[derive(Clone, Copy)]
struct Call {
    tool: &'static str,
    url: &'static str,
    sha256: &'static str,
    prefix: &'static str,
    size: u64,
}

// repository_utils.bzl:845–880,984. The date belongs only in the URL.
macro_rules! nightly {
    ($tool:literal, $component:literal, $size:literal, $sha:literal $(,)?) => {
        Call {
            tool: $tool,
            url: concat!(
                "https://static.rust-lang.org/dist/2025-09-14/",
                $tool,
                "-nightly-x86_64-unknown-linux-gnu.tar.xz"
            ),
            prefix: concat!($tool, "-nightly-x86_64-unknown-linux-gnu/", $component),
            size: $size,
            sha256: $sha,
        }
    };
}

pub(super) const COUNT: usize = 6;
const CALLS: [Call; COUNT] = [
    nightly!(
        "rustc",
        "rustc",
        83_872_880,
        "0aa143cf401827874af7114f6466c0c87d4e31dfd6a2355c50db2e0c71bd45c7"
    ),
    nightly!(
        "clippy",
        "clippy-preview",
        4_589_980,
        "98bb5375ef6648d6e59fe8558e12df854e73653db2b6c7ee8891ffa0336f7622"
    ),
    nightly!(
        "cargo",
        "cargo",
        10_713_480,
        "cbc76e93946fb4658b692f9d71dbd4861f942b5b2bf6e34b072ba708d00e89e8"
    ),
    // Slug pins rustfmt explicitly. The generic fixture's default is newer.
    nightly!(
        "rustfmt",
        "rustfmt-preview",
        2_257_160,
        "d9206e55ee07ae3ba9de7190142a8e422a72f300726fa8e094a6300c7128aa82"
    ),
    nightly!(
        "llvm-tools",
        "llvm-tools-preview",
        40_619_320,
        "7302ec9a0447d5e21d918428b629a1d76ff934a562660e19b275fad707cf83dc"
    ),
    nightly!(
        "rust-std",
        "rust-std-x86_64-unknown-linux-gnu",
        29_467_756,
        "9a0a34cc7a11eb74f408ab7a5eafd063bcce3726c9bb89351ed7f2811fa35b1a"
    ),
];

// MODULE.bazel:16–23 declares the dictionary in tool-name order.
pub(super) fn hashes() -> [(&'static str, &'static str); COUNT] {
    let mut hashes = CALLS.map(|call| (call.tool, call.sha256));
    hashes.sort_unstable_by_key(|pair| pair.0);
    hashes
}

pub(super) fn size(index: usize) -> Option<u64> {
    CALLS.get(index).map(|call| call.size)
}

pub(super) fn verify(
    demand: &RepositoryWorkspaceOperationDemand,
    index: usize,
) -> Result<(), NativeDemandSessionError> {
    let request = demand.request();
    if request.index() != index
        || !demand.selected_entries().is_empty()
        || !demand.declared_sources().is_empty()
        || !demand.file_tail().is_empty()
    {
        return Err(refused("unexpected_rust_archive_prefix"));
    }
    let call = CALLS
        .get(index)
        .ok_or_else(|| refused("unexpected_rust_archive_index"))?;
    match request.operation() {
        RepositoryWorkspaceOperation::Archive(effect) if matches_archive(effect, call) => Ok(()),
        _ => Err(refused("unexpected_rust_archive")),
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
    assert_eq!(CALLS[0].tool, "rustc");
    check_archive(&CALLS[0], &CALLS[1]);
}

#[test]
fn locked_rustc_archive_requires_the_clippy_preview_successor() {
    assert_eq!(
        CALLS[1].prefix,
        "clippy-nightly-x86_64-unknown-linux-gnu/clippy-preview"
    );
    check_archive(&CALLS[1], &CALLS[0]);
}

#[test]
fn locked_rust_tools_archives_distinguish_call_order_from_module_order() {
    assert_eq!(
        hashes().map(|(name, _)| name),
        [
            "cargo",
            "clippy",
            "llvm-tools",
            "rust-std",
            "rustc",
            "rustfmt"
        ]
    );
    assert_eq!(
        CALLS.map(|call| (call.tool, call.prefix.split_once('/').unwrap().1)),
        [
            ("rustc", "rustc"),
            ("clippy", "clippy-preview"),
            ("cargo", "cargo"),
            ("rustfmt", "rustfmt-preview"),
            ("llvm-tools", "llvm-tools-preview"),
            ("rust-std", "rust-std-x86_64-unknown-linux-gnu"),
        ]
    );
    for index in 2..COUNT {
        check_archive(&CALLS[index], &CALLS[index - 1]);
    }
    assert_eq!(size(COUNT), None);
    assert_eq!(size(usize::MAX), None);
}

#[test]
fn locked_rust_tools_archives_match_the_slug_self_inventory() {
    let native: serde_json::Value = serde_json::from_slice(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/v2_oracle/fixtures/rules-rust-073-toolchain-owner/native-inputs.json"
    )))
    .unwrap();
    let supplement: serde_json::Value = serde_json::from_slice(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/v2_oracle/fixtures/rules-rust-073-toolchain-owner/slug-self-inputs.json"
    )))
    .unwrap();
    for (index, call) in CALLS.iter().enumerate() {
        let row = if call.tool == "rustfmt" {
            &supplement["tool_archive"]
        } else {
            native["objects"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["source_url"] == call.url)
                .unwrap()
        };
        assert_eq!(row["kind"], "tool_archive");
        assert_eq!(row["source_url"], call.url);
        assert_eq!(row["sha256"], call.sha256);
        assert_eq!(row["size"].as_u64(), size(index));
    }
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
