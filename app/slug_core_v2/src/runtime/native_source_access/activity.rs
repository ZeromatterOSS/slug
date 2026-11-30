//! One attempt's native reader permits, independent of its selected inputs.
use std::future::Future;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use super::*;

const DRAIN_HELD: usize = usize::MAX;

pub(super) struct ReadActivity {
    readers: AtomicUsize,
    _credit: NativeReaderCredit,
}

impl ReadActivity {
    pub(super) fn new(
        resources: &Arc<NativeReaderResources>,
    ) -> Result<Arc<Self>, NativeDemandSessionError> {
        let credit = resources
            .reserve(std::mem::size_of::<Self>() + 128, 0, 0)
            .map_err(error)?;
        Ok(Arc::new(Self {
            readers: AtomicUsize::new(0),
            _credit: credit,
        }))
    }

    pub(super) fn begin(self: &Arc<Self>) -> io::Result<ReadPermit> {
        self.readers
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |readers| {
                readers.checked_add(1).filter(|next| *next != DRAIN_HELD)
            })
            .map_err(|_| {
                io::Error::new(io::ErrorKind::WouldBlock, "native source opens are closed")
            })?;
        Ok(ReadPermit(self.clone()))
    }

    pub(super) fn drain_held(&self) -> bool {
        self.readers.load(Ordering::Acquire) == DRAIN_HELD
    }

    pub(super) async fn with_drained<F: Future>(
        &self,
        access: &NativeSourceAccess,
        future: F,
    ) -> io::Result<F::Output> {
        access.check_active()?;
        self.readers
            .compare_exchange(0, DRAIN_HELD, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "native source readers are not drained",
                )
            })?;
        let guard = DrainGuard(self);
        let output = future.await;
        drop(guard);
        Ok(output)
    }
}

pub(super) struct ReadPermit(Arc<ReadActivity>);

impl Drop for ReadPermit {
    fn drop(&mut self) {
        // Its containing reader releases its FD/credit before this decrement.
        let previous = self.0.readers.fetch_sub(1, Ordering::AcqRel);
        debug_assert!(previous != 0 && previous != DRAIN_HELD);
    }
}

struct DrainGuard<'a>(&'a ReadActivity);

impl Drop for DrainGuard<'_> {
    fn drop(&mut self) {
        // Only the guard that exchanged zero for DRAIN_HELD can reopen it.
        self.0.readers.store(0, Ordering::Release);
    }
}
