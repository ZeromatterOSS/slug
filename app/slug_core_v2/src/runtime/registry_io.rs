/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use dice::DiceDataBuilder;
use http_body_util::BodyExt;
use http_body_util::Empty;
use hyper::Uri;
use hyper::body::Incoming;
use hyper_rustls::ConfigBuilderExt;
use hyper_rustls::HttpsConnector;
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use slug_bzlmod_v2::RegistryFileUrl;
use slug_bzlmod_v2::RegistryIo;
use slug_bzlmod_v2::RegistryIoOutcome;
use slug_bzlmod_v2::RegistryTransportError;
use slug_bzlmod_v2::install_registry_io;

type HyperClient = Client<HttpsConnector<HttpConnector>, Empty<Bytes>>;
pub(in crate::runtime) type RegistryTls = Result<Arc<rustls::ClientConfig>, Arc<str>>;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) mod epoch_jobs;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod local_jobs;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) mod pooled_epoch;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use local_jobs::LocalRegistryDrain;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) use local_jobs::LocalRegistryJobs;

struct HyperRegistryIo {
    client: Result<HyperClient, Arc<str>>,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    local_jobs: Option<Arc<LocalRegistryJobs>>,
}

impl HyperRegistryIo {
    #[cfg(test)]
    fn new() -> Self {
        Self::with_tls(&load_registry_tls())
    }

    fn with_tls(tls: &RegistryTls) -> Self {
        let client = tls.as_ref().map_err(Arc::clone).map(|config| {
            let mut connector = HttpConnector::new();
            connector.enforce_http(false);
            Client::builder(TokioExecutor::new()).build(registry_connector(config, connector))
        });
        Self {
            client,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            local_jobs: None,
        }
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn with_local_jobs(mut self, jobs: Option<Arc<LocalRegistryJobs>>) -> Self {
        self.local_jobs = jobs;
        self
    }
}

#[async_trait]
impl RegistryIo for HyperRegistryIo {
    async fn read_exact(
        &self,
        url: &RegistryFileUrl,
    ) -> Result<RegistryIoOutcome, RegistryTransportError> {
        if url.as_str().starts_with("file:") {
            return self.read_local_file(url).await;
        }
        let client = self.client.as_ref().map_err(registry_tls_error)?;
        read_remote(url, |uri| client.get(uri)).await
    }

    async fn read_local_exact(
        &self,
        url: &RegistryFileUrl,
        path: &Path,
    ) -> Result<RegistryIoOutcome, RegistryTransportError> {
        self.read_local_path(url, path).await
    }
}

fn load_registry_tls() -> RegistryTls {
    rustls::ClientConfig::builder()
        .with_native_roots()
        .map(|builder| Arc::new(builder.with_no_client_auth()))
        .map_err(|error| {
            Arc::from(format!(
                "loading native TLS roots for registry HTTP client: {error}"
            ))
        })
}

fn registry_connector<C>(tls: &rustls::ClientConfig, connector: C) -> HttpsConnector<C> {
    HttpsConnectorBuilder::new()
        .with_tls_config(tls.clone())
        .https_or_http()
        .enable_http1()
        .enable_http2()
        .wrap_connector(connector)
}

fn registry_tls_error(message: &Arc<str>) -> RegistryTransportError {
    RegistryTransportError {
        cause: None,
        message: message.as_ref().into(),
    }
}

async fn read_remote<F>(
    url: &RegistryFileUrl,
    get: impl FnOnce(Uri) -> F,
) -> Result<RegistryIoOutcome, RegistryTransportError>
where
    F: Future<Output = Result<hyper::Response<Incoming>, hyper_util::client::legacy::Error>>,
{
    let uri = url
        .as_str()
        .parse::<Uri>()
        .map_err(|error| RegistryTransportError {
            cause: None,
            message: format!("invalid registry URL {}: {error}", url.as_str()).into(),
        })?;
    #[cfg(feature = "native-probe-observer")]
    crate::runtime::probe_observer::record_source_admission(
        crate::runtime::probe_observer::SourceAdmission::RegistryRemote,
    );
    let response = get(uri).await.map_err(|error| RegistryTransportError {
        cause: None,
        message: format!("registry GET {} failed: {error}", url.as_str()).into(),
    })?;
    let status = response.status();
    if status == hyper::StatusCode::NOT_FOUND {
        return Ok(RegistryIoOutcome::NotFound);
    }
    if !status.is_success() {
        return Err(RegistryTransportError {
            cause: None,
            message: format!("registry GET {} returned HTTP {status}", url.as_str()).into(),
        });
    }
    let body = response
        .into_body()
        .collect()
        .await
        .map_err(|error| RegistryTransportError {
            cause: None,
            message: format!(
                "reading registry response body from {}: {error}",
                url.as_str()
            )
            .into(),
        })?
        .to_bytes();
    Ok(RegistryIoOutcome::Found(Arc::from(body.as_ref())))
}

impl HyperRegistryIo {
    async fn read_local_file(
        &self,
        url: &RegistryFileUrl,
    ) -> Result<RegistryIoOutcome, RegistryTransportError> {
        let Some(path) = url.as_str().strip_prefix("file://") else {
            return Err(RegistryTransportError {
                cause: None,
                message: format!("invalid local registry URL {}", url.as_str()).into(),
            });
        };
        if !path.starts_with('/') {
            return Err(RegistryTransportError {
                cause: None,
                message: format!("invalid local registry URL {}", url.as_str()).into(),
            });
        }
        self.read_local_path(url, Path::new(path)).await
    }

    async fn read_local_path(
        &self,
        url: &RegistryFileUrl,
        path: &Path,
    ) -> Result<RegistryIoOutcome, RegistryTransportError> {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let read = match &self.local_jobs {
            Some(jobs) => jobs.read(path).await,
            None => tokio::fs::read(path).await,
        };
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        let read = tokio::fs::read(path).await;
        match read {
            Ok(bytes) => {
                #[cfg(feature = "native-probe-observer")]
                crate::runtime::probe_observer::record_source_admission(
                    crate::runtime::probe_observer::SourceAdmission::RegistryFile,
                );
                Ok(RegistryIoOutcome::Found(Arc::from(bytes)))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(RegistryIoOutcome::NotFound)
            }
            Err(error) => Err(RegistryTransportError {
                cause: None,
                message: format!("reading local registry file {}: {error}", url.as_str()).into(),
            }),
        }
    }
}

pub(in crate::runtime) fn install(
    builder: &mut DiceDataBuilder,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    jobs: Option<Arc<LocalRegistryJobs>>,
) -> RegistryTls {
    let tls = load_registry_tls();
    let io = HyperRegistryIo::with_tls(&tls);
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    let io = io.with_local_jobs(jobs);
    install_registry_io(builder, Arc::new(io));
    tls
}

pub(in crate::runtime) fn install_scoped(
    builder: &mut DiceDataBuilder,
    scope: Arc<super::dice::source_service::SourceServiceScope>,
) {
    install_registry_io(
        builder,
        Arc::new(super::dice::source_service::ScopedRegistryIo::new(scope)),
    );
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    use super::*;

    fn local_io_for_test() -> HyperRegistryIo {
        let io = HyperRegistryIo::new();
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let io = io.with_local_jobs(Some(
            LocalRegistryJobs::new(
                &crate::runtime::native_source_access::new_reader_resources().unwrap(),
            )
            .unwrap(),
        ));
        io
    }

    async fn serve_once(
        response: &'static [u8],
    ) -> (RegistryFileUrl, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let request = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 4096];
            let length = stream.read(&mut request).await.unwrap();
            request.truncate(length);
            stream.write_all(response).await.unwrap();
            request
        });
        (
            RegistryFileUrl::new(format!("http://{address}/exact/path?query=yes")),
            request,
        )
    }

    #[tokio::test]
    async fn exact_http_adapter_distinguishes_success_not_found_and_other_statuses() {
        let io = HyperRegistryIo::new();
        #[cfg(feature = "native-probe-observer")]
        let before = super::super::probe_observer::source_admissions().registry_remote;

        let (url, request) = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nbody").await;
        assert_eq!(
            io.read_exact(&url).await.unwrap(),
            RegistryIoOutcome::Found(Arc::from(&b"body"[..]))
        );
        let request = String::from_utf8(request.await.unwrap()).unwrap();
        assert!(request.starts_with("GET /exact/path?query=yes HTTP/1.1\r\n"));

        let (url, _) = serve_once(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").await;
        assert_eq!(
            io.read_exact(&url).await.unwrap(),
            RegistryIoOutcome::NotFound
        );

        let (url, _) =
            serve_once(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n").await;
        let error = io.read_exact(&url).await.unwrap_err();
        assert!(error.message.contains("503 Service Unavailable"));

        let unavailable = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = unavailable.local_addr().unwrap();
        drop(unavailable);
        let error = io
            .read_exact(&RegistryFileUrl::new(format!(
                "http://{address}/connection-refused"
            )))
            .await
            .unwrap_err();
        assert!(error.message.contains("registry GET"));
        #[cfg(feature = "native-probe-observer")]
        assert!(super::super::probe_observer::source_admissions().registry_remote >= before + 4);
    }

    #[tokio::test]
    async fn exact_adapter_reads_local_file_success_not_found_and_error() {
        let io = local_io_for_test();
        #[cfg(feature = "native-probe-observer")]
        let before = super::super::probe_observer::source_admissions().registry_file;
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("MODULE.bazel");
        tokio::fs::write(&file, b"module(name = 'local')")
            .await
            .unwrap();

        let found = io
            .read_exact(&RegistryFileUrl::new(format!("file://{}", file.display())))
            .await
            .unwrap();
        assert_eq!(
            found,
            RegistryIoOutcome::Found(Arc::from(&b"module(name = 'local')"[..]))
        );
        #[cfg(feature = "native-probe-observer")]
        assert!(super::super::probe_observer::source_admissions().registry_file > before);

        let absent = directory.path().join("absent.MODULE.bazel");
        assert_eq!(
            io.read_exact(&RegistryFileUrl::new(format!(
                "file://{}",
                absent.display()
            )))
            .await
            .unwrap(),
            RegistryIoOutcome::NotFound
        );

        let error = io
            .read_exact(&RegistryFileUrl::new(format!(
                "file://{}",
                directory.path().display()
            )))
            .await
            .unwrap_err();
        assert!(error.message.contains("reading local registry file"));

        let malformed = io
            .read_exact(&RegistryFileUrl::new("file://relative-name"))
            .await
            .unwrap_err();
        assert_eq!(
            malformed.message.as_str(),
            "invalid local registry URL file://relative-name"
        );
    }

    #[tokio::test]
    async fn native_local_adapter_reads_supplied_path_and_preserves_url_diagnostics() {
        let io = local_io_for_test();
        let directory = tempfile::tempdir().unwrap();
        let selected = directory.path().join("selected.MODULE.bazel");
        tokio::fs::write(&selected, b"module(name = 'selected')")
            .await
            .unwrap();
        let decoy = RegistryFileUrl::new("file:///definitely-absent-native-path-decoy");

        assert_eq!(
            io.read_local_exact(&decoy, &selected).await.unwrap(),
            RegistryIoOutcome::Found(Arc::from(&b"module(name = 'selected')"[..]))
        );

        let absent = directory.path().join("absent.MODULE.bazel");
        assert_eq!(
            io.read_local_exact(&decoy, &absent).await.unwrap(),
            RegistryIoOutcome::NotFound
        );

        let error = io
            .read_local_exact(&decoy, directory.path())
            .await
            .unwrap_err();
        assert!(error.message.contains("reading local registry file"));
        assert!(error.message.contains(decoy.as_str()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn native_local_adapter_reads_non_utf8_path_without_reformatting() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        use std::os::unix::fs::symlink;

        let io = local_io_for_test();
        let directory = tempfile::tempdir().unwrap();
        let selected = directory
            .path()
            .join(OsString::from_vec(b"MODULE-\xff.bazel".to_vec()));
        tokio::fs::write(&selected, b"module(name = 'non_utf8')")
            .await
            .unwrap();
        let decoy = RegistryFileUrl::new("file:///definitely-absent-non-utf8-decoy");

        assert_eq!(
            io.read_local_exact(&decoy, &selected).await.unwrap(),
            RegistryIoOutcome::Found(Arc::from(&b"module(name = 'non_utf8')"[..]))
        );
        let linked = directory.path().join("linked");
        symlink(&selected, &linked).unwrap();
        assert_eq!(
            io.read_local_exact(&decoy, &linked).await.unwrap(),
            RegistryIoOutcome::Found(Arc::from(&b"module(name = 'non_utf8')"[..]))
        );
        std::fs::remove_file(selected).unwrap();
        assert_eq!(
            io.read_local_exact(&decoy, &linked).await.unwrap(),
            RegistryIoOutcome::NotFound
        );
    }
}
