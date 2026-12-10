/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

pub mod commands;

#[cfg(all(feature = "native-probe-observer", not(test)))]
compile_error!("native-probe-observer is available only to the slug_cli_v2 library test");

#[cfg(test)]
mod payload_demand_probe;

pub fn main() -> i32 {
    run(|| Ok(commands::RuntimeStartup::Generic))
}

/// Explicit entry point for a protected installation qualification binary.
/// `helper` is the embedded executable built from this release's Core.
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[doc(hidden)]
pub fn installed_main(helper: &'static [u8]) -> i32 {
    run(|| {
        Ok(commands::RuntimeStartup::Installed {
            helper,
            assets: commands::InstalledAssets::Repository { admission: None },
        })
    })
}

/// Entry point for an installed qualification image carrying release admission bytes.
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[doc(hidden)]
pub fn installed_main_with_cquery_admission(
    helper: &'static [u8],
    admission: &'static [u8],
) -> i32 {
    run(|| {
        Ok(commands::RuntimeStartup::Installed {
            helper,
            assets: commands::InstalledAssets::Repository {
                admission: Some(admission),
            },
        })
    })
}

/// Start the installed bootstrap profile with assets declared by this build.
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[doc(hidden)]
pub fn installed_bootstrap_main(
    helper: &'static [u8],
    admission: &'static [u8],
    worker_image: &'static [u8],
    expected_digest: &str,
) -> i32 {
    run(|| {
        let worker = verify_installed_worker(worker_image, expected_digest)?;
        Ok(commands::RuntimeStartup::Installed {
            helper,
            assets: commands::InstalledAssets::Bootstrap { admission, worker },
        })
    })
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
fn verify_installed_worker(
    image: &[u8],
    expected_digest: &str,
) -> anyhow::Result<slug_reapi_v2::NativeSupportWorker> {
    // Refuse a malformed pin without formatting its contents into diagnostics.
    const MAX_DIGEST_BYTES: usize = 64 + 1 + 20;
    anyhow::ensure!(
        expected_digest.len() <= MAX_DIGEST_BYTES,
        "invalid installed native support worker digest"
    );
    let digest = slug_reapi_v2::ReapiDigest::parse(expected_digest)
        .map_err(|_| anyhow::anyhow!("invalid installed native support worker digest"))?;
    Ok(slug_reapi_v2::NativeSupportWorker::from_pinned_image(
        std::borrow::Cow::Borrowed(image),
        &digest,
    )?)
}

fn run(startup: impl FnOnce() -> anyhow::Result<commands::RuntimeStartup>) -> i32 {
    if let Some(status) = slug_core_v2::runtime::repository_process_helper_main() {
        return status;
    }
    match startup() {
        Ok(startup) => commands::dispatch_with_startup(std::env::args(), startup),
        Err(error) => {
            eprintln!("{error}");
            2
        }
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[test]
fn invalid_installed_worker_pin_and_image_are_rejected_before_dispatch() {
    let error = verify_installed_worker(b"invalid image", &"x".repeat(128))
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        "invalid installed native support worker digest"
    );
    let digest = slug_reapi_v2::ReapiDigest::of_bytes(b"invalid image");
    let error = verify_installed_worker(b"invalid image", &digest.to_string())
        .err()
        .unwrap();
    assert!(
        error
            .to_string()
            .contains("native support worker requires a bounded static Linux x86_64 ELF")
    );
}
