//! Identity and routing shared by the declared native support actions.

use super::*;
use crate::source_spawn::configured_platform_properties;

pub(super) const WORKER_PATH: &str = "__slug_native_support__/worker";
const WORKER_PLATFORM_PROPERTY: &str = "slug-native-support-abi";
const WORKER_ABI: &str = "linux-x86_64-v1";
const MAX_WORKER_BYTES: usize = 2 * 1024 * 1024;

pub(super) fn pinned_worker(
    image: Vec<u8>,
    expected: &ReapiDigest,
) -> Result<ReapiBlob, RemoteExecutionError> {
    if !(64..=MAX_WORKER_BYTES).contains(&image.len()) || !static_linux_x86_64(&image) {
        return Err(command_error(
            "native support worker requires a bounded static Linux x86_64 ELF",
        ));
    }
    let blob = ReapiBlob::from_bytes(image);
    if blob.digest() != expected {
        return Err(command_error(
            "native support worker differs from its pinned digest",
        ));
    }
    Ok(blob)
}

fn static_linux_x86_64(image: &[u8]) -> bool {
    if &image[..7] != b"\x7fELF\x02\x01\x01" || image[16..20] != [2, 0, 62, 0] {
        return false;
    }
    let offset = u64::from_le_bytes(image[32..40].try_into().unwrap());
    let count = usize::from(u16::from_le_bytes(image[56..58].try_into().unwrap()));
    if image[54..56] != [56, 0] || !(1..=128).contains(&count) || offset < 64 {
        return false;
    }
    let Some(headers) = usize::try_from(offset)
        .ok()
        .and_then(|start| image.get(start..start.checked_add(56 * count)?))
    else {
        return false;
    };
    let mut executable_load = false;
    for entry in headers.chunks_exact(56) {
        let kind = u32::from_le_bytes(entry[..4].try_into().unwrap());
        if matches!(kind, 2 | 3) {
            return false;
        }
        executable_load |= kind == 1 && entry[4] & 1 != 0;
    }
    executable_load
}

pub(super) fn command(
    context: &slug_analysis_v2::ConfiguredActionOwnerContext,
    defaults: &BTreeMap<String, String>,
    arguments: impl IntoIterator<Item = String>,
    output: &str,
) -> Result<ReapiCommand, RemoteExecutionError> {
    worker_command(
        context,
        defaults,
        arguments,
        vec![output.to_owned()],
        Vec::new(),
    )
}

pub(super) fn directory_command(
    context: &slug_analysis_v2::ConfiguredActionOwnerContext,
    defaults: &BTreeMap<String, String>,
    arguments: impl IntoIterator<Item = String>,
    output: &str,
) -> Result<ReapiCommand, RemoteExecutionError> {
    worker_command(
        context,
        defaults,
        arguments,
        Vec::new(),
        vec![output.to_owned()],
    )
}

fn worker_command(
    context: &slug_analysis_v2::ConfiguredActionOwnerContext,
    defaults: &BTreeMap<String, String>,
    arguments: impl IntoIterator<Item = String>,
    output_files: Vec<String>,
    output_directories: Vec<String>,
) -> Result<ReapiCommand, RemoteExecutionError> {
    let mut properties =
        configured_platform_properties(context, defaults).map_err(command_error)?;
    if let Some(previous) =
        properties.insert(WORKER_PLATFORM_PROPERTY.to_owned(), WORKER_ABI.to_owned())
        && previous != WORKER_ABI
    {
        return Err(command_error(
            "selected platform conflicts with native support worker ABI",
        ));
    }
    Ok(ReapiCommand {
        argv: std::iter::once(WORKER_PATH.to_owned())
            .chain(arguments)
            .collect(),
        env: BTreeMap::new(),
        output_files,
        output_directories,
        platform_properties: properties,
    })
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
pub(super) fn fixture_transport() -> (ActionChainReapiTransport, ReapiDigest) {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    let digest =
        ReapiDigest::parse(&std::env::var("SLUG_V2_NATIVE_SUPPORT_WORKER_DIGEST").unwrap())
            .unwrap();
    assert!((64..=2 * 1024 * 1024).contains(&digest.size_bytes()));
    let image_path = std::env::var_os("SLUG_V2_NATIVE_SUPPORT_WORKER").unwrap();
    let image = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(image_path)
        .unwrap();
    let metadata = image.metadata().unwrap();
    assert!(metadata.is_file());
    assert_eq!(metadata.len(), digest.size_bytes());
    let mut bytes = Vec::new();
    image
        .take(digest.size_bytes() + 1)
        .read_to_end(&mut bytes)
        .unwrap();
    let endpoint = std::env::var("SLUG_V2_NATIVELINK_ENDPOINT").unwrap();
    let config = RemoteConfig::from_args(&[&format!("--remote_executor={endpoint}")]).unwrap();
    let transport =
        ActionChainReapiTransport::with_native_support_worker(config, bytes, &digest).unwrap();
    (transport, digest)
}
