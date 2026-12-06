//! Local registry metadata for the bundled module graph used by CLI fixtures.

use std::fs;
use std::io;
use std::path::Path;

#[path = "../../../app/slug_analysis_v2/tests/fixtures/builtin_module_pins.rs"]
mod builtin_module_pins;

/// Write the registry metadata for tests that use no builtin dependency sources.
pub fn write(registry: &Path) -> io::Result<String> {
    for (name, version) in builtin_module_pins::BUILTIN_MODULES {
        let module = registry.join("modules").join(name).join(version);
        fs::create_dir_all(&module)?;
        fs::write(
            module.join("MODULE.bazel"),
            format!("module(name = {name:?}, version = {version:?})\n"),
        )?;
        fs::write(
            module.join("source.json"),
            format!("{{\"url\":\"https://origin.invalid/{name}.tgz\",\"integrity\":\"sha256-a\"}}"),
        )?;
    }
    fs::write(registry.join("bazel_registry.json"), "{}")?;
    Ok(format!("file://{}", registry.display()))
}
