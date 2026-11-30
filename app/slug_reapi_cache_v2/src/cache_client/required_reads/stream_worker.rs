//! One prepaid verifier for a paired required-closure stream.
use std::io;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc::SyncSender;
use std::sync::mpsc::sync_channel;
use std::thread::JoinHandle;
use std::thread::{self};

use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::CacheClient;
use super::CacheError;
use super::ReapiDigest;

const STACK_BYTES: usize = 256 * 1024;
pub(super) const WORKER_BYTES: usize = STACK_BYTES + 4096;

struct Assignment {
    digest: ReapiDigest,
    cancelled: Arc<AtomicBool>,
    reply: oneshot::Sender<Result<(), CacheError>>,
}

struct Pending {
    cancelled: Arc<AtomicBool>,
    reply: oneshot::Receiver<Result<(), CacheError>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

pub(super) struct StreamWorker {
    send: Option<SyncSender<Assignment>>,
    exit: Option<oneshot::Sender<()>>,
    stopped: Arc<AtomicBool>,
    occupied: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StreamWorker {
    pub(super) fn start(
        cache: Arc<CacheClient>,
        check_active: impl Fn() -> io::Result<()> + Send + 'static,
    ) -> Option<Self> {
        let runtime = Handle::try_current().ok()?;
        let stopped = Arc::new(AtomicBool::new(false));
        let occupied = Arc::new(AtomicBool::new(false));
        let thread_stopped = stopped.clone();
        let thread_occupied = occupied.clone();
        let (send, input) = sync_channel::<Assignment>(1);
        let (exit, mut exit_rx) = oneshot::channel();
        let thread = thread::Builder::new()
            .stack_size(STACK_BYTES)
            .name("slug-cas-read".into())
            .spawn(move || {
                while let Ok(Assignment {
                    digest,
                    cancelled,
                    mut reply,
                }) = input.recv()
                {
                    if thread_stopped.load(Ordering::Acquire) {
                        break;
                    }
                    let result = runtime.block_on(async {
                        let check = || {
                            if thread_stopped.load(Ordering::Acquire)
                                || cancelled.load(Ordering::Acquire)
                            {
                                return Err(CacheError::Source("verified stream cancelled".into()));
                            }
                            super::active(&mut || check_active())
                        };
                        let read =
                            cache.read_blob_verified_on_route(&digest, false, check, |_| Ok(()));
                        tokio::select! {
                            biased;
                            _ = &mut exit_rx => ControlFlow::Break(()),
                            _ = reply.closed() => ControlFlow::Continue(None),
                            result = read => ControlFlow::Continue(Some(result)),
                        }
                    });
                    let ControlFlow::Continue(result) = result else {
                        break;
                    };
                    if let Some(result) = result {
                        let _ = reply.send(result);
                    }
                    thread_occupied.store(false, Ordering::Release);
                }
            })
            .ok()?;
        Some(Self {
            send: Some(send),
            exit: Some(exit),
            stopped,
            occupied,
            thread: Some(thread),
        })
    }

    pub(super) async fn read_or_inline(
        &self,
        cache: &CacheClient,
        digest: &ReapiDigest,
        check: impl FnMut() -> Result<(), CacheError>,
    ) -> Result<(), CacheError> {
        if self.occupied.swap(true, Ordering::AcqRel) {
            return cache
                .read_blob_verified_on_route(digest, false, check, |_| Ok(()))
                .await;
        }
        let (reply, result) = oneshot::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut pending = Pending {
            reply: result,
            cancelled: cancelled.clone(),
        };
        if self
            .send
            .as_ref()
            .unwrap()
            .try_send(Assignment {
                digest: digest.clone(),
                cancelled,
                reply,
            })
            .is_err()
        {
            self.occupied.store(false, Ordering::Release);
            return Err(CacheError::Protocol("scoped verifier stopped".into()));
        }
        (&mut pending.reply)
            .await
            .map_err(|_| CacheError::Protocol("scoped read retired".into()))?
    }
}

impl Drop for StreamWorker {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        drop(self.exit.take());
        drop(self.send.take());
        // A panicking assignment closes its result channel. Drop still joins
        // the thread without introducing a second panic during unwinding.
        let _ = self.thread.take().unwrap().join();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use tokio::net::TcpListener;
    use tonic::transport::Endpoint;

    use super::*;
    use crate::TransferPolicy;

    #[tokio::test(flavor = "current_thread")]
    async fn dispatched_read_joins_without_polling_the_only_io_driver() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let channel = Endpoint::from_shared(format!("http://{}", listener.local_addr().unwrap()))
            .unwrap()
            .connect_lazy();
        let cache =
            Arc::new(CacheClient::new(channel, String::new(), TransferPolicy::default()).unwrap());
        let worker = StreamWorker::start(cache.clone(), || Ok(())).unwrap();
        let digest = ReapiDigest::of_bytes(b"queued");
        let mut read = Box::pin(worker.read_or_inline(&cache, &digest, || Ok(())));
        let stalled_peer = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::select! {
                result = &mut read => panic!("read finished without a server response: {result:?}"),
                accepted = listener.accept() => accepted.unwrap().0,
            }
        })
        .await
        .unwrap();
        assert!(worker.occupied.load(Ordering::Acquire));

        // Joining pauses this driver while the accepted connection is live.
        let start = Instant::now();
        drop(read);
        drop(worker);
        assert!(start.elapsed() < Duration::from_secs(1));
        drop(stalled_peer);
    }
}
