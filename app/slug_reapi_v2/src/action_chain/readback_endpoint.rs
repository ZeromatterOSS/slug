//! Single-request ByteStream relay for observing client readback retirement.
use std::convert::Infallible;
use std::net::Ipv4Addr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc;
use std::task::Context;
use std::task::Poll;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tonic::Request;
use tonic::Response;
use tonic::Status;
use tonic::body::BoxBody;
use tonic::codec::ProstCodec;
use tonic::codegen::BoxFuture;
use tonic::codegen::Service;
use tonic::codegen::http;
use tonic::codegen::tokio_stream::Stream;
use tonic::codegen::tokio_stream::wrappers::TcpListenerStream;
use tonic::server::Grpc;
use tonic::server::NamedService;
use tonic::server::ServerStreamingService;
use tonic::transport::Channel;
use tonic::transport::Endpoint;
use tonic::transport::Server;

use crate::ReapiDigest;
use crate::executor::tonic_endpoint;
use crate::proto::google::bytestream::ReadRequest;
use crate::proto::google::bytestream::ReadResponse;
use crate::proto::google::bytestream::byte_stream_client::ByteStreamClient;

const WAIT: Duration = Duration::from_secs(5);
const MAX_RESOURCE_BYTES: usize = 1024;
const MAX_BLOB_BYTES: usize = 16 * 1024;
const READ_ROUTE: &str = "/google.bytestream.ByteStream/Read";

pub(super) fn companion() -> (ReapiDigest, [u8; 1]) {
    (0..=u8::MAX)
        .map(|byte| (ReapiDigest::of_bytes(&[byte]), [byte]))
        .min_by(|a, b| a.0.cmp(&b.0))
        .unwrap()
}

pub(super) fn verifier_live() -> bool {
    std::fs::read_dir("/proc/self/task")
        .unwrap()
        .filter_map(Result::ok)
        .any(|task| {
            std::fs::read(task.path().join("comm")).is_ok_and(|name| name == b"slug-cas-read\n")
        })
}

pub(super) struct ReadbackReceipt {
    pub(super) resource_name: String,
    pub(super) bytes: usize,
    pub(super) eof: bool,
    pub(super) dropped: Instant,
}

pub(super) struct ReadbackEndpoint {
    channel: Channel,
    receipts: Mutex<mpsc::Receiver<ReadbackReceipt>>,
    _worker: Worker,
}

impl ReadbackEndpoint {
    pub(super) fn start(backend: &str, hold_eof: bool) -> Self {
        let backend = tonic_endpoint(backend).expect("valid supervised NativeLink endpoint");
        let backend_uri: http::Uri = backend.parse().expect("valid NativeLink URI");
        assert!(
            backend_uri.scheme_str() == Some("http")
                && backend_uri.host() == Some("127.0.0.1")
                && backend_uri.port_u16().is_some(),
            "readback test requires a plaintext loopback NativeLink endpoint",
        );
        let (send_channel, receive_channel) = mpsc::sync_channel(1);
        let (send_receipt, receipts) = mpsc::sync_channel(1);
        let (stop, mut stopped) = oneshot::channel::<()>();
        let thread = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("readback relay runtime");
            runtime.block_on(async {
                let startup_deadline = tokio::time::Instant::now() + WAIT;
                let upstream = Endpoint::from_shared(backend).expect("valid NativeLink endpoint");
                let backend = tokio::select! {
                    _ = &mut stopped => return,
                    result = tokio::time::timeout_at(startup_deadline, upstream.connect()) => {
                        result.expect("NativeLink connect deadline").expect("connect to NativeLink")
                    }
                };
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                    .await
                    .expect("bind readback relay on loopback");
                let address = listener.local_addr().expect("readback relay address");
                let server = Server::builder()
                    .add_service(ReadService {
                        backend,
                        hold_eof,
                        receipt: Arc::new(Mutex::new(Some(send_receipt))),
                    })
                    .serve_with_incoming(TcpListenerStream::new(listener));
                let client = async {
                    let channel = tokio::time::timeout_at(
                        startup_deadline,
                        Endpoint::from_shared(format!("http://{address}"))
                            .expect("valid relay endpoint")
                            .connect(),
                    )
                    .await
                    .expect("readback relay connect deadline")
                    .expect("connect to readback relay");
                    // Both the Tonic channel worker and the response server
                    // keep polling after the Core runtime stops its block_on.
                    if send_channel.send(channel).is_ok() {
                        let _ = stopped.await;
                    }
                };
                tokio::select! {
                    result = server => result.expect("readback relay server"),
                    () = client => {}
                }
                // Drop the independent runtime, including connection tasks.
                // Graceful server shutdown would wait on an unreleased stream.
            });
        });
        let worker = Worker {
            stop: Some(stop),
            thread: Some(thread),
        };
        let channel = receive_channel
            .recv_timeout(WAIT)
            .expect("readback relay and its eager client are ready");
        Self {
            channel,
            receipts: Mutex::new(receipts),
            _worker: worker,
        }
    }

    pub(super) fn channel(&self) -> Channel {
        self.channel.clone()
    }

    /// A receipt is produced only by dropping the actual response stream.
    pub(super) fn receipt(&self) -> ReadbackReceipt {
        self.receipts
            .lock()
            .unwrap()
            .recv_timeout(WAIT)
            .expect("actual ByteStream response stream retired")
    }
}

struct Worker {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone)]
struct ReadService {
    backend: Channel,
    hold_eof: bool,
    receipt: Arc<Mutex<Option<mpsc::SyncSender<ReadbackReceipt>>>>,
}

impl NamedService for ReadService {
    const NAME: &'static str = "google.bytestream.ByteStream";
}

impl Service<http::Request<BoxBody>> for ReadService {
    type Response = http::Response<BoxBody>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<BoxBody>) -> Self::Future {
        let service = self.clone();
        Box::pin(async move {
            if request.uri().path() != READ_ROUTE {
                return Ok(
                    Status::unimplemented("readback relay accepts only ByteStream.Read")
                        .into_http(),
                );
            }
            let mut grpc = Grpc::new(ProstCodec::<ReadResponse, ReadRequest>::default())
                .max_decoding_message_size(MAX_RESOURCE_BYTES + 128)
                .max_encoding_message_size(MAX_BLOB_BYTES + 128);
            Ok(grpc.server_streaming(service, request).await)
        })
    }
}

impl ServerStreamingService<ReadRequest> for ReadService {
    type Response = ReadResponse;
    type ResponseStream = RelayStream;
    type Future = BoxFuture<Response<RelayStream>, Status>;

    fn call(&mut self, request: Request<ReadRequest>) -> Self::Future {
        let request = request.into_inner();
        let service = self.clone();
        Box::pin(async move {
            if request.read_offset != 0 || request.read_limit != 0 {
                return Err(Status::invalid_argument(
                    "readback relay requires a full blob read",
                ));
            }
            let digest = resource_digest(&request.resource_name)?;
            let (companion_digest, companion_body) = companion();
            if digest == companion_digest {
                return Ok(Response::new(RelayStream {
                    resource_name: request.resource_name,
                    payload: Some(ReadResponse {
                        data: companion_body.to_vec().into(),
                    }),
                    empty_frames: 0,
                    bytes: 0,
                    eof: false,
                    hold_eof: false,
                    receipt: None,
                }));
            }
            let receipt = service
                .receipt
                .lock()
                .unwrap()
                .take()
                .ok_or_else(|| Status::failed_precondition("readback relay already used"))?;
            let resource_name = request.resource_name.clone();
            let data = tokio::time::timeout(WAIT, read_exact(service.backend, request, &digest))
                .await
                .map_err(|_| Status::deadline_exceeded("supervised NativeLink read deadline"))??;
            Ok(Response::new(RelayStream {
                resource_name,
                payload: Some(ReadResponse { data: data.into() }),
                empty_frames: 2,
                bytes: 0,
                eof: false,
                hold_eof: service.hold_eof,
                receipt: Some(receipt),
            }))
        })
    }
}

fn resource_digest(resource: &str) -> Result<ReapiDigest, Status> {
    if resource.len() > MAX_RESOURCE_BYTES {
        return Err(Status::invalid_argument("oversized readback resource name"));
    }
    let digest = resource
        .rsplit_once("/blobs/")
        .map(|(_, digest)| digest)
        .or_else(|| resource.strip_prefix("blobs/"))
        .ok_or_else(|| Status::invalid_argument("readback resource lacks a blob digest"))?;
    let digest = ReapiDigest::parse(digest)
        .map_err(|_| Status::invalid_argument("invalid readback resource digest"))?;
    if digest.size_bytes() == 0 || digest.size_bytes() > MAX_BLOB_BYTES as u64 {
        return Err(Status::invalid_argument(
            "readback blob is outside the tiny fixture bound",
        ));
    }
    Ok(digest)
}

async fn read_exact(
    backend: Channel,
    request: ReadRequest,
    digest: &ReapiDigest,
) -> Result<Vec<u8>, Status> {
    let mut backend =
        ByteStreamClient::new(backend).max_decoding_message_size(MAX_BLOB_BYTES + 128);
    let mut upstream = backend.read(request).await?.into_inner();
    let expected = digest.size_bytes() as usize;
    let mut bytes = Vec::with_capacity(expected);
    while let Some(response) = upstream.message().await? {
        if response.data.len() > expected - bytes.len() {
            return Err(Status::data_loss(
                "NativeLink exceeded the exact readback size",
            ));
        }
        bytes.extend_from_slice(&response.data);
    }
    digest
        .verify_bytes(&bytes)
        .map_err(|_| Status::data_loss("NativeLink readback digest mismatch"))?;
    Ok(bytes)
}

struct RelayStream {
    resource_name: String,
    payload: Option<ReadResponse>,
    empty_frames: u8,
    bytes: usize,
    eof: bool,
    hold_eof: bool,
    receipt: Option<mpsc::SyncSender<ReadbackReceipt>>,
}

impl Stream for RelayStream {
    type Item = Result<ReadResponse, Status>;

    fn poll_next(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.empty_frames != 0 {
            self.empty_frames -= 1;
            return Poll::Ready(Some(Ok(ReadResponse::default())));
        }
        if let Some(payload) = self.payload.take() {
            self.bytes = payload.data.len();
            return Poll::Ready(Some(Ok(payload)));
        }
        if self.hold_eof {
            // This response cannot complete until the client drops the read.
            return Poll::Pending;
        }
        self.eof = true;
        Poll::Ready(None)
    }
}

impl Drop for RelayStream {
    fn drop(&mut self) {
        if let Some(receipt) = self.receipt.take() {
            let _ = receipt.try_send(ReadbackReceipt {
                resource_name: std::mem::take(&mut self.resource_name),
                bytes: self.bytes,
                eof: self.eof,
                dropped: Instant::now(),
            });
        }
    }
}
