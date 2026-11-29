//! Connection policy shared by the REAPI execution routes.

use tonic::transport::Channel;
use tonic::transport::Endpoint;
use tonic::transport::Error;

pub(crate) async fn connect(endpoint: &Endpoint) -> Result<Channel, Error> {
    #[cfg(target_os = "linux")]
    {
        endpoint
            .connect_with_connector(linux::Connector::new())
            .await
    }
    #[cfg(not(target_os = "linux"))]
    {
        endpoint.connect().await
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::future::Future;
    use std::io;
    use std::os::fd::AsRawFd;
    use std::pin::Pin;
    use std::task::Context;
    use std::task::Poll;

    use hyper_util::client::legacy::connect::HttpConnector;
    use hyper_util::rt::TokioIo;
    use tokio::io::AsyncRead;
    use tokio::io::AsyncWrite;
    use tokio::io::ReadBuf;
    use tokio::net::TcpStream;
    use tonic::codegen::Service;
    use tonic::codegen::http::Uri;

    pub(super) struct Connector(HttpConnector);

    impl Connector {
        pub(super) fn new() -> Self {
            let mut http = HttpConnector::new();
            http.enforce_http(false);
            http.set_nodelay(true);
            Self(http)
        }
    }

    impl Service<Uri> for Connector {
        type Response = TokioIo<AckStream>;
        type Error = <HttpConnector as Service<Uri>>::Error;
        type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

        fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            self.0.poll_ready(cx)
        }

        fn call(&mut self, uri: Uri) -> Self::Future {
            let dial = self.0.call(uri);
            Box::pin(async move {
                let stream = dial.await?.into_inner();
                Ok(TokioIo::new(AckStream {
                    stream,
                    consumed_since_pending: false,
                }))
            })
        }
    }

    pub(super) struct AckStream {
        stream: TcpStream,
        consumed_since_pending: bool,
    }

    impl AsyncRead for AckStream {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            let before = buf.filled().len();
            let result = Pin::new(&mut self.stream).poll_read(cx, buf);
            match &result {
                Poll::Ready(Ok(())) if buf.filled().len() > before => {
                    self.consumed_since_pending = true
                }
                // Once per drained receive burst. Bulk reads can make immediate
                // progress without asking the kernel for an ACK on every frame.
                Poll::Pending if self.consumed_since_pending => {
                    self.consumed_since_pending = false;
                    let one: libc::c_int = 1;
                    // SAFETY: the live TCP socket borrows the valid integer for this call.
                    // A refused optimization leaves the ordinary socket behavior in place.
                    let _ = unsafe {
                        libc::setsockopt(
                            self.stream.as_raw_fd(),
                            libc::IPPROTO_TCP,
                            libc::TCP_QUICKACK,
                            (&raw const one).cast(),
                            std::mem::size_of_val(&one) as libc::socklen_t,
                        )
                    };
                }
                _ => (),
            }
            result
        }
    }

    impl AsyncWrite for AckStream {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.stream).poll_write(cx, bytes)
        }

        fn poll_write_vectored(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            bytes: &[io::IoSlice<'_>],
        ) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.stream).poll_write_vectored(cx, bytes)
        }

        fn is_write_vectored(&self) -> bool {
            self.stream.is_write_vectored()
        }

        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.stream).poll_flush(cx)
        }

        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.stream).poll_shutdown(cx)
        }
    }
}
