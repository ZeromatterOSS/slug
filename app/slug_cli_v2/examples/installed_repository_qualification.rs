#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
fn installed() -> i32 {
    let helper = include_bytes!(env!("CARGO_BIN_FILE_SLUG_REPOSITORY_HELPER_V2"));
    #[cfg(feature = "installed-cquery-admission")]
    let status = slug_cli_v2::installed_main_with_cquery_admission(
        helper,
        include_bytes!(env!("SLUG_CQUERY_ADMISSION_FILE")),
    );
    #[cfg(not(feature = "installed-cquery-admission"))]
    let status = slug_cli_v2::installed_main(helper);
    status
}

fn main() {
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    let status = installed();
    #[cfg(not(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )))]
    let status = slug_cli_v2::main();
    std::process::exit(status);
}
