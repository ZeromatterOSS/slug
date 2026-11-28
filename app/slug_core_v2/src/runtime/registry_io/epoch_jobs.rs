//! Own inline Registry requests and Hyper's detached work for one pool epoch.
use std::future::Future;
use std::mem::size_of;
use std::mem::size_of_val;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::RwLock;
use std::task::Context;
use std::task::Poll;
use std::time::Instant;

use hyper::rt::Executor;
use tokio::sync::Notify;
use tokio::sync::watch;

use crate::runtime::dice::source_service::SourceBufferReservation;
use crate::runtime::dice::source_service::SourceServiceError;
use crate::runtime::dice::source_service::SourceServiceScope;

#[derive(Default)]
struct State {
    closed: bool,
    admitted: usize,
}

pub(in crate::runtime) struct RegistryEpochJobs {
    scope: Arc<SourceServiceScope>,
    state: Mutex<State>,
    closed: watch::Sender<bool>,
    retired: Notify,
    _control: SourceBufferReservation,
}

impl RegistryEpochJobs {
    pub(in crate::runtime) fn new(
        scope: &Arc<SourceServiceScope>,
    ) -> Result<Arc<Self>, SourceServiceError> {
        let control = scope.reserve_buffer(epoch_control_bytes())?;
        Ok(Arc::new(Self {
            scope: Arc::clone(scope),
            state: Mutex::new(State::default()),
            closed: watch::channel(false).0,
            retired: Notify::new(),
            _control: control,
        }))
    }

    pub(in crate::runtime) fn executor(self: &Arc<Self>) -> RegistryEpochExecutor {
        RegistryEpochExecutor(Arc::clone(self))
    }

    /// Run a cold GET/body future under the same admission as detached tasks.
    pub(in crate::runtime) async fn run<F: Future>(
        self: &Arc<Self>,
        future: F,
    ) -> Result<F::Output, SourceServiceError> {
        self.admit_work(future, 0)?.await
    }

    /// Stop admission synchronously without cancelling the whole Source scope.
    pub(in crate::runtime) fn close(&self) {
        self.state().closed = true;
        self.closed.send_replace(true);
    }

    /// Join the closed epoch. Dropping a pending wait leaves it closed and
    /// retains every admission until the actual future and credit drop.
    pub(in crate::runtime) async fn wait_retired(&self) {
        loop {
            let retired = self.retired.notified();
            {
                let state = self.state();
                assert!(state.closed, "join requires a closed Registry epoch");
                if state.admitted == 0 {
                    return;
                }
            }
            retired.await;
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn check_open(&self) -> Result<(), SourceServiceError> {
        let closed = self.state().closed;
        self.scope.check()?;
        if closed {
            return Err(SourceServiceError::AcquisitionClosed);
        }
        Ok(())
    }

    fn admit(self: &Arc<Self>) -> Result<Permit, SourceServiceError> {
        self.scope.check()?;
        let mut state = self.state();
        if state.closed {
            drop(state);
            self.scope.check()?;
            return Err(SourceServiceError::AcquisitionClosed);
        }
        let Some(admitted) = state.admitted.checked_add(1) else {
            drop(state);
            return Err(self.scope.poison(SourceServiceError::Allocation));
        };
        state.admitted = admitted;
        Ok(Permit(Arc::clone(self)))
    }

    fn admit_work<F: Future>(
        self: &Arc<Self>,
        payload: F,
        task_control: usize,
    ) -> Result<
        impl Future<Output = Result<F::Output, SourceServiceError>> + use<F>,
        SourceServiceError,
    > {
        let permit = self.admit()?;
        let future = Arc::clone(self).drive(payload);
        // Reserve before boxing the cancellation wrapper or spawning its task.
        // Hyper/TLS state already supplied in the payload and response-body
        // allocations follow the Registry transport's existing policy.
        let credit = size_of_val(&future)
            .checked_add(size_of::<Work<()>>())
            .and_then(|bytes| bytes.checked_add(task_control))
            .ok_or_else(|| self.scope.poison(SourceServiceError::Allocation))
            .and_then(|bytes| self.scope.reserve_buffer(bytes));
        let credit = match credit {
            Ok(credit) => credit,
            Err(error) => {
                drop(future);
                return Err(error);
            }
        };
        Ok(Work {
            future: Box::pin(future),
            _credit: credit,
            _permit: permit,
        })
    }

    async fn drive<F: Future>(
        self: Arc<Self>,
        payload: F,
    ) -> Result<F::Output, SourceServiceError> {
        self.check_open()?;
        let mut closed = self.closed.subscribe();
        let remaining = self
            .scope
            .work_deadline()
            .saturating_duration_since(Instant::now());
        let outcome = self.scope.during(remaining, async move {
            // Scope errors remain sticky. Closing a pool epoch is local to
            // that epoch, so do not pass its refusal to Scope as an error.
            Ok(tokio::select! { biased;
                _ = closed.wait_for(|closed| *closed) => Err(SourceServiceError::AcquisitionClosed),
                output = payload => Ok(output),
            })
        }).await??;
        self.check_open()?;
        Ok(outcome)
    }
}

#[derive(Clone)]
pub(in crate::runtime) struct RegistryEpochExecutor(Arc<RegistryEpochJobs>);

impl<F> Executor<F> for RegistryEpochExecutor
where
    F: Future<Output = ()> + Send + 'static,
{
    fn execute(&self, future: F) {
        // Hyper's executor has no return channel. A quota refusal is already
        // recorded in Scope, and dropping the future closes Hyper's side.
        if let Ok(work) = self.0.admit_work(future, TASK_CONTROL_BYTES) {
            tokio::spawn(work);
        }
    }
}

struct Work<F> {
    // Rust drops fields in declaration order, including before the first poll.
    future: Pin<Box<F>>,
    _credit: SourceBufferReservation,
    _permit: Permit,
}

impl<F: Future> Future for Work<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.future.as_mut().poll(cx)
    }
}

struct Permit(Arc<RegistryEpochJobs>);

impl Drop for Permit {
    fn drop(&mut self) {
        let idle = {
            let mut state = self.0.state();
            state.admitted = state
                .admitted
                .checked_sub(1)
                .expect("Registry job underflow");
            state.admitted == 0
        };
        if idle {
            self.0.retired.notify_waiters();
        }
    }
}

// Conservative fixed allowance for Tokio 1.53.1's task header, trailer,
// scheduler, and alignment. The task's own Work and boxed payload are separate.
const TASK_CONTROL_BYTES: usize = 32 * size_of::<usize>();

fn epoch_control_bytes() -> usize {
    // The watch has the same fixed shared layout as the Source scope watch.
    size_of::<RegistryEpochJobs>()
        + 2 * size_of::<usize>()
        + 16 * size_of::<Notify>()
        + size_of::<RwLock<bool>>()
        + 16 * size_of::<usize>()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;
    use std::task::Waker;
    use std::time::Duration;

    use slug_workspace_v2::NormalizedAbsolutePath;

    use super::*;
    use crate::runtime::dice::source_service::SourceServiceLimits;
    use crate::runtime::native_source_access::new_reader_resources;
    use crate::runtime::repository_physical_root::RepositoryRootResources;

    const WAIT: Duration = Duration::from_secs(5);

    fn setup(
        limits: SourceServiceLimits,
    ) -> (Arc<SourceServiceScope>, Arc<RepositoryRootResources>) {
        let resources = new_reader_resources().unwrap();
        let work = Instant::now() + WAIT + WAIT;
        let scope = SourceServiceScope::new_command(
            NormalizedAbsolutePath::new("/registry-epoch").unwrap(),
            work,
            work + Duration::from_secs(1),
            limits,
            Arc::clone(&resources),
        )
        .unwrap();
        (scope, resources)
    }

    #[derive(Default)]
    struct Observed {
        polls: AtomicUsize,
        drops: AtomicUsize,
    }

    struct PendingRequest {
        jobs: Arc<RegistryEpochJobs>,
        observed: Arc<Observed>,
        has_credit: bool,
    }

    impl Future for PendingRequest {
        type Output = ();

        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
            self.observed.polls.fetch_add(1, Ordering::Relaxed);
            Poll::Pending
        }
    }

    impl Drop for PendingRequest {
        fn drop(&mut self) {
            assert_eq!(self.jobs.state().admitted, 1);
            assert_eq!(
                self.jobs.scope.snapshot().live_buffer_bytes > epoch_control_bytes(),
                self.has_credit,
            );
            self.observed.drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    #[tokio::test]
    async fn close_joins_a_never_polled_executor_future_and_its_credit() {
        let (scope, resources) = setup(SourceServiceLimits::default());
        let scope_bytes = resources.snapshot().retained_bytes;
        let jobs = RegistryEpochJobs::new(&scope).unwrap();
        let executor = jobs.executor();
        let observed = Arc::new(Observed::default());
        let request = || PendingRequest {
            jobs: Arc::clone(&jobs),
            observed: Arc::clone(&observed),
            has_credit: true,
        };
        let unpolled = jobs.admit_work(request(), TASK_CONTROL_BYTES).unwrap();
        assert_eq!(jobs.state().admitted, 1);
        drop(unpolled);
        assert_eq!(jobs.state().admitted, 0);
        assert_eq!(scope.snapshot().live_buffer_bytes, epoch_control_bytes());

        executor.execute(request());
        assert_eq!(jobs.state().admitted, 1);
        jobs.close();
        tokio::time::timeout(WAIT, jobs.wait_retired())
            .await
            .unwrap();
        assert_eq!(observed.polls.load(Ordering::Relaxed), 0);
        assert_eq!(observed.drops.load(Ordering::Relaxed), 2);
        assert_eq!(scope.snapshot().live_buffer_bytes, epoch_control_bytes());
        assert_eq!(scope.first_error(), None);
        drop(executor);
        drop(jobs);
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        assert_eq!(resources.snapshot().retained_bytes, scope_bytes);
    }

    #[tokio::test]
    async fn cancelled_join_keeps_epoch_closed_until_inline_future_retires() {
        let (scope, _) = setup(SourceServiceLimits::default());
        let jobs = RegistryEpochJobs::new(&scope).unwrap();
        let observed = Arc::new(Observed::default());
        let mut read = Box::pin(jobs.run(PendingRequest {
            jobs: Arc::clone(&jobs),
            observed: Arc::clone(&observed),
            has_credit: true,
        }));
        assert!(poll_once(read.as_mut()).is_pending());
        assert_eq!(observed.polls.load(Ordering::Relaxed), 1);
        jobs.close();

        let mut first = Box::pin(jobs.wait_retired());
        assert!(poll_once(first.as_mut()).is_pending());
        drop(first);
        assert_eq!(jobs.state().admitted, 1);
        assert_eq!(observed.drops.load(Ordering::Relaxed), 0);
        assert!(matches!(
            jobs.run(async { panic!("closed epoch polled a new request") })
                .await,
            Err(SourceServiceError::AcquisitionClosed)
        ));
        let mut second = Box::pin(jobs.wait_retired());
        assert!(poll_once(second.as_mut()).is_pending());
        assert_eq!(
            poll_once(read.as_mut()),
            Poll::Ready(Err(SourceServiceError::AcquisitionClosed))
        );
        tokio::time::timeout(WAIT, second).await.unwrap();
        assert_eq!(observed.drops.load(Ordering::Relaxed), 1);
        assert_eq!(scope.snapshot().live_buffer_bytes, epoch_control_bytes());
        assert_eq!(scope.first_error(), None);

        let next = RegistryEpochJobs::new(&scope).unwrap();
        assert_eq!(next.run(async { 7 }).await.unwrap(), 7);
    }

    #[tokio::test]
    async fn executor_credit_refusal_drops_payload_and_keeps_original_scope_error() {
        let (scope, _) = setup(SourceServiceLimits {
            live_buffer_bytes: epoch_control_bytes(),
            ..SourceServiceLimits::default()
        });
        let jobs = RegistryEpochJobs::new(&scope).unwrap();
        let observed = Arc::new(Observed::default());
        jobs.executor().execute(PendingRequest {
            jobs: Arc::clone(&jobs),
            observed: Arc::clone(&observed),
            has_credit: false,
        });
        assert_eq!(observed.polls.load(Ordering::Relaxed), 0);
        assert_eq!(observed.drops.load(Ordering::Relaxed), 1);
        assert_eq!(jobs.state().admitted, 0);
        assert_eq!(scope.first_error(), Some(SourceServiceError::BufferLimit));
        jobs.close();
        jobs.wait_retired().await;
        assert_eq!(
            jobs.run(async { 1 }).await,
            Err(SourceServiceError::BufferLimit)
        );
        assert_eq!(scope.snapshot().live_buffer_bytes, epoch_control_bytes());
    }
}
