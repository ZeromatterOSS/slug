use std::cell::OnceCell;
use std::io;
use std::io::Read;
use std::io::Seek;
use std::io::Write;
use std::net::SocketAddr;
use std::net::ToSocketAddrs;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Context;
use std::task::Poll;
use std::time::Duration;

use http_body_util::BodyExt;
use http_body_util::Empty;
use hyper::Request;
use hyper::body::Bytes;
use hyper::body::Incoming;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use sha2::Digest;
use sha2::Sha256;
use tokio::io::AsyncRead;
use tokio::io::AsyncWrite;
use tokio::io::ReadBuf;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

use super::repository_archive::SelectedBcrArchive;
use super::repository_archive::SelectedBcrOverlay;
use super::repository_archive::SelectedBcrPatch;
use super::repository_archive_checksum::ArchiveChecksum;
use super::repository_io::ArchiveMaterializationError;
use super::repository_io::source_service::SourceCounter;
use super::repository_io::source_service::SourceServiceScope;
use super::repository_io::source_service::{self};
mod scoped;

pub(super) const CAPTURE_LIMIT: u64 = 128 * 1024 * 1024;
const MODULE_CAPTURE_LIMIT: u64 = 1024 * 1024;
const PATCH_CAPTURE_LIMIT: u64 = 8 * 1024 * 1024;
const OVERLAY_CAPTURE_LIMIT: u64 = 64 * 1024 * 1024;
const SELECTED_EXTENSION_CAPTURE_LIMIT: u64 = 32 * 1024 * 1024;
const MAX_ADDRESSES: usize = 64;
const MAX_REDIRECTS: usize = 39;

/// A candidate is accepted only after its destination's checksum proof. A
/// checksum miss drops the writer and advances the ordered search.
pub(super) struct ArchiveDestination<'a, W, T, E> {
    pub(super) checksum: ArchiveChecksum,
    pub(super) open: fn() -> io::Result<W>,
    pub(super) accept: &'a dyn Fn(W) -> Result<Option<T>, E>,
}

impl
    ArchiveDestination<
        '_,
        tempfile::NamedTempFile,
        tempfile::NamedTempFile,
        ArchiveMaterializationError,
    >
{
    pub(super) fn named(integrity: [u8; 32]) -> Self {
        Self {
            checksum: ArchiveChecksum::Streamed(integrity),
            open: tempfile::NamedTempFile::new,
            accept: &|capture| Ok(Some(capture)),
        }
    }
}

#[derive(Clone, Copy)]
struct Limits {
    capture_bytes: u64,
    connect: Duration,
    header: Duration,
    frame: Duration,
    disposal: Duration,
}

impl Limits {
    const NATIVE: Self = Self {
        capture_bytes: CAPTURE_LIMIT,
        connect: Duration::from_secs(15),
        header: Duration::from_secs(30),
        frame: Duration::from_secs(30),
        disposal: Duration::from_secs(5),
    };
}

enum ArchiveStream {
    Tls(tokio_rustls::client::TlsStream<TcpStream>),
    #[cfg(test)]
    Plain(TcpStream),
    #[cfg(test)]
    StalledShutdown(StalledShutdown),
}

impl AsyncRead for ArchiveStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tls(stream) => Pin::new(stream).poll_read(cx, buffer),
            #[cfg(test)]
            Self::Plain(stream) => Pin::new(stream).poll_read(cx, buffer),
            #[cfg(test)]
            Self::StalledShutdown(stream) => Pin::new(stream).poll_read(cx, buffer),
        }
    }
}

impl AsyncWrite for ArchiveStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Tls(stream) => Pin::new(stream).poll_write(cx, bytes),
            #[cfg(test)]
            Self::Plain(stream) => Pin::new(stream).poll_write(cx, bytes),
            #[cfg(test)]
            Self::StalledShutdown(stream) => Pin::new(stream).poll_write(cx, bytes),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tls(stream) => Pin::new(stream).poll_flush(cx),
            #[cfg(test)]
            Self::Plain(stream) => Pin::new(stream).poll_flush(cx),
            #[cfg(test)]
            Self::StalledShutdown(stream) => Pin::new(stream).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tls(stream) => Pin::new(stream).poll_shutdown(cx),
            #[cfg(test)]
            Self::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            #[cfg(test)]
            Self::StalledShutdown(stream) => Pin::new(stream).poll_shutdown(cx),
        }
    }
}

#[cfg(test)]
struct StalledShutdown(TcpStream);

#[cfg(test)]
impl AsyncRead for StalledShutdown {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_read(cx, buffer)
    }
}

#[cfg(test)]
impl AsyncWrite for StalledShutdown {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().0).poll_write(cx, bytes)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Pending
    }
}

type HttpIo = TokioIo<ArchiveStream>;
type HttpConnection = http1::Connection<HttpIo, Empty<Bytes>>;
type HttpSender = http1::SendRequest<Empty<Bytes>>;

trait Environment {
    fn limits(&self) -> Limits;
    fn prepare_https(&self) -> Result<(), String> {
        Ok(())
    }
    fn resolve(&self, url: &url::Url) -> Result<Vec<SocketAddr>, String>;
    fn connect(
        &self,
        runtime: &tokio::runtime::Runtime,
        url: &url::Url,
        address: SocketAddr,
    ) -> Result<ArchiveStream, String>;
    fn capture(&self) -> Result<tempfile::NamedTempFile, String>;
}

struct NativeEnvironment {
    tls: OnceCell<Result<Arc<rustls::ClientConfig>, String>>,
}

impl NativeEnvironment {
    fn new() -> Self {
        Self {
            tls: OnceCell::new(),
        }
    }

    fn load_tls() -> Result<Arc<rustls::ClientConfig>, String> {
        let loaded = rustls_native_certs::load_native_certs();
        let mut roots = rustls::RootCertStore::empty();
        for certificate in loaded.certs {
            roots
                .add(certificate)
                .map_err(|error| format!("loading native TLS certificate: {error}"))?;
        }
        if roots.is_empty() {
            return Err(format!(
                "loading native TLS roots produced no certificates{}",
                loaded
                    .errors
                    .last()
                    .map(|error| format!(": {error}"))
                    .unwrap_or_default()
            ));
        }
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|error| format!("configuring TLS: {error}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Arc::new(tls))
    }
}

impl Environment for NativeEnvironment {
    fn limits(&self) -> Limits {
        Limits::NATIVE
    }

    fn prepare_https(&self) -> Result<(), String> {
        self.tls
            .get_or_init(Self::load_tls)
            .as_ref()
            .map(|_| ())
            .map_err(Clone::clone)
    }

    fn resolve(&self, url: &url::Url) -> Result<Vec<SocketAddr>, String> {
        let host = url.host_str().ok_or("BCR archive URL has no host")?;
        let port = url
            .port_or_known_default()
            .ok_or("BCR archive URL has no port")?;
        #[cfg(feature = "native-probe-observer")]
        crate::runtime::probe_observer::record_source_admission(
            crate::runtime::probe_observer::SourceAdmission::ArchiveRemote,
        );
        let addresses = (host, port)
            .to_socket_addrs()
            .map_err(|error| format!("resolving {host}: {error}"))?
            .take(MAX_ADDRESSES + 1)
            .collect::<Vec<_>>();
        if addresses.is_empty() {
            return Err(format!("resolving {host}: no addresses"));
        }
        if addresses.len() > MAX_ADDRESSES {
            return Err(format!(
                "resolving {host}: more than {MAX_ADDRESSES} addresses"
            ));
        }
        Ok(addresses)
    }

    fn connect(
        &self,
        runtime: &tokio::runtime::Runtime,
        url: &url::Url,
        address: SocketAddr,
    ) -> Result<ArchiveStream, String> {
        let tls = self
            .tls
            .get()
            .expect("HTTPS prepared before connect")
            .as_ref()
            .map_err(Clone::clone)?
            .clone();
        let stream = runtime
            .block_on(async { timeout(self.limits().connect, TcpStream::connect(address)).await })
            .map_err(|_| "TCP connect timed out".to_owned())?
            .map_err(|error| format!("TCP connect: {error}"))?;
        let host = url.host_str().ok_or("BCR archive URL has no host")?;
        let server_name = rustls::pki_types::ServerName::try_from(host.to_owned())
            .map_err(|error| format!("TLS server name {host}: {error}"))?;
        let stream = runtime
            .block_on(async {
                timeout(
                    self.limits().header,
                    TlsConnector::from(tls).connect(server_name, stream),
                )
                .await
            })
            .map_err(|_| "TLS handshake timed out".to_owned())?
            .map_err(|error| format!("TLS handshake: {error}"))?;
        Ok(ArchiveStream::Tls(stream))
    }

    fn capture(&self) -> Result<tempfile::NamedTempFile, String> {
        tempfile::NamedTempFile::new().map_err(|error| format!("creating capture: {error}"))
    }
}

pub(super) fn capture_selected_bcr(
    plan: &SelectedBcrArchive,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<tempfile::NamedTempFile, ArchiveMaterializationError> {
    capture_selected_bcr_with_distdirs(
        plan,
        runtime,
        active,
        scope,
        &super::ArchiveDistdirPolicy::default(),
    )
}

pub(super) fn capture_selected_bcr_with_distdirs(
    plan: &SelectedBcrArchive,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
    archive_distdirs: &super::ArchiveDistdirPolicy,
) -> Result<tempfile::NamedTempFile, ArchiveMaterializationError> {
    for original in &plan.urls {
        if let Some(capture) = archive_distdirs
            .try_capture(
                original,
                plan.integrity,
                CAPTURE_LIMIT,
                "archive",
                active,
                scope,
            )
            .map_err(ArchiveMaterializationError::transport)?
        {
            return Ok(capture);
        }
    }

    if let Some(scope) = scope {
        return scoped::capture_urls(
            &plan.urls,
            plan.integrity,
            CAPTURE_LIMIT,
            "archive",
            runtime,
            active,
            scope,
        );
    }
    let environment = NativeEnvironment::new();
    capture_selected_bcr_with(plan, runtime, active, &environment)
}

/// Capture one SHA-pinned generated-repository archive without retaining its
/// bytes in the DICE effect plan. The caller owns the returned temporary file.
pub(super) fn capture_selected_generated_archive(
    urls: &[String],
    sha256: [u8; 32],
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<tempfile::NamedTempFile, ArchiveMaterializationError> {
    capture_selected_generated_archive_with_distdirs(
        urls,
        sha256,
        runtime,
        active,
        scope,
        &super::ArchiveDistdirPolicy::default(),
    )
}

pub(super) fn capture_selected_generated_archive_with_distdirs(
    urls: &[String],
    sha256: [u8; 32],
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
    archive_distdirs: &super::ArchiveDistdirPolicy,
) -> Result<tempfile::NamedTempFile, ArchiveMaterializationError> {
    for original in urls {
        if let Some(capture) = archive_distdirs
            .try_capture(
                original,
                sha256,
                CAPTURE_LIMIT,
                "generated archive",
                active,
                scope,
            )
            .map_err(ArchiveMaterializationError::transport)?
        {
            return Ok(capture);
        }
    }

    if let Some(scope) = scope {
        return scoped::capture_urls(
            urls,
            sha256,
            CAPTURE_LIMIT,
            "generated archive",
            runtime,
            active,
            scope,
        );
    }
    let environment = NativeEnvironment::new();
    capture_urls(
        urls,
        sha256,
        environment.limits().capture_bytes,
        "generated archive",
        runtime,
        active,
        &environment,
    )
}

/// Scoped native Archive and Source use the same ordered acquisition as a
/// named capture, filling their own pre-admitted destination.
#[cfg(target_os = "linux")]
pub(super) fn capture_scoped_archive_into<W: Write, T, E: From<ArchiveMaterializationError>>(
    urls: &[impl AsRef<str>],
    subject: &'static str,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: &Arc<SourceServiceScope>,
    distdirs: &super::ArchiveDistdirPolicy,
    destination: &ArchiveDestination<'_, W, T, E>,
) -> Result<T, E> {
    if destination.checksum.expected().is_some() {
        for original in urls {
            if let Some(capture) = distdirs.try_capture_into(
                original.as_ref(),
                None,
                CAPTURE_LIMIT,
                subject,
                active,
                Some(scope),
                destination,
            )? {
                return Ok(capture);
            }
        }
    }
    scoped::capture_urls_into(
        urls,
        CAPTURE_LIMIT,
        subject,
        runtime,
        active,
        scope,
        destination,
    )
}

#[cfg(target_os = "linux")]
pub(super) fn verify_scoped_archive(
    urls: &[impl AsRef<str>],
    expected: [u8; 32],
    subject: &'static str,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: &Arc<SourceServiceScope>,
    distdirs: &super::ArchiveDistdirPolicy,
) -> Result<(), ArchiveMaterializationError> {
    capture_scoped_archive_into(
        urls,
        subject,
        runtime,
        active,
        scope,
        distdirs,
        &ArchiveDestination {
            checksum: ArchiveChecksum::VerifyOnly(expected),
            open: || Ok(io::sink()),
            accept: &|_| Ok(Some(())),
        },
    )
}

fn capture_selected_bcr_with(
    plan: &SelectedBcrArchive,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    environment: &impl Environment,
) -> Result<tempfile::NamedTempFile, ArchiveMaterializationError> {
    capture_urls(
        &plan.urls,
        plan.integrity,
        environment.limits().capture_bytes,
        "archive",
        runtime,
        active,
        environment,
    )
}

pub(super) fn capture_selected_bcr_module(
    plan: &SelectedBcrArchive,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<tempfile::NamedTempFile, ArchiveMaterializationError> {
    if let Some(scope) = scope {
        return scoped::capture_urls(
            std::slice::from_ref(&plan.module_url),
            plan.module_integrity,
            MODULE_CAPTURE_LIMIT,
            "MODULE",
            runtime,
            active,
            scope,
        );
    }
    let environment = NativeEnvironment::new();
    capture_urls(
        std::slice::from_ref(&plan.module_url),
        plan.module_integrity,
        MODULE_CAPTURE_LIMIT,
        "MODULE",
        runtime,
        active,
        &environment,
    )
}

pub(super) fn capture_selected_bcr_overlay(
    overlay: &SelectedBcrOverlay,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<tempfile::NamedTempFile, ArchiveMaterializationError> {
    if let Some(scope) = scope {
        return scoped::capture_urls(
            &overlay.urls,
            overlay.integrity,
            OVERLAY_CAPTURE_LIMIT,
            "overlay",
            runtime,
            active,
            scope,
        );
    }
    let environment = NativeEnvironment::new();
    capture_urls(
        &overlay.urls,
        overlay.integrity,
        OVERLAY_CAPTURE_LIMIT,
        "overlay",
        runtime,
        active,
        &environment,
    )
}

pub(super) fn capture_selected_bcr_patch(
    patch: &SelectedBcrPatch,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<tempfile::NamedTempFile, ArchiveMaterializationError> {
    if let Some(scope) = scope {
        return scoped::capture_urls(
            std::slice::from_ref(&patch.url),
            patch.integrity,
            PATCH_CAPTURE_LIMIT,
            "patch",
            runtime,
            active,
            scope,
        );
    }
    let environment = NativeEnvironment::new();
    capture_urls(
        std::slice::from_ref(&patch.url),
        patch.integrity,
        PATCH_CAPTURE_LIMIT,
        "patch",
        runtime,
        active,
        &environment,
    )
}

/// Capture one checksum-pinned module-extension artifact without giving the
/// extension a repository or a physical output path. The temporary capture is
/// unlinked when the verified bytes have been transferred to the caller.
pub(super) fn capture_selected_extension_artifact(
    request: Arc<slug_bzlmod_v2::SelectedExtensionDownloadRequest>,
    resources: &slug_bzlmod_v2::SelectedScratchResources,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
    distdirs: &super::ArchiveDistdirPolicy,
) -> Result<slug_bzlmod_v2::SelectedExtensionDownloadVerified, String> {
    let capture = capture_selected_extension_file(
        request.url(),
        *request.sha256(),
        runtime,
        active,
        scope,
        Some((distdirs, request.output())),
    )?;
    transfer_selected_capture(capture, request, resources, active, scope)
}

pub(super) fn capture_selected_extension_file(
    url: &str,
    sha256: [u8; 32],
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
    local: Option<(
        &super::ArchiveDistdirPolicy,
        &slug_bzlmod_v2::HostRepositoryRelativePath,
    )>,
) -> Result<tempfile::NamedTempFile, String> {
    if let Some((distdirs, output)) = local
        && let Some(capture) = distdirs
            .try_capture_into(
                url,
                Some(output),
                SELECTED_EXTENSION_CAPTURE_LIMIT,
                "selected extension artifact",
                active,
                scope,
                &ArchiveDestination::named(sha256),
            )
            .map_err(|error| selected_extension_capture_error(error.message))?
    {
        return Ok(capture);
    }
    if let Some(scope) = scope {
        return scoped::capture_one(
            url,
            sha256,
            SELECTED_EXTENSION_CAPTURE_LIMIT,
            "selected extension artifact",
            runtime,
            active,
            scope,
        )
        .map_err(selected_extension_capture_error);
    }
    capture_selected_extension_file_with(url, sha256, runtime, active, &NativeEnvironment::new())
}

fn capture_selected_extension_file_with(
    url: &str,
    sha256: [u8; 32],
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    environment: &impl Environment,
) -> Result<tempfile::NamedTempFile, String> {
    if !active() {
        return Err("selected extension artifact capture cancelled".into());
    }
    capture_one(
        url,
        sha256,
        SELECTED_EXTENSION_CAPTURE_LIMIT,
        "selected extension artifact",
        runtime,
        active,
        environment,
    )
    .map_err(selected_extension_capture_error)
}

fn transfer_selected_capture(
    mut capture: tempfile::NamedTempFile,
    request: Arc<slug_bzlmod_v2::SelectedExtensionDownloadRequest>,
    resources: &slug_bzlmod_v2::SelectedScratchResources,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<slug_bzlmod_v2::SelectedExtensionDownloadVerified, String> {
    use crate::runtime::dice::source_service::SourceBufferSite;
    use crate::runtime::dice::source_service::SourceBufferUnit;

    let live = || -> anyhow::Result<()> {
        source_service::check(scope).map_err(anyhow::Error::msg)?;
        anyhow::ensure!(active(), "selected extension artifact capture cancelled");
        Ok(())
    };
    live().map_err(|error| error.to_string())?;
    let size = capture
        .as_file()
        .metadata()
        .map_err(|_| "selected extension artifact capture unreadable")?
        .len();
    if size > SELECTED_EXTENSION_CAPTURE_LIMIT {
        return Err("selected extension artifact exceeds 33554432 byte capture limit".into());
    }
    let size = size as usize;
    capture
        .as_file_mut()
        .rewind()
        .map_err(|_| "selected extension artifact capture unreadable")?;
    let result = slug_bzlmod_v2::SelectedExtensionDownloadVerified::capture(
        request,
        resources,
        size,
        |bytes| -> anyhow::Result<()> {
            let file = capture.as_file_mut();
            // The destination borrows the charged final allocation. Read in
            // bounded chunks to observe cancellation without an I/O copy.
            for chunk in bytes.chunks_mut(64 * 1024) {
                live()?;
                file.read_exact(chunk).map_err(|error| match error.kind() {
                    io::ErrorKind::UnexpectedEof => {
                        anyhow::anyhow!("selected extension artifact capture changed length")
                    }
                    _ => anyhow::anyhow!("selected extension artifact capture unreadable"),
                })?;
            }
            live()?;
            match file.read_exact(&mut [0]) {
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(()),
                Err(_) => Err(anyhow::anyhow!(
                    "selected extension artifact capture unreadable"
                )),
                Ok(()) => {
                    if let Some(scope) = scope {
                        return Err(scope
                            .poison_buffer_limit_at(
                                SourceBufferSite::SelectedPayloadGrowth,
                                size + 1,
                                size,
                                SourceBufferUnit::Bytes,
                            )
                            .into());
                    }
                    Err(anyhow::anyhow!(
                        "selected extension artifact capture changed length"
                    ))
                }
            }
        },
    )
    .map_err(|error| {
        if matches!(
            error.downcast_ref::<slug_bzlmod_v2::SelectedExtensionDownloadError>(),
            Some(slug_bzlmod_v2::SelectedExtensionDownloadError::ChecksumMismatch)
        ) {
            "selected extension artifact SHA-256 mismatch".into()
        } else {
            error.to_string()
        }
    })?;
    live().map_err(|error| error.to_string())?;
    Ok(result)
}

// The transport may have seen a URL query or file pathname. Do not propagate
// either through a selected-extension diagnostic, including parse/IO errors.
fn selected_extension_capture_error(error: String) -> String {
    if error.contains("no longer active") {
        "selected extension artifact capture cancelled".into()
    } else if error.contains("SHA-256 SRI mismatch") {
        "selected extension artifact SHA-256 mismatch".into()
    } else if error.contains("byte capture limit") {
        "selected extension artifact exceeds 33554432 byte capture limit".into()
    } else if error.contains("redirect") || error.contains("Redirect") {
        "selected extension artifact redirect failed".into()
    } else {
        "selected extension artifact transport failed".into()
    }
}

fn capture_urls(
    urls: &[String],
    integrity: [u8; 32],
    capture_limit: u64,
    subject: &'static str,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    environment: &impl Environment,
) -> Result<tempfile::NamedTempFile, ArchiveMaterializationError> {
    let mut last = None;
    for url in urls {
        if !active() {
            return Err(ArchiveMaterializationError::transport(
                "repository session is no longer active",
            ));
        }
        match capture_one(
            url,
            integrity,
            capture_limit,
            subject,
            runtime,
            active,
            environment,
        ) {
            Ok(capture) => return Ok(capture),
            Err(error) => last = Some(error),
        }
    }
    Err(ArchiveMaterializationError::transport(format!(
        "selected-registry BCR {subject} capture failed: {}",
        last.unwrap_or_else(|| "no archive URL".into())
    )))
}

fn capture_one(
    original: &str,
    integrity: [u8; 32],
    capture_limit: u64,
    subject: &'static str,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    environment: &impl Environment,
) -> Result<tempfile::NamedTempFile, String> {
    let mut capture = environment.capture()?;
    if original
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
    {
        return super::repository_archive_file::capture_file(
            original,
            capture,
            integrity,
            capture_limit,
            subject,
            active,
            None,
        );
    }
    let mut url = url::Url::parse(original).map_err(|error| error.to_string())?;
    for redirect in 0..=MAX_REDIRECTS {
        if !active() {
            return Err("repository session is no longer active".into());
        }
        let response = request(&url, runtime, active, environment)?;
        let status = response.status;
        let location = response.location;
        let content_length = response.content_length;
        let mut body = response.body;
        let mut connection = response.connection;
        let sender = response.sender;
        if redirect_status(status) {
            drop(body);
            finish(runtime, connection, sender, environment.limits())?;
            if redirect == MAX_REDIRECTS {
                return Err("BCR archive rejected the 40th redirect".into());
            }
            let location = location.ok_or("redirect response missing Location")?;
            url = url
                .join(&location)
                .map_err(|error| format!("redirect URL: {error}"))?;
            validate_https(&url)?;
            continue;
        }
        if status != hyper::StatusCode::OK && status != hyper::StatusCode::PARTIAL_CONTENT {
            drop(body);
            let _ = finish(runtime, connection, sender, environment.limits());
            return Err(format!("HTTP status {status}"));
        }
        let content_length = match content_length
            .map(|value| {
                value
                    .parse::<u64>()
                    .map_err(|_| "invalid Content-Length".to_owned())
            })
            .transpose()
        {
            Ok(length) => length,
            Err(error) => {
                drop(body);
                let _ = finish(runtime, connection, sender, environment.limits());
                return Err(error);
            }
        };
        if content_length.is_some_and(|length| length > capture_limit) {
            drop(body);
            let _ = finish(runtime, connection, sender, environment.limits());
            return Err(format!(
                "BCR {subject} exceeds {capture_limit} byte capture limit"
            ));
        }
        let mut hasher = Sha256::new();
        let body_result = capture_body(
            runtime,
            active,
            environment.limits(),
            capture_limit,
            subject,
            &mut body,
            &mut connection,
            &mut capture,
            &mut hasher,
        );
        drop(body);
        let disposal = finish(runtime, connection, sender, environment.limits());
        body_result?;
        disposal?;
        capture
            .flush()
            .map_err(|error| format!("flushing capture: {error}"))?;
        if hasher.finalize().as_slice() != integrity {
            return Err(format!("BCR {subject} SHA-256 SRI mismatch"));
        }
        return Ok(capture);
    }
    Err("BCR archive rejected the 40th redirect".into())
}

fn capture_body(
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    limits: Limits,
    capture_limit: u64,
    subject: &'static str,
    body: &mut Incoming,
    connection: &mut Option<Pin<Box<HttpConnection>>>,
    capture: &mut tempfile::NamedTempFile,
    hasher: &mut Sha256,
) -> Result<(), String> {
    let mut written = 0u64;
    loop {
        if !active() {
            return Err("repository session is no longer active".into());
        }
        let Some(frame) = next_frame(runtime, body, connection, limits)? else {
            return Ok(());
        };
        if let Ok(data) = frame.into_data() {
            written = written
                .checked_add(data.len() as u64)
                .filter(|size| *size <= capture_limit)
                .ok_or_else(|| {
                    format!("BCR {subject} exceeds {capture_limit} byte capture limit")
                })?;
            capture
                .write_all(&data)
                .map_err(|error| format!("writing capture: {error}"))?;
            hasher.update(&data);
        }
    }
}

struct ResponseOwner {
    status: hyper::StatusCode,
    location: Option<String>,
    content_length: Option<String>,
    body: Incoming,
    connection: Option<Pin<Box<HttpConnection>>>,
    sender: HttpSender,
}

fn request(
    url: &url::Url,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    environment: &impl Environment,
) -> Result<ResponseOwner, String> {
    validate_https(url)?;
    environment.prepare_https()?;
    let addresses = environment.resolve(url)?;
    if addresses.len() > MAX_ADDRESSES {
        return Err(format!(
            "BCR archive resolver returned more than {MAX_ADDRESSES} addresses"
        ));
    }
    let mut last = None;
    for address in addresses {
        if !active() {
            return Err("repository session is no longer active".into());
        }
        match request_address(url, address, runtime, environment) {
            Ok(response) => return Ok(response),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| "BCR archive resolver returned no addresses".into()))
}

fn request_address(
    url: &url::Url,
    address: SocketAddr,
    runtime: &tokio::runtime::Runtime,
    environment: &impl Environment,
) -> Result<ResponseOwner, String> {
    let stream = environment.connect(runtime, url, address)?;
    let (mut sender, connection) = runtime
        .block_on(async {
            timeout(
                environment.limits().header,
                http1::handshake(TokioIo::new(stream)),
            )
            .await
        })
        .map_err(|_| "HTTP handshake timed out".to_owned())?
        .map_err(|error| format!("HTTP handshake: {error}"))?;
    let uri = url
        .as_str()
        .parse::<hyper::Uri>()
        .map_err(|error| format!("parsing request URI: {error}"))?;
    let authority = uri
        .authority()
        .ok_or("BCR archive URL has no authority")?
        .as_str();
    let target = uri
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/");
    let request = Request::builder()
        .method("GET")
        .uri(target)
        .header(hyper::header::HOST, authority)
        .body(Empty::new())
        .map_err(|error| format!("building request: {error}"))?;
    let mut connection = Box::pin(connection);
    let (response, connection_completed) = runtime
        .block_on(async {
            timeout(environment.limits().header, async {
                let mut response = Box::pin(sender.send_request(request));
                tokio::select! {
                    biased;
                    response = response.as_mut() => {
                        response
                            .map(|response| (response, false))
                            .map_err(|error| format!("HTTP response: {error}"))
                    }
                    result = connection.as_mut() => {
                        result.map_err(|error| {
                            format!("HTTP connection ended before response: {error}")
                        })?;
                        response
                            .await
                            .map(|response| (response, true))
                            .map_err(|error| format!("HTTP response: {error}"))
                    }
                }
            })
            .await
        })
        .map_err(|_| "HTTP response header timed out".to_owned())??;
    let location = response
        .headers()
        .get(hyper::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let content_length = response
        .headers()
        .get(hyper::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    Ok(ResponseOwner {
        status: response.status(),
        location,
        content_length,
        body: response.into_body(),
        connection: (!connection_completed).then_some(connection),
        sender,
    })
}

fn validate_https(url: &url::Url) -> Result<(), String> {
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("BCR archive URL must be unauthenticated HTTPS".into());
    }
    Ok(())
}

fn redirect_status(status: hyper::StatusCode) -> bool {
    matches!(
        status,
        hyper::StatusCode::MOVED_PERMANENTLY
            | hyper::StatusCode::FOUND
            | hyper::StatusCode::SEE_OTHER
            | hyper::StatusCode::TEMPORARY_REDIRECT
    )
}

fn next_frame(
    runtime: &tokio::runtime::Runtime,
    body: &mut Incoming,
    connection: &mut Option<Pin<Box<HttpConnection>>>,
    limits: Limits,
) -> Result<Option<hyper::body::Frame<Bytes>>, String> {
    if connection.is_none() {
        return runtime
            .block_on(async { timeout(limits.frame, body.frame()).await })
            .map_err(|_| "HTTP body frame timed out".to_owned())?
            .transpose()
            .map_err(|error| error.to_string());
    }
    enum FrameProgress {
        Frame(Option<Result<hyper::body::Frame<Bytes>, hyper::Error>>),
        Connection(hyper::Result<()>),
    }
    let progress = runtime
        .block_on(async {
            timeout(limits.frame, async {
                tokio::select! {
                    biased;
                    frame = body.frame() => FrameProgress::Frame(frame),
                    result = connection.as_mut().expect("checked connection").as_mut() => {
                        FrameProgress::Connection(result)
                    }
                }
            })
            .await
        })
        .map_err(|_| "HTTP body frame timed out".to_owned())?;
    match progress {
        FrameProgress::Frame(frame) => frame.transpose().map_err(|error| error.to_string()),
        FrameProgress::Connection(Ok(())) => {
            *connection = None;
            runtime
                .block_on(async { timeout(limits.frame, body.frame()).await })
                .map_err(|_| "HTTP body frame timed out".to_owned())?
                .transpose()
                .map_err(|error| error.to_string())
        }
        FrameProgress::Connection(Err(error)) => {
            Err(format!("HTTP connection ended while reading body: {error}"))
        }
    }
}

fn finish(
    runtime: &tokio::runtime::Runtime,
    mut connection: Option<Pin<Box<HttpConnection>>>,
    sender: HttpSender,
    limits: Limits,
) -> Result<(), String> {
    drop(sender);
    let Some(connection) = connection.as_mut() else {
        return Ok(());
    };
    match runtime.block_on(async { timeout(limits.disposal, connection.as_mut()).await }) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(format!("HTTP connection disposal: {error}")),
        Err(_) => Err("HTTP connection disposal timed out".into()),
    }
}

#[cfg(test)]
#[path = "tests/repository_archive_http_tests.rs"]
mod tests;

pub(super) fn charge_distdir_capture(scope: &SourceServiceScope) -> Result<(), String> {
    scoped::charge_distdir_capture(scope).map_err(|error| error.to_string())
}
