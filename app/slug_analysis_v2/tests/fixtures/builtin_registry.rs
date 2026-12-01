use std::sync::Arc;

use async_trait::async_trait;
use dice::DetectCycles;
use dice::Dice;
use slug_bzlmod_v2::RegistryFileUrl;
use slug_bzlmod_v2::RegistryIo;
use slug_bzlmod_v2::RegistryIoOutcome;
use slug_bzlmod_v2::RegistryTransportError;
use slug_bzlmod_v2::install_registry_io;
use starlark_map::small_map::SmallMap;

#[path = "../builtin_module_pins.rs"]
mod builtin_module_pins;
use builtin_module_pins::BUILTIN_MODULES;

pub(super) const FIXTURE_REGISTRY: &str = "https://registry.invalid";

struct FixtureRegistry(SmallMap<String, Arc<[u8]>>);

#[async_trait]
impl RegistryIo for FixtureRegistry {
    async fn read_exact(
        &self,
        url: &RegistryFileUrl,
    ) -> Result<RegistryIoOutcome, RegistryTransportError> {
        Ok(self
            .0
            .get(url.as_str())
            .cloned()
            .map_or(RegistryIoOutcome::NotFound, RegistryIoOutcome::Found))
    }
}

pub(super) fn fixture_dice() -> Arc<Dice> {
    // The builtin repository keeps its bundled source and routing. The
    // registry supplies only metadata for its directly declared dependencies.
    let mut registry = SmallMap::new();
    registry.insert(
        format!("{FIXTURE_REGISTRY}/bazel_registry.json"),
        Arc::from(b"{}".as_slice()),
    );
    for (name, version) in BUILTIN_MODULES {
        let prefix = format!("{FIXTURE_REGISTRY}/modules/{name}/{version}");
        registry.insert(
            format!("{prefix}/MODULE.bazel"),
            format!("module(name={name:?}, version={version:?})\n")
                .into_bytes()
                .into(),
        );
        registry.insert(
            format!("{prefix}/source.json"),
            format!("{{\"url\":\"https://origin.invalid/{name}.tgz\",\"integrity\":\"sha256-a\"}}")
                .into_bytes()
                .into(),
        );
    }
    let mut builder = Dice::builder();
    install_registry_io(&mut builder, Arc::new(FixtureRegistry(registry)));
    builder.build(DetectCycles::Enabled)
}
