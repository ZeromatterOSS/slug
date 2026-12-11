/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

// rules_rust sets the Bazel cfg. Cargo compiles the fallback.
#[allow(unexpected_cfgs)]
fn protoc_path() -> std::path::PathBuf {
    let protoc = std::env::var_os("SLUG_BAZEL_PROTOC").map(std::path::PathBuf::from);
    #[cfg(slug_bazel_protoc)]
    let protoc = protoc.expect("Bazel must supply the declared vendored protoc tool");
    #[cfg(not(slug_bazel_protoc))]
    let protoc = protoc.unwrap_or_else(|| {
        protoc_bin_vendored::protoc_bin_path().expect("vendored protoc is available")
    });
    protoc
}

fn main() {
    println!("cargo:rerun-if-env-changed=SLUG_BAZEL_PROTOC");
    let protoc = protoc_path();
    unsafe {
        std::env::set_var("PROTOC", protoc);
    }
    let proto_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest directory is available"),
    )
    .join("proto");
    let sources = [
        "build/bazel/remote/execution/v2/remote_execution.proto",
        "build/bazel/semver/semver.proto",
        "google/api/annotations.proto",
        "google/api/client.proto",
        "google/api/http.proto",
        "google/api/launch_stage.proto",
        "google/bytestream/bytestream.proto",
        "google/longrunning/operations.proto",
        "google/rpc/status.proto",
    ]
    .map(|path| proto_dir.join(path));
    for source in &sources {
        println!("cargo:rerun-if-changed={}", source.display());
    }
    tonic_build::configure()
        .build_client(true)
        .build_server(false)
        // A verified reader consumes this field before polling the next frame.
        // Keep the payload in the decode buffer through verification.
        .bytes([".google.bytestream.ReadResponse.data"])
        .compile_protos(&sources, &[proto_dir])
        .expect("pinned REAPI and Google protocol definitions compile");
}
