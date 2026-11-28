//! Explicit owner of this runtime's native local registry reads.
use std::io;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::runtime::native_source_access::NativeReaderCredit;
use crate::runtime::native_source_access::NativeReaderResources;

#[derive(Default)]
struct State {
    admitted: usize,
    closed: bool,
}

pub(in crate::runtime) struct LocalRegistryJobs {
    state: Mutex<State>,
    reopened: Notify,
    idle: Notify,
    #[cfg(test)]
    read_gate: Mutex<Option<ReadGate>>,
    _credit: NativeReaderCredit,
}

impl LocalRegistryJobs {
    pub(in crate::runtime) fn new(resources: &Arc<NativeReaderResources>) -> io::Result<Arc<Self>> {
        let credit = resources
            .reserve(std::mem::size_of::<Self>() + 128, 0, 0)
            .map_err(|error| io::Error::other(format!("local registry job credit: {error:?}")))?;
        Ok(Arc::new(Self {
            state: Mutex::default(),
            reopened: Notify::new(),
            idle: Notify::new(),
            #[cfg(test)]
            read_gate: Mutex::default(),
            _credit: credit,
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    async fn begin(self: &Arc<Self>) -> ReadPermit {
        loop {
            // notify_waiters covers a Notified created before the state check,
            // even if reopening races its first poll.
            let reopened = self.reopened.notified();
            {
                let mut state = self.state();
                if !state.closed {
                    state.admitted = state
                        .admitted
                        .checked_add(1)
                        .expect("bounded native local registry jobs");
                    return ReadPermit(self.clone());
                }
            }
            // Closed admission pauses the read until the adapter can report
            // the actual file outcome.
            reopened.await;
        }
    }

    /// Close admission while caller-owned supervision waits for pending reads.
    /// The returned guard reopens admission on completion or cancellation.
    pub(in crate::runtime) async fn close(&self) -> io::Result<LocalRegistryDrain<'_>> {
        let drain = {
            let mut state = self.state();
            if state.closed {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "native local registry drain is already held",
                ));
            }
            state.closed = true;
            LocalRegistryDrain(self)
        };
        loop {
            let idle = self.idle.notified();
            if self.state().admitted == 0 {
                return Ok(drain);
            }
            idle.await;
        }
    }

    async fn start(self: &Arc<Self>, path: &Path) -> JoinHandle<ReadResult> {
        let permit = self.begin().await;
        let path = path.to_path_buf();
        // Pinned Tokio fs::read uses the same blocking operation.
        tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            permit.0.run_read_gate(&path);
            ReadResult {
                result: std::fs::read(path),
                _permit: permit,
            }
        })
    }

    pub(super) async fn read(self: &Arc<Self>, path: &Path) -> io::Result<Vec<u8>> {
        let result = self
            .start(path)
            .await
            .await
            .map_err(|_| io::Error::other("background task failed"))?;
        result.result
    }
}

struct ReadResult {
    result: io::Result<Vec<u8>>,
    // Unclaimed bytes and errors drop before the permit in a detached worker.
    _permit: ReadPermit,
}

struct ReadPermit(Arc<LocalRegistryJobs>);
impl Drop for ReadPermit {
    fn drop(&mut self) {
        let idle = {
            let mut state = self.0.state();
            state.admitted = state
                .admitted
                .checked_sub(1)
                .expect("native local registry job underflow");
            state.admitted == 0
        };
        if idle {
            self.0.idle.notify_waiters();
        }
    }
}

pub(in crate::runtime) struct LocalRegistryDrain<'a>(&'a LocalRegistryJobs);
impl Drop for LocalRegistryDrain<'_> {
    fn drop(&mut self) {
        self.0.state().closed = false;
        self.0.reopened.notify_waiters();
    }
}

#[cfg(test)]
struct ReadGate {
    path: PathBuf,
    before_read: Arc<dyn Fn() + Send + Sync>,
}

#[cfg(test)]
impl LocalRegistryJobs {
    pub(in crate::runtime) fn set_read_gate_for_test(
        &self,
        path: PathBuf,
        gate: Arc<dyn Fn() + Send + Sync>,
    ) {
        *self.read_gate.lock().unwrap() = Some(ReadGate {
            path,
            before_read: gate,
        });
    }

    pub(in crate::runtime) fn state_for_test(&self) -> (usize, bool) {
        let state = self.state();
        (state.admitted, state.closed)
    }

    fn run_read_gate(&self, path: &Path) {
        let gate = self
            .read_gate
            .lock()
            .unwrap()
            .as_ref()
            .filter(|gate| gate.path.as_os_str() == path.as_os_str())
            .map(|gate| gate.before_read.clone());
        if let Some(gate) = gate {
            gate();
        }
    }
}

#[cfg(test)]
#[path = "local_jobs_tests.rs"]
mod tests;
