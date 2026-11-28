use std::future::Future;
use std::future::poll_fn;
use std::pin::Pin;
use std::pin::pin;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::task::Poll;
use std::time::Duration;
use std::time::Instant;

use slug_bzlmod_v2::RegistryRefusalCause;
use slug_bzlmod_v2::RegistryRefusalDetail;
use slug_bzlmod_v2::RegistryRefusalScopeFailure;
use slug_bzlmod_v2::RegistryRefusalSite;
use slug_workspace_v2::NormalizedAbsolutePath;
use tokio::sync::oneshot;
use tokio::time::timeout;
use tower_service::Service;

use super::*;

const PARSER_BYTES: usize = 128 * 1024;
const WAIT: Duration = Duration::from_secs(4);

struct ReleaseResolver(Arc<(Mutex<bool>, Condvar)>);

impl Drop for ReleaseResolver {
    fn drop(&mut self) {
        let (released, ready) = self.0.as_ref();
        *released.lock().unwrap_or_else(|error| error.into_inner()) = true;
        ready.notify_all();
    }
}

async fn assert_pending(mut future: Pin<&mut impl Future>) {
    poll_fn(|context| {
        assert!(future.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
}

fn assert_cancelled<T>(result: Result<T, SourceTransportFailure>) {
    let Err(error) = result else {
        panic!("cancelled HTTPS request returned a response");
    };
    assert_eq!(
        error.cause(),
        RegistryRefusalCause {
            site: RegistryRefusalSite::Scope,
            detail: RegistryRefusalDetail::Scope(RegistryRefusalScopeFailure::Cancelled),
        }
    );
}

fn scope(work: Instant, cleanup: Instant) -> Arc<SourceServiceScope> {
    SourceServiceScope::new_for_test(
        NormalizedAbsolutePath::new("/source-service-dns-test").unwrap(),
        work,
        cleanup,
        SourceServiceLimits::default(),
    )
    .unwrap()
}

#[tokio::test]
async fn cancelled_scoped_https_keeps_resolver_and_parser_charge_until_cleanup() {
    #[cfg(feature = "native-probe-observer")]
    let before_http = crate::runtime::probe_observer::source_admissions().scoped_http;
    let work = Instant::now() + Duration::from_secs(27);
    let cleanup = work + Duration::from_secs(3);
    let scope = scope(work, cleanup);
    let before = scope.snapshot();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let release = ReleaseResolver(gate.clone());
    let calls = Arc::new(AtomicUsize::new(0));
    let resolver_calls = calls.clone();
    let (entered, reached) = oneshot::channel();
    let entered = Mutex::new(Some(entered));
    scope.set_dns_gate_for_test(
        "localhost",
        Arc::new(move || {
            resolver_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(entered) = entered.lock().unwrap().take() {
                let _ = entered.send(());
            }
            let (released, ready) = gate.as_ref();
            let (released, _) = ready
                .wait_timeout_while(released.lock().unwrap(), WAIT, |released| !*released)
                .unwrap();
            let was_released = *released;
            drop(released);
            assert!(was_released, "resolver gate was not released");
        }),
    );

    // Cancel before the held worker starts its OS lookup. There is no listener
    // and neither request reaches TCP, TLS, or HTTP.
    let url = url::Url::parse("https://localhost:9/").unwrap();
    let mut original = pin!(request_scoped_typed(
        &scope,
        &url,
        SourceHttpAdmission::Archive
    ));
    tokio::select! {
        entered = timeout(WAIT, reached) => {
            entered.expect("blocking resolver entered").expect("resolver gate sender");
        }
        _ = original.as_mut() => panic!("HTTPS request completed before DNS release"),
    }
    assert_eq!(scope.dns_state_for_test(), (1, false));
    assert_eq!(
        scope.snapshot().live_buffer_bytes,
        before.live_buffer_bytes + PARSER_BYTES
    );

    let mut draining =
        pin!(scope.during_cleanup(async {
            Ok(scope.close_dns_jobs().await.expect("first resolver drain"))
        }));
    assert_pending(draining.as_mut()).await;
    assert_eq!(scope.dns_state_for_test(), (1, true));
    let mut parked = pin!(request_scoped_typed(
        &scope,
        &url,
        SourceHttpAdmission::Archive
    ));
    assert_pending(parked.as_mut()).await;
    assert_eq!(scope.dns_state_for_test(), (1, true));

    scope.cancel();
    assert_cancelled(timeout(WAIT, original.as_mut()).await.unwrap());
    assert_cancelled(timeout(WAIT, parked.as_mut()).await.unwrap());
    assert_pending(draining.as_mut()).await;
    assert_eq!(scope.dns_state_for_test(), (1, true));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    #[cfg(feature = "native-probe-observer")]
    assert!(crate::runtime::probe_observer::source_admissions().scoped_http >= before_http + 2);
    assert_eq!(
        scope.snapshot().live_buffer_bytes,
        before.live_buffer_bytes + PARSER_BYTES
    );

    drop(release);
    let drained = timeout(WAIT, draining.as_mut())
        .await
        .expect("released resolver retires")
        .expect("retirement uses original cleanup deadline");
    assert_eq!(scope.dns_state_for_test(), (0, true));
    let after = scope.snapshot();
    assert_eq!(after.live_buffer_bytes, before.live_buffer_bytes);
    assert_eq!(after.transferred_bytes, before.transferred_bytes);
    assert_eq!(scope.first_error(), Some(SourceServiceError::Cancelled));
    assert_eq!(scope.work_deadline(), work);
    assert_eq!(scope.cleanup_deadline(), cleanup);
    drop(drained);
    assert_eq!(scope.dns_state_for_test(), (0, false));
}

#[tokio::test]
async fn scoped_dns_literal_needs_no_resolver_job_under_closed_admission() {
    let work = Instant::now() + Duration::from_secs(27);
    let scope = scope(work, work + Duration::from_secs(3));
    let drained = scope.close_dns_jobs().await.unwrap();
    let credit = scope.reserve_buffer(PARSER_BYTES).unwrap();
    let (addresses, credit) = timeout(WAIT, dns::lookup(&scope, "127.0.0.1", 9, credit))
        .await
        .unwrap()
        .unwrap()
        .adopt()
        .unwrap();
    assert_eq!(
        addresses.collect::<Vec<_>>(),
        ["127.0.0.1:9".parse::<std::net::SocketAddr>().unwrap()]
    );
    assert_eq!(scope.dns_state_for_test(), (0, true));
    assert_eq!(scope.snapshot().live_buffer_bytes, PARSER_BYTES);
    drop(credit);
    assert_eq!(scope.snapshot().live_buffer_bytes, 0);
    drop(drained);
    assert_eq!(scope.dns_state_for_test(), (0, false));
}

#[tokio::test]
async fn dropped_registry_resolver_keeps_running_worker_and_control_credit() {
    let work = Instant::now() + Duration::from_secs(27);
    let scope = scope(work, work + Duration::from_secs(3));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let release = ReleaseResolver(gate.clone());
    let (entered, reached) = oneshot::channel();
    let entered = Mutex::new(Some(entered));
    scope.set_dns_gate_for_test(
        "localhost",
        Arc::new(move || {
            if let Some(entered) = entered.lock().unwrap().take() {
                let _ = entered.send(());
            }
            let (released, ready) = gate.as_ref();
            let (released, _) = ready
                .wait_timeout_while(released.lock().unwrap(), WAIT, |released| !*released)
                .unwrap();
            assert!(*released, "resolver gate was not released");
        }),
    );
    let mut resolver = ScopedRegistryResolver::new(scope.clone());
    let lookup = resolver.call("localhost".parse().unwrap());
    timeout(WAIT, reached).await.unwrap().unwrap();
    let charged = scope.snapshot().live_buffer_bytes;
    assert!(charged > 0);
    assert_eq!(scope.dns_state_for_test(), (1, false));
    drop(lookup);

    let mut draining =
        pin!(scope.during_cleanup(async { Ok(scope.close_dns_jobs().await.unwrap()) }));
    assert_pending(draining.as_mut()).await;
    assert_eq!(scope.dns_state_for_test(), (1, true));
    assert_eq!(scope.snapshot().live_buffer_bytes, charged);
    let error = match resolver.call("localhost".parse().unwrap()).await {
        Err(error) => error,
        Ok(_) => panic!("closed registry resolver admitted a lookup"),
    };
    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(scope.snapshot().live_buffer_bytes, charged);
    assert_eq!(scope.snapshot().peak_buffer_bytes, charged);

    drop(release);
    let drained = timeout(WAIT, draining.as_mut()).await.unwrap().unwrap();
    assert_eq!(scope.dns_state_for_test(), (0, true));
    assert_eq!(scope.snapshot().live_buffer_bytes, 0);
    drop(drained);
}

#[tokio::test]
async fn registry_dns_reply_keeps_worker_credit_until_iterator_retires() {
    let work = Instant::now() + Duration::from_secs(27);
    let scope = scope(work, work + Duration::from_secs(3));
    let mut resolver = ScopedRegistryResolver::new(scope.clone());
    let mut addresses = timeout(WAIT, resolver.call("localhost".parse().unwrap()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(scope.dns_state_for_test(), (1, false));
    let charged = scope.snapshot().live_buffer_bytes;
    assert!(charged > 0);

    let mut draining = pin!(scope.close_dns_jobs());
    assert_pending(draining.as_mut()).await;
    let returned = addresses.by_ref().collect::<Vec<_>>();
    assert!(!returned.is_empty());
    assert!(returned.iter().all(|address| address.port() == 0));
    assert_pending(draining.as_mut()).await;
    assert_eq!(scope.snapshot().live_buffer_bytes, charged);
    drop(addresses);

    let drained = timeout(WAIT, draining.as_mut()).await.unwrap().unwrap();
    assert_eq!(scope.dns_state_for_test(), (0, true));
    assert_eq!(scope.snapshot().live_buffer_bytes, 0);
    drop(drained);
}
