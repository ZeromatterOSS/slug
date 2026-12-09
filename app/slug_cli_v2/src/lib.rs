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
    run(|| commands::RuntimeStartup::Generic)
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
    run(|| commands::RuntimeStartup::Installed {
        helper,
        cquery_admission: None,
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
    run(|| commands::RuntimeStartup::Installed {
        helper,
        cquery_admission: Some(admission),
    })
}

fn run(startup: impl FnOnce() -> commands::RuntimeStartup) -> i32 {
    if let Some(status) = slug_core_v2::runtime::repository_process_helper_main() {
        return status;
    }
    commands::dispatch_with_startup(std::env::args(), startup())
}
