//! Native Registry uses Hyper's address and port policy with scoped GAI custody.
use std::fmt;
use std::future::Future;
use std::io;
use std::mem::size_of;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Context;
use std::task::Poll;
use std::task::ready;

use hyper_util::client::legacy::connect::dns::Name;
use tokio::task::JoinHandle;
use tower_service::Service;

use super::super::SourceBufferReservation;
use super::super::SourceBufferSite;
use super::super::SourceServiceScope;
use super::DnsAddresses;
use super::DnsReply;
use super::DnsWorker;
use super::ScopedDnsJob;
use super::ScopedDnsJobs;

#[derive(Clone)]
pub(in crate::runtime) struct ScopedRegistryResolver(Arc<SourceServiceScope>);

impl ScopedRegistryResolver {
    pub(in crate::runtime) fn new(scope: Arc<SourceServiceScope>) -> Self {
        Self(scope)
    }

    fn dispatch(&self, name: Name) -> io::Result<JoinHandle<DnsReply>> {
        self.0.check_network().map_err(io::Error::other)?;
        let job = ScopedDnsJobs::try_begin(&self.0).ok_or_else(|| {
            io::Error::new(io::ErrorKind::WouldBlock, "scoped DNS admission is closed")
        })?;
        // Retain the connector's existing boxed hostname and the worker/reply
        // controls. The allowance covers Tokio's pinned task header, trailer,
        // scheduler, queues and join state. GAI's OS result list, std's address
        // Vec and Hyper's adopted connect-address Vec retain their native policy.
        let control = size_of::<DnsWorker<Name>>()
            + size_of::<DnsReply>()
            + size_of::<ScopedRegistryLookup>()
            + size_of::<ScopedRegistryAddresses>()
            + 32 * size_of::<usize>();
        let credit = self
            .0
            .reserve_buffer_at(
                control + name.as_str().len(),
                SourceBufferSite::RegistryAddress,
            )
            .map_err(io::Error::other)?;
        let worker = DnsWorker {
            host: name,
            // GaiResolver returns native addresses with port zero. Hyper sets
            // the default or explicitly requested port after adopting them.
            port: 0,
            credit,
            job,
        };
        self.0.check_network().map_err(io::Error::other)?;
        Ok(tokio::task::spawn_blocking(move || {
            worker.resolve(Name::as_str)
        }))
    }
}

impl fmt::Debug for ScopedRegistryResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopedRegistryResolver")
            .finish_non_exhaustive()
    }
}

impl Service<Name> for ScopedRegistryResolver {
    type Response = ScopedRegistryAddresses;
    type Error = io::Error;
    type Future = ScopedRegistryLookup;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, name: Name) -> Self::Future {
        ScopedRegistryLookup {
            scope: Arc::clone(&self.0),
            worker: self.dispatch(name).map_err(Some),
        }
    }
}

pub(in crate::runtime) struct ScopedRegistryLookup {
    scope: Arc<SourceServiceScope>,
    worker: Result<JoinHandle<DnsReply>, Option<io::Error>>,
}

impl Future for ScopedRegistryLookup {
    type Output = io::Result<ScopedRegistryAddresses>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        // The enclosing command/pool controls pending waits with its original
        // deadline. These checks also fence a racing worker response.
        self.scope.check_network().map_err(io::Error::other)?;
        let result = match &mut self.worker {
            Ok(worker) => ready!(Pin::new(worker).poll(context)),
            Err(error) => return Poll::Ready(Err(error.take().expect("polled completed lookup"))),
        };
        self.scope.check_network().map_err(io::Error::other)?;
        let reply = match result {
            Ok(reply) => reply,
            Err(error) if error.is_cancelled() => {
                return Poll::Ready(Err(io::Error::new(io::ErrorKind::Interrupted, error)));
            }
            Err(error) => panic!("gai background task failed: {error:?}"),
        };
        Poll::Ready(Ok(ScopedRegistryAddresses {
            addresses: reply.addresses?,
            _credit: reply.credit,
            _job: reply._job,
        }))
    }
}

impl Drop for ScopedRegistryLookup {
    fn drop(&mut self) {
        if let Ok(worker) = &self.worker {
            // Like GaiFuture, cancel work which is still queued. The running
            // worker and any unclaimed reply keep their own retirement guard.
            worker.abort();
        }
    }
}

pub(in crate::runtime) struct ScopedRegistryAddresses {
    addresses: DnsAddresses,
    _credit: SourceBufferReservation,
    _job: Option<ScopedDnsJob>,
}

impl Iterator for ScopedRegistryAddresses {
    type Item = SocketAddr;

    fn next(&mut self) -> Option<Self::Item> {
        self.addresses.next()
    }
}
