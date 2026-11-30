//! Ordinary owned-reader/kernel tests. Actual physical A/B registry integration
//! is a separate native gate; these tests do not mint a fake physical lease.
#![cfg(target_os = "linux")]
use std::future::Future;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::Write;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::task::Context;
use std::task::Poll;
use std::task::Waker;
use std::time::Duration;
use std::time::Instant;

use sha2::Digest;
use sha2::Sha256;
use slug_workspace_v2::FileContentDigest;
use slug_workspace_v2::NormalizedAbsolutePath;

use super::*;
use crate::runtime::dice::source_service::SourceServiceLimits;

fn digest(bytes: &[u8]) -> FileContentDigest {
    FileContentDigest::new(Sha256::digest(bytes).into(), bytes.len() as u64).unwrap()
}
fn scope(duration: Duration) -> Arc<SourceServiceScope> {
    let deadline = Instant::now() + duration;
    SourceServiceScope::new_for_test(
        NormalizedAbsolutePath::new("/native-reader-test").unwrap(),
        deadline,
        deadline + Duration::from_secs(1),
        SourceServiceLimits::default(),
    )
    .unwrap()
}
#[test]
fn shared_reader_fd_admission_and_seek_release_exact_credits() {
    let bank = NativeReaderResources::new(
        crate::runtime::repository_physical_root::RepositoryRootResourceLimits::new(
            1024 * 1024,
            1,
            1,
        )
        .unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(b"abc\0\xff").unwrap();
    let mut reader = reader::host_for_test(
        file.path(),
        digest(b"abc\0\xff"),
        None,
        bank.clone(),
        None,
        None,
    )
    .unwrap();
    assert_eq!(bank.snapshot().native_fds, 1);
    assert!(
        reader::host_for_test(
            file.path(),
            digest(b"abc\0\xff"),
            None,
            bank.clone(),
            None,
            None
        )
        .is_err()
    );
    assert_eq!(bank.snapshot().native_fds, 1);
    reader.seek(SeekFrom::Start(3)).unwrap();
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"\0\xff");
    drop(reader);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}
#[tokio::test]
async fn async_reader_streams_beyond_filebytes_cap_without_refreshing_budgets() {
    let bank = new_reader_resources().unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let body = vec![0xff; 2 * 1024 * 1024 + 3];
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&body).unwrap();
    let reader =
        reader::host_for_test(file.path(), digest(&body), None, bank.clone(), None, None).unwrap();
    let mut reader = reader.into_async();
    let mut copied = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut reader, &mut copied)
        .await
        .unwrap();
    assert_eq!(copied, body);
    drop(reader);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}
#[tokio::test]
async fn dropping_async_adapter_keeps_entire_blocking_job_and_credits_alive() {
    let bank = new_reader_resources().unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(b"actual bytes").unwrap();
    let gate = reader::ReadGate::new();
    let reader = reader::host_for_test(
        file.path(),
        digest(b"actual bytes"),
        None,
        bank.clone(),
        Some(gate.clone()),
        None,
    )
    .unwrap();
    let task = tokio::spawn(async move {
        let mut reader = reader.into_async();
        let mut out = [0u8; 4];
        tokio::io::AsyncReadExt::read_exact(&mut reader, &mut out).await
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while !gate.entered.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(bank.snapshot().native_fds, 1);
    assert!(bank.snapshot().retained_bytes >= baseline + 64 * 1024);
    gate.release();
    tokio::time::timeout(Duration::from_secs(2), async {
        while {
            let now = bank.snapshot();
            now.native_fds != 0 || now.retained_bytes != baseline
        } {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

fn tracked_access(
    bank: &Arc<NativeReaderResources>,
    active: Arc<SourceServiceScope>,
) -> (NativeSourceAccess, Arc<ReadActivity>) {
    let access = NativeSourceAccess::new(
        &[],
        SelectedRepositoryRoots::default(),
        Some(active),
        bank.clone(),
    )
    .unwrap();
    let before = bank.snapshot();
    let activity = ReadActivity::new(bank).unwrap();
    let after = bank.snapshot();
    assert!(after.retained_bytes > before.retained_bytes);
    assert_eq!(after.native_fds, before.native_fds);
    (access, activity)
}

fn poll_pending<F: Future>(future: Pin<&mut F>) {
    let mut context = Context::from_waker(Waker::noop());
    assert!(future.poll(&mut context).is_pending());
}

async fn wait_until_entered(gate: &reader::ReadGate) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while !gate.entered.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
}

struct ReleaseGate(Arc<reader::ReadGate>);

impl Drop for ReleaseGate {
    fn drop(&mut self) {
        self.0.release();
    }
}

async fn read_one(mut reader: NativeAsyncSourceReader) -> io::Result<()> {
    tokio::io::AsyncReadExt::read_exact(&mut reader, &mut [0; 1])
        .await
        .map(|_| ())
}

#[test]
fn source_reader_drain_refuses_queued_running_and_buffered_read_owners() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let bank = new_reader_resources().unwrap();
        let bank_baseline = bank.snapshot().retained_bytes;
        let active = scope(Duration::from_secs(10));
        let (access, activity) = tracked_access(&bank, active.clone());
        let baseline = bank.snapshot().retained_bytes;
        assert!(baseline > bank_baseline);
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(b"actual bytes").unwrap();
        let open = |gate: Option<Arc<reader::ReadGate>>| {
            let permit = activity.begin().unwrap();
            reader::host_for_test(
                file.path(),
                digest(b"actual bytes"),
                Some(active.clone()),
                bank.clone(),
                gate,
                Some(permit),
            )
            .unwrap()
            .into_async()
        };
        let running_gate = ReleaseGate(reader::ReadGate::new());
        let queued_gate = ReleaseGate(reader::ReadGate::new());
        let mut running = Box::pin(read_one(open(Some(running_gate.0.clone()))));
        poll_pending(running.as_mut());
        wait_until_entered(&running_gate.0).await;
        let mut queued = Box::pin(read_one(open(Some(queued_gate.0.clone()))));
        poll_pending(queued.as_mut());
        assert!(!queued_gate.0.entered.load(Ordering::Acquire));

        // Both adapters are gone. One actual reader remains in its blocked
        // worker and the other remains in its queued blocking closure.
        drop(running);
        drop(queued);
        let after_drop = bank.snapshot();
        assert_eq!(after_drop.native_fds, 2);
        assert!(after_drop.retained_bytes >= baseline + 2 * 64 * 1024);
        let refused = || async {
            panic!("effect must not run with a live reader");
        };
        assert_eq!(
            activity
                .with_drained(&access, refused())
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );

        running_gate.0.release();
        wait_until_entered(&queued_gate.0).await;
        assert_eq!(
            activity
                .with_drained(&access, refused())
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        queued_gate.0.release();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let result = activity
                    .with_drained(&access, async {
                        assert_eq!(bank.snapshot().native_fds, 0);
                        assert_eq!(bank.snapshot().retained_bytes, baseline);
                    })
                    .await;
                match result {
                    Ok(()) => break,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                    Err(error) => panic!("{error}"),
                }
            }
        })
        .await
        .unwrap();

        let mut buffered = open(None);
        tokio::io::AsyncReadExt::read_exact(&mut buffered, &mut [0; 1])
            .await
            .unwrap();
        assert!(bank.snapshot().retained_bytes >= baseline + 64 * 1024);
        assert_eq!(
            activity
                .with_drained(&access, refused())
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        drop(buffered);
        activity
            .with_drained(&access, async {
                assert_eq!(bank.snapshot().native_fds, 0);
                assert_eq!(bank.snapshot().retained_bytes, baseline);
            })
            .await
            .unwrap();
        drop(activity);
        drop(access);
        assert_eq!(bank.snapshot().retained_bytes, bank_baseline);
    });
}

#[tokio::test]
async fn source_reader_drain_closes_admission_until_effect_retires() {
    struct PendingEffect {
        stop: Option<std::sync::mpsc::Sender<()>>,
        worker: Option<std::thread::JoinHandle<()>>,
        _credit: NativeReaderCredit,
    }
    impl Future for PendingEffect {
        type Output = ();
        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
            Poll::Pending
        }
    }
    impl Drop for PendingEffect {
        fn drop(&mut self) {
            drop(self.stop.take());
            self.worker.take().unwrap().join().unwrap();
        }
    }

    let bank = new_reader_resources().unwrap();
    let bank_baseline = bank.snapshot().retained_bytes;
    let active = scope(Duration::from_secs(10));
    let (access, activity) = tracked_access(&bank, active.clone());
    let peer = activity.clone();
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = NormalizedAbsolutePath::new(file.path()).unwrap();
    let source = SourceArtifactInput::for_native_lease_test(
        slug_identity_v2::CanonicalLabel::parse("@@//:input").unwrap(),
        slug_workspace_v2::PathObservationNamespace::Host,
        path.clone(),
        path,
        None,
        digest(b""),
    );
    let open = || access.open(&source, Some(peer.begin()?));
    let starting_open = peer.begin().unwrap();
    assert_eq!(
        activity
            .with_drained(&access, async {})
            .await
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    drop(starting_open);

    let dropped_while_closed = Arc::new(AtomicBool::new(false));
    let before_worker = bank.snapshot().retained_bytes;
    let credit = bank.reserve(4096, 0, 0).unwrap();
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let worker = std::thread::spawn({
        let peer = peer.clone();
        let bank = bank.clone();
        let dropped_while_closed = dropped_while_closed.clone();
        move || {
            stopped.recv().unwrap_err();
            assert_eq!(bank.snapshot().retained_bytes, before_worker + 4096);
            let refusal = peer.begin().err().map(|error| error.kind());
            dropped_while_closed.store(
                refusal == Some(io::ErrorKind::WouldBlock),
                Ordering::Release,
            );
        }
    });
    let mut guard = Box::pin(activity.with_drained(
        &access,
        PendingEffect {
            stop: Some(stop),
            worker: Some(worker),
            _credit: credit,
        },
    ));
    poll_pending(guard.as_mut());
    assert_eq!(open().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(
        peer.with_drained(&access, async {})
            .await
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    drop(guard);
    assert!(dropped_while_closed.load(Ordering::Acquire));
    assert_eq!(bank.snapshot().retained_bytes, before_worker);
    drop(open().unwrap());

    let result = peer
        .with_drained(&access, async { Err::<(), _>("effect error") })
        .await
        .unwrap();
    assert_eq!(result, Err("effect error"));
    drop(open().unwrap());
    active.cancel();
    let refused = activity
        .with_drained(&access, async {
            panic!("cancelled scope must refuse the drain effect");
        })
        .await;
    assert!(refused.unwrap_err().to_string().contains("Cancelled"));
    assert!(open().unwrap_err().to_string().contains("Cancelled"));
    assert_eq!(bank.snapshot().native_fds, 0);
    drop(peer);
    drop(activity);
    drop(access);
    assert_eq!(bank.snapshot().retained_bytes, bank_baseline);
}

#[tokio::test]
async fn original_scope_expires_even_when_effect_never_opens_a_reader() {
    struct Pending(Arc<AtomicBool>);
    impl std::future::Future for Pending {
        type Output = ();
        fn poll(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<()> {
            std::task::Poll::Pending
        }
    }
    impl Drop for Pending {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let bank = new_reader_resources().unwrap();
    let active = scope(Duration::from_millis(60));
    let original = active.work_deadline();
    let access = NativeSourceAccess::new(
        &[],
        SelectedRepositoryRoots::default(),
        Some(active.clone()),
        bank,
    )
    .unwrap();
    let dropped = Arc::new(AtomicBool::new(false));
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        access.run_while_active(Pending(dropped.clone())),
    )
    .await
    .unwrap();
    assert!(result.is_err());
    assert!(dropped.load(Ordering::Acquire));
    assert_eq!(active.work_deadline(), original);
}
#[test]
fn expired_scope_is_nonretryable_and_refuses_open_without_fd_charge() {
    let bank = new_reader_resources().unwrap();
    let active = scope(Duration::from_millis(5));
    std::thread::sleep(Duration::from_millis(10));
    let file = tempfile::NamedTempFile::new().unwrap();
    let result = reader::host_for_test(
        file.path(),
        digest(b""),
        Some(active),
        bank.clone(),
        None,
        None,
    );
    assert_ne!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
    assert_eq!(bank.snapshot().native_fds, 0);
}
