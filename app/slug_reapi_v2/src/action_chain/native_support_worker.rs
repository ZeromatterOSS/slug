//! Identity and routing shared by the declared native support actions.

use std::borrow::Cow;

use super::*;
use crate::source_spawn::configured_platform_properties;

pub(super) const WORKER_PATH: &str = "__slug_native_support__/worker";
const WORKER_PLATFORM_PROPERTY: &str = "slug-native-support-abi";
const WORKER_ABI: &str = "linux-x86_64-v1";
const MAX_WORKER_BYTES: usize = 2 * 1024 * 1024;

/// An immutable worker admitted by its ELF shape and its full REAPI digest.
#[doc(hidden)]
#[derive(Clone)]
pub struct NativeSupportWorker(Arc<ReapiBlob>);

impl NativeSupportWorker {
    pub fn from_pinned_image(
        image: Cow<'_, [u8]>,
        expected: &ReapiDigest,
    ) -> Result<Self, RemoteExecutionError> {
        if !(64..=MAX_WORKER_BYTES).contains(&image.len()) || !static_linux_x86_64(&image) {
            return Err(command_error(
                "native support worker requires a bounded static Linux x86_64 ELF",
            ));
        }
        let blob = ReapiBlob::from_bytes(image.into_owned());
        if blob.digest() != expected {
            return Err(command_error(
                "native support worker differs from its pinned digest",
            ));
        }
        Ok(Self(Arc::new(blob)))
    }

    pub fn digest(&self) -> &ReapiDigest {
        self.blob().digest()
    }

    pub(super) fn blob(&self) -> &ReapiBlob {
        &self.0
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn worker_image() -> Vec<u8> {
        // A single executable PT_LOAD. No test invokes this synthetic header.
        let mut image = vec![0; 120];
        image[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        image[16..20].copy_from_slice(&[2, 0, 62, 0]);
        image[32..40].copy_from_slice(&64u64.to_le_bytes());
        image[54..56].copy_from_slice(&56u16.to_le_bytes());
        image[56..58].copy_from_slice(&1u16.to_le_bytes());
        image[64..68].copy_from_slice(&1u32.to_le_bytes());
        image[68] = 1;
        image
    }

    #[test]
    fn pinned_worker_requires_static_elf_and_exact_digest() {
        let image = worker_image();
        let digest = ReapiDigest::of_bytes(&image);
        let worker =
            NativeSupportWorker::from_pinned_image(Cow::Borrowed(&image), &digest).unwrap();
        assert_eq!(worker.digest(), &digest);

        let mut changed = image.clone();
        changed[63] = 1;
        assert!(matches!(
            NativeSupportWorker::from_pinned_image(Cow::Owned(changed), &digest),
            Err(RemoteExecutionError::Command(message))
                if message == "native support worker differs from its pinned digest"
        ));

        let mut dynamic = image;
        dynamic[64..68].copy_from_slice(&3u32.to_le_bytes());
        let digest = ReapiDigest::of_bytes(&dynamic);
        assert!(matches!(
            NativeSupportWorker::from_pinned_image(Cow::Owned(dynamic), &digest),
            Err(RemoteExecutionError::Command(message))
                if message == "native support worker requires a bounded static Linux x86_64 ELF"
        ));
    }

    #[test]
    fn verified_worker_is_shared_by_transport_instances() {
        let image = worker_image();
        let digest = ReapiDigest::of_bytes(&image);
        let worker =
            NativeSupportWorker::from_pinned_image(Cow::Borrowed(&image), &digest).unwrap();
        let config = RemoteConfig::from_args(&["--remote_executor=grpc://127.0.0.1:8980"]).unwrap();
        for _ in 0..2 {
            let transport =
                ActionChainReapiTransport::new_with_verified_worker(config.clone(), Some(&worker))
                    .unwrap();
            let configured = transport.native_support_worker.as_ref().unwrap();
            assert!(Arc::ptr_eq(&worker.0, &configured.0));
        }
        assert!(
            ActionChainReapiTransport::new(config.clone())
                .unwrap()
                .native_support_worker
                .is_none()
        );

        let legacy =
            ActionChainReapiTransport::with_native_support_worker(config, image, &digest).unwrap();
        assert_eq!(
            legacy.native_support_worker.as_ref().unwrap().digest(),
            &digest
        );
        assert!(matches!(
            ActionChainReapiTransport::with_native_support_worker(
                RemoteConfig::from_args(&[]).unwrap(),
                Vec::new(),
                &digest,
            ),
            Err(RemoteExecutionError::MissingExecutor)
        ));
    }
}
