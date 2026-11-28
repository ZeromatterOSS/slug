//! A lazy Registry connection epoch for the original native command.
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use async_trait::async_trait;
use bytes::Bytes;
use http_body_util::Empty;
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use slug_bzlmod_v2::RegistryFileUrl;
use slug_bzlmod_v2::RegistryIo;
use slug_bzlmod_v2::RegistryIoOutcome;
use slug_bzlmod_v2::RegistryTransportError;

use super::RegistryTls;
use super::epoch_jobs::RegistryEpochJobs;
use super::read_remote;
use super::registry_connector;
use super::registry_tls_error;
use crate::runtime::dice::source_service::ScopedRegistryResolver;
use crate::runtime::dice::source_service::SourceBufferReservation;
use crate::runtime::dice::source_service::SourceServiceError;
use crate::runtime::dice::source_service::SourceServiceScope;
use crate::runtime::dice::source_service::SourceTransportFailure;

type EpochClient = Client<HttpsConnector<HttpConnector<ScopedRegistryResolver>>, Empty<Bytes>>;

enum State {
    Dormant,
    Open {
        client: EpochClient,
        jobs: Arc<RegistryEpochJobs>,
    },
    Closed(Option<Arc<RegistryEpochJobs>>),
}

/// A fixed weak-capability shell. Strong users retain the charged pool control.
pub(in crate::runtime) struct RegistryPoolEpoch {
    pool: Box<Pool>,
}

struct Pool {
    scope: Arc<SourceServiceScope>,
    tls: RegistryTls,
    state: Mutex<State>,
    _control: SourceBufferReservation,
}

impl RegistryPoolEpoch {
    pub(in crate::runtime) fn new(
        scope: &Arc<SourceServiceScope>,
        tls: RegistryTls,
    ) -> Result<Arc<Self>, SourceServiceError> {
        let control = scope.reserve_buffer(std::mem::size_of::<Pool>())?;
        Ok(Arc::new(Self {
            pool: Box::new(Pool {
                scope: Arc::clone(scope),
                tls,
                state: Mutex::new(State::Dormant),
                _control: control,
            }),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.pool
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn jobs(&self) -> Result<Arc<RegistryEpochJobs>, RegistryTransportError> {
        self.pool.scope.check_network().map_err(scope_error)?;
        let mut state = self.state();
        match &*state {
            State::Open { jobs, .. } => return Ok(Arc::clone(jobs)),
            State::Closed(_) => return Err(scope_error(SourceServiceError::AcquisitionClosed)),
            State::Dormant => {}
        }
        let tls = self.pool.tls.as_ref().map_err(registry_tls_error)?;
        let jobs = RegistryEpochJobs::new(&self.pool.scope).map_err(scope_error)?;
        let resolver = ScopedRegistryResolver::new(Arc::clone(&self.pool.scope));
        let mut connector = HttpConnector::new_with_resolver(resolver);
        connector.enforce_http(false);
        let client = Client::builder(jobs.executor()).build(registry_connector(tls, connector));
        *state = State::Open {
            client,
            jobs: Arc::clone(&jobs),
        };
        Ok(jobs)
    }

    fn client(&self) -> Result<EpochClient, RegistryTransportError> {
        self.pool.scope.check_network().map_err(scope_error)?;
        match &*self.state() {
            State::Open { client, .. } => Ok(client.clone()),
            _ => Err(scope_error(SourceServiceError::AcquisitionClosed)),
        }
    }

    pub(in crate::runtime) fn close(&self) {
        let mut state = self.state();
        *state = match &*state {
            State::Dormant => State::Closed(None),
            State::Open { jobs, .. } => {
                jobs.close();
                State::Closed(Some(Arc::clone(jobs)))
            }
            State::Closed(_) => return,
        };
    }

    pub(in crate::runtime) fn is_closed(&self) -> bool {
        matches!(*self.state(), State::Closed(_))
    }

    pub(in crate::runtime) fn is_retired(&self) -> bool {
        matches!(*self.state(), State::Closed(None))
    }

    pub(in crate::runtime) async fn wait_retired(&self) {
        let jobs = match &*self.state() {
            State::Closed(jobs) => jobs.clone(),
            _ => panic!("retirement requires a closed Registry epoch"),
        };
        if let Some(jobs) = jobs {
            jobs.wait_retired().await;
            *self.state() = State::Closed(None);
        }
    }
}

fn scope_error(error: SourceServiceError) -> RegistryTransportError {
    SourceTransportFailure::scope(error).into_registry()
}

#[async_trait]
impl RegistryIo for RegistryPoolEpoch {
    async fn read_exact(
        &self,
        url: &RegistryFileUrl,
    ) -> Result<RegistryIoOutcome, RegistryTransportError> {
        let jobs = self.jobs()?;
        jobs.run(async {
            // Clone the pool only after registering the whole request. This
            // keeps it under the same closed-epoch retirement as Hyper tasks.
            let client = self.client()?;
            read_remote(url, |uri| client.get(uri)).await
        })
        .await
        .map_err(scope_error)?
    }
}
