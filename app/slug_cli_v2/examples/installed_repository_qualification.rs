fn main() {
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    let status = slug_cli_v2::installed_main(include_bytes!(env!(
        "CARGO_BIN_FILE_SLUG_REPOSITORY_HELPER_V2"
    )));
    #[cfg(not(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )))]
    let status = slug_cli_v2::main();
    std::process::exit(status);
}
