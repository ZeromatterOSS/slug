fn main() {
    let pin = include_str!(env!("SLUG_BOOTSTRAP_WORKER_PIN"));
    let pin = pin.strip_suffix('\n').unwrap_or(pin);
    std::process::exit(slug_cli_v2::installed_bootstrap_main(
        include_bytes!(env!("SLUG_BOOTSTRAP_HELPER")),
        include_bytes!(env!("SLUG_BOOTSTRAP_ADMISSION")),
        include_bytes!(env!("SLUG_BOOTSTRAP_WORKER")),
        pin,
    ));
}
