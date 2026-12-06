//! Offline registry metadata for tests of the bundled builtin module graph.

use std::sync::Arc;

use async_trait::async_trait;
use slug_bzlmod_v2::RegistryFileUrl;
use slug_bzlmod_v2::RegistryIo;
use slug_bzlmod_v2::RegistryIoOutcome;
use slug_bzlmod_v2::RegistryTransportError;

pub(crate) struct BuiltinGraphRegistryIo;

#[async_trait]
impl RegistryIo for BuiltinGraphRegistryIo {
    async fn read_exact(
        &self,
        url: &RegistryFileUrl,
    ) -> Result<RegistryIoOutcome, RegistryTransportError> {
        let parts = url.as_str().split('/').collect::<Vec<_>>();
        let bytes = match parts.as_slice() {
            [.., "modules", name, version, "MODULE.bazel"] => Some(
                format!("module(name='{name}', version='{version}')\n")
                    .into_bytes()
                    .into(),
            ),
            [.., "modules", name, _, "source.json"] => Some(
                format!(
                    "{{\"url\":\"https://origin.invalid/{name}.tgz\",\"integrity\":\"sha256-a\"}}"
                )
                .into_bytes()
                .into(),
            ),
            [.., "bazel_registry.json"] => Some(Arc::from(b"{}".as_slice())),
            _ => None,
        };
        Ok(bytes.map_or(RegistryIoOutcome::NotFound, RegistryIoOutcome::Found))
    }
}

pub(crate) fn builtin_graph_registry_io() -> Arc<dyn RegistryIo> {
    Arc::new(BuiltinGraphRegistryIo)
}
