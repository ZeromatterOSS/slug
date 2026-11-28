use std::future::Future;
use std::sync::Condvar;
use std::task::Context;
use std::task::Waker;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::timeout;

use super::*;
use crate::runtime::native_source_access::new_reader_resources;

const WAIT: Duration = Duration::from_secs(5);

struct ReleaseOnDrop(Arc<(Mutex<bool>, Condvar)>);
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        let (released, changed) = &*self.0;
        *released.lock().unwrap() = true;
        changed.notify_one();
    }
}

#[tokio::test]
async fn dropped_local_registry_read_keeps_worker_admitted_and_cancelled_drain_reopens() {
    let bank = new_reader_resources().unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let jobs = LocalRegistryJobs::new(&bank).unwrap();
    assert!(bank.snapshot().retained_bytes > baseline);
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("worker");
    let next = temp.path().join("next");
    std::fs::write(&file, b"first").unwrap();
    std::fs::write(&next, b"next").unwrap();

    let (entered, entered_worker) = oneshot::channel();
    let entered = Mutex::new(Some(entered));
    let unblock = Arc::new((Mutex::new(false), Condvar::new()));
    let release = ReleaseOnDrop(unblock.clone());
    jobs.set_read_gate_for_test(
        file.clone(),
        Arc::new(move || {
            let (lock, changed) = &*unblock;
            let blocked = lock.lock().unwrap();
            entered.lock().unwrap().take().unwrap().send(()).unwrap();
            let (blocked, _) = changed
                .wait_timeout_while(blocked, WAIT + WAIT, |released| !*released)
                .unwrap();
            assert!(*blocked, "test did not release local registry worker");
        }),
    );
    let mut read = Box::pin(jobs.read(&file));
    tokio::select! {
        entered = timeout(WAIT, entered_worker) => entered.unwrap().unwrap(),
        result = &mut read => panic!("worker passed its blocking gate: {result:?}"),
    }
    drop(read);
    assert_eq!(jobs.state_for_test(), (1, false));
    let mut closing = Box::pin(jobs.close());
    let mut context = Context::from_waker(Waker::noop());
    assert!(closing.as_mut().poll(&mut context).is_pending());
    assert_eq!(jobs.state_for_test(), (1, true));
    assert_eq!(
        jobs.close().await.err().unwrap().kind(),
        io::ErrorKind::WouldBlock
    );
    let mut parked = Box::pin(jobs.read(&next));
    assert!(parked.as_mut().poll(&mut context).is_pending());
    assert_eq!(jobs.state_for_test(), (1, true));

    drop(closing);
    assert_eq!(timeout(WAIT, parked).await.unwrap().unwrap(), b"next");
    assert_eq!(jobs.state_for_test(), (1, false));
    let mut closing = Box::pin(jobs.close());
    assert!(closing.as_mut().poll(&mut context).is_pending());
    drop(release);
    let drained = timeout(WAIT, closing).await.unwrap().unwrap();
    assert_eq!(jobs.state_for_test(), (0, true));
    drop(drained);
    drop(jobs);
    timeout(WAIT, async {
        while bank.snapshot().retained_bytes != baseline {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn buffered_local_registry_result_keeps_permit_until_adoption_or_discard() {
    let bank = new_reader_resources().unwrap();
    let jobs = LocalRegistryJobs::new(&bank).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("worker");
    std::fs::write(&file, b"actual file").unwrap();

    for adopt in [true, false] {
        let result = jobs.start(&file).await;
        timeout(WAIT, async {
            while !result.is_finished() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(jobs.state_for_test(), (1, false));
        let mut closing = Box::pin(jobs.close());
        assert!(
            closing
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        if adopt {
            assert_eq!(result.await.unwrap().result.unwrap(), b"actual file");
        } else {
            drop(result);
        }
        let drained = timeout(WAIT, closing).await.unwrap().unwrap();
        assert_eq!(jobs.state_for_test(), (0, true));
        drop(drained);
        assert_eq!(jobs.state_for_test(), (0, false));
    }
}
