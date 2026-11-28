//! Keep the exact scoped DNS worker and its reply accounted through retirement.
use std::io;
use std::net::Ipv4Addr;
use std::net::Ipv6Addr;
use std::net::SocketAddr;
use std::net::ToSocketAddrs;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use tokio::sync::Notify;

use super::SourceBufferReservation;
use super::SourceServiceScope;

#[path = "dns/registry.rs"]
mod registry;
pub(in crate::runtime) use registry::ScopedRegistryResolver;

#[derive(Default)]
struct State {
    admitted: usize,
    closed: bool,
}

#[derive(Default)]
pub(super) struct ScopedDnsJobs {
    state: Mutex<State>,
    reopened: Notify,
    idle: Notify,
    #[cfg(test)]
    gate: Mutex<Option<TestGate>>,
}

impl ScopedDnsJobs {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    async fn begin(scope: &Arc<SourceServiceScope>) -> ScopedDnsJob {
        let jobs = scope.dns_jobs();
        loop {
            // notify_waiters covers a notification after this future is
            // created, including before its first poll.
            let reopened = jobs.reopened.notified();
            if let Some(job) = Self::try_begin(scope) {
                return job;
            }
            reopened.await;
        }
    }

    fn try_begin(scope: &Arc<SourceServiceScope>) -> Option<ScopedDnsJob> {
        let mut state = scope.dns_jobs().state();
        if state.closed {
            return None;
        }
        state.admitted = state.admitted.checked_add(1).expect("bounded DNS jobs");
        Some(ScopedDnsJob(Arc::clone(scope)))
    }

    pub(super) async fn close(&self) -> io::Result<ScopedDnsDrain<'_>> {
        let drain = {
            let mut state = self.state();
            if state.closed {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "scoped DNS drain is already held",
                ));
            }
            state.closed = true;
            ScopedDnsDrain(self)
        };
        loop {
            let idle = self.idle.notified();
            if self.state().admitted == 0 {
                return Ok(drain);
            }
            idle.await;
        }
    }
}

pub(in crate::runtime) struct ScopedDnsDrain<'a>(&'a ScopedDnsJobs);
impl Drop for ScopedDnsDrain<'_> {
    fn drop(&mut self) {
        self.0.state().closed = false;
        self.0.reopened.notify_waiters();
    }
}

struct ScopedDnsJob(Arc<SourceServiceScope>);
impl Drop for ScopedDnsJob {
    fn drop(&mut self) {
        let jobs = self.0.dns_jobs();
        let idle = {
            let mut state = jobs.state();
            state.admitted = state
                .admitted
                .checked_sub(1)
                .expect("scoped DNS job underflow");
            state.admitted == 0
        };
        if idle {
            jobs.idle.notify_waiters();
        }
    }
}

enum DnsAddresses {
    Literal(std::iter::Once<SocketAddr>),
    Lookup(std::vec::IntoIter<SocketAddr>),
}
impl Iterator for DnsAddresses {
    type Item = SocketAddr;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Literal(address) => address.next(),
            Self::Lookup(addresses) => addresses.next(),
        }
    }
}

pub(super) struct DnsReply {
    addresses: io::Result<DnsAddresses>,
    credit: SourceBufferReservation,
    // Retire only after any unadopted result and its parser credit drop.
    _job: Option<ScopedDnsJob>,
}
impl DnsReply {
    pub(super) fn adopt(
        self,
    ) -> io::Result<(impl Iterator<Item = SocketAddr>, SourceBufferReservation)> {
        Ok((self.addresses?, self.credit))
    }
}

struct DnsWorker<H> {
    host: H,
    port: u16,
    credit: SourceBufferReservation,
    // LAST also if the queued closure is discarded before it runs.
    job: ScopedDnsJob,
}
impl<H> DnsWorker<H> {
    fn resolve(self, host: fn(&H) -> &str) -> DnsReply {
        let name = host(&self.host);
        #[cfg(test)]
        self.job.0.dns_jobs().run_gate_for_test(name);
        DnsReply {
            addresses: (name, self.port)
                .to_socket_addrs()
                .map(DnsAddresses::Lookup),
            credit: self.credit,
            _job: Some(self.job),
        }
    }
}

pub(super) async fn lookup(
    scope: &Arc<SourceServiceScope>,
    host: &str,
    port: u16,
    credit: SourceBufferReservation,
) -> io::Result<DnsReply> {
    // Match Tokio 1.53.1's (&str, u16) adapter, including its precedence and
    // plain IPv6 spelling. Pass the untouched host to the native tuple lookup.
    let address = if let Ok(ip) = host.parse::<Ipv4Addr>() {
        Some(SocketAddr::from((ip, port)))
    } else {
        host.parse::<Ipv6Addr>()
            .ok()
            .map(|ip| SocketAddr::from((ip, port)))
    };
    if let Some(address) = address {
        return Ok(DnsReply {
            addresses: Ok(DnsAddresses::Literal(std::iter::once(address))),
            credit,
            _job: None,
        });
    }

    let job = ScopedDnsJobs::begin(scope).await;
    let worker = DnsWorker {
        host: host.to_owned(),
        port,
        credit,
        job,
    };
    // Tokio lookup_host converts the same JoinError to io::Error.
    Ok(tokio::task::spawn_blocking(move || worker.resolve(String::as_str)).await?)
}

#[cfg(test)]
struct TestGate {
    host: String,
    before_lookup: Arc<dyn Fn() + Send + Sync>,
}

#[cfg(test)]
impl ScopedDnsJobs {
    pub(super) fn set_gate_for_test(&self, host: &str, gate: Arc<dyn Fn() + Send + Sync>) {
        *self.gate.lock().unwrap() = Some(TestGate {
            host: host.to_owned(),
            before_lookup: gate,
        });
    }

    pub(super) fn state_for_test(&self) -> (usize, bool) {
        let state = self.state();
        (state.admitted, state.closed)
    }

    fn run_gate_for_test(&self, host: &str) {
        let gate = self
            .gate
            .lock()
            .unwrap()
            .as_ref()
            .filter(|gate| gate.host == host)
            .map(|gate| gate.before_lookup.clone());
        if let Some(gate) = gate {
            gate();
        }
    }
}
