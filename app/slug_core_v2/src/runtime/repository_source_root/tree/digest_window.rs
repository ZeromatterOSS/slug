//! Bounded lookahead over regular files already framed by one Source walk.
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::thread;

use super::*;
use crate::runtime::repository_root_io::FileCapture;

const HELPERS: usize = 2;
const MIN_FILE_BYTES: u64 = 4 * 1024 * 1024;
const WORKER_STACK_BYTES: usize = 256 * 1024;
const WORKER_CONTROL_BYTES: usize = 4096;
const WORKER_FDS: usize = 3;

struct ReadyFile {
    index: usize,
    captured: io::Result<FileCapture>,
}

pub(super) struct DigestWindow {
    width: usize,
    ready: [Option<ReadyFile>; HELPERS],
}

impl DigestWindow {
    pub(super) fn new() -> Self {
        Self::with_width(
            thread::available_parallelism()
                .map_or(0, |cpus| cpus.get().saturating_sub(1).min(HELPERS)),
        )
    }

    fn with_width(width: usize) -> Self {
        Self {
            width,
            ready: [const { None }; HELPERS],
        }
    }

    pub(super) fn read(
        &mut self,
        source: &RootIo<'_>,
        walk: &[WalkEntry],
        index: usize,
        resources: &Arc<RepositoryRootResources>,
        running: &(dyn Fn() -> bool + Sync),
        file_buffer: &mut [u8; FILE_READ_BUFFER_BYTES],
    ) -> Option<io::Result<FileCapture>> {
        for slot in &mut self.ready {
            if slot.as_ref().is_some_and(|file| file.index == index) {
                let file = slot.take().unwrap();
                return Some(file.captured.and_then(|captured| {
                    // The digest is from the complete read. Refresh the named
                    // association when the original walk reaches this slot.
                    source.verify_regular_frame(
                        Path::new(walk[index].entry.path()),
                        &RootedFrame::from(&captured.metadata),
                        running,
                    )?;
                    Ok(captured)
                }));
            }
        }
        if self.width == 0
            || self.ready.iter().any(Option::is_some)
            || !large_regular(&walk[index].entry)
        {
            return None;
        }

        // The walk has already framed at most 8192 entries. Look only into
        // that admitted suffix. All workers join before the walk can append
        // to the walk, handle another error, or leave this root.
        let mut candidates = (index + 1..walk.len()).filter(|&i| large_regular(&walk[i].entry));
        let targets: [Option<usize>; HELPERS] = std::array::from_fn(|lane| {
            if lane < self.width {
                candidates.next()
            } else {
                None
            }
        });
        let workers = targets.iter().flatten().count();
        if workers == 0 {
            return None;
        }
        let _credit = resources
            .reserve_optional(
                workers * (WORKER_STACK_BYTES + WORKER_CONTROL_BYTES),
                workers * WORKER_FDS,
                0,
            )
            .ok()?;
        let stop = AtomicBool::new(false);
        thread::scope(|threads| {
            let handles = targets.map(|target| {
                let index = target?;
                let path = Path::new(walk[index].entry.path());
                let stop = &stop;
                thread::Builder::new()
                    .stack_size(WORKER_STACK_BYTES)
                    .spawn_scoped(threads, move || {
                        let active = || !stop.load(Relaxed) && running();
                        ReadyFile {
                            index,
                            captured: source.digest_file(path, &active),
                        }
                    })
                    .ok()
            });
            if handles.iter().all(Option::is_none) {
                return None;
            }
            let current = source.read_file_with_buffer(
                Path::new(walk[index].entry.path()),
                running,
                file_buffer,
                |_| Ok(()),
            );
            if current.is_err() {
                stop.store(true, Relaxed);
            }
            self.ready = handles.map(|handle| {
                handle.map(|handle| {
                    handle
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
            });
            Some(current)
        })
    }
}

fn large_regular(entry: &Entry) -> bool {
    matches!(entry.node(), Node::File(digest) if digest.size_bytes() >= MIN_FILE_BYTES)
}

#[cfg(test)]
#[path = "digest_window_tests.rs"]
mod tests;
