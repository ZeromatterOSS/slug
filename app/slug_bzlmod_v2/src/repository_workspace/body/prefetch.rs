//! One comparison may decode an alternate stripe of an immutable packed body
//! off-thread. The caller keeps its reader, cancellation and frame checks.
use std::sync::mpsc::Receiver;
use std::sync::mpsc::SyncSender;
use std::sync::mpsc::sync_channel;
use std::thread;

use sha2::Digest;
use sha2::Sha256;

use super::range_comparison::block_bytes;
use super::range_comparison::block_len;
use super::range_comparison::compare_ranges;
use super::*;

const MIN_BODY_BYTES: usize = 4 * 1024 * 1024;
const STRIPE_BLOCKS: usize = 3;
const BUFFER_BYTES: usize = STRIPE_BLOCKS * CHUNK;
const WORKER_STACK_BYTES: usize = 256 * 1024;

impl RepositoryWorkspaceBody {
    /// Run the same range comparisons and supply the pure packed-body SHA-256.
    /// An uncached digest requires a complete, ordered match. A cached digest
    /// conveys no result about the caller's current file or range comparisons.
    #[doc(hidden)]
    pub fn with_prefetched_verification_digest<R, Credit>(
        &self,
        admit_worker: impl FnOnce(usize) -> Option<Credit>,
        callback: impl FnOnce(&mut dyn FnMut(usize, &[u8]) -> bool) -> R,
    ) -> (R, Option<[u8; 32]>) {
        let Repr::Packed(data) = &self.0 else {
            return (
                self.with_prefetched_range_comparison(admit_worker, callback),
                None,
            );
        };
        if let Some(&digest) = data.verified_sha256.get() {
            return (
                self.with_prefetched_range_comparison(admit_worker, callback),
                Some(digest),
            );
        }
        let mut offset = Some(0);
        let mut hash = Sha256::new();
        let result = self.with_prefetched_range_comparison(admit_worker, |compare| {
            callback(&mut |start, bytes| {
                let matched = compare(start, bytes);
                offset = if matched && offset == Some(start) {
                    hash.update(bytes);
                    start.checked_add(bytes.len())
                } else {
                    None
                };
                matched
            })
        });
        let digest = (offset == Some(data.logical))
            .then(|| *data.verified_sha256.get_or_init(|| hash.finalize().into()));
        (result, digest)
    }

    /// Compare ranges as in `with_range_comparison`, with optional lookahead
    /// for an ordered stream over a large packed body. Admit the requested
    /// worker stack before starting a helper. The caller's existing decode
    /// scratch covers the stripes. All helper work joins before returning.
    pub fn with_prefetched_range_comparison<R, Credit>(
        &self,
        admit_worker: impl FnOnce(usize) -> Option<Credit>,
        callback: impl FnOnce(&mut dyn FnMut(usize, &[u8]) -> bool) -> R,
    ) -> R {
        let Repr::Packed(data) = &self.0 else {
            return self.with_range_comparison(callback);
        };
        if data.logical < MIN_BODY_BYTES {
            return self.with_range_comparison(callback);
        }
        let Some(credit) = admit_worker(WORKER_STACK_BYTES) else {
            return self.with_range_comparison(callback);
        };
        let mut buffer = Vec::new();
        if buffer.try_reserve_exact(BUFFER_BYTES).is_err() || buffer.capacity() != BUFFER_BYTES {
            drop(buffer);
            drop(credit);
            return self.with_range_comparison(callback);
        }
        buffer.resize(BUFFER_BYTES, 0);

        let result = thread::scope(|scope| {
            let (send, jobs) = sync_channel(1);
            let (done, receive) = sync_channel(1);
            let worker = thread::Builder::new()
                .stack_size(WORKER_STACK_BYTES)
                .spawn_scoped(scope, || decode_stripes(data, jobs, done));
            if worker.is_err() {
                return Err(callback);
            }
            let mut lookahead = Lookahead {
                send,
                receive,
                first: STRIPE_BLOCKS,
                ready: None,
            };
            lookahead.submit(buffer);
            Ok(compare_prefetched(data, &mut lookahead, callback))
        });
        drop(credit);
        match result {
            Ok(result) => result,
            Err(callback) => self.with_range_comparison(callback),
        }
    }
}

type Stripe = (usize, Vec<u8>);

fn decode_stripes(data: &PackedData, jobs: Receiver<Stripe>, done: SyncSender<Vec<u8>>) {
    while let Ok((first, mut buffer)) = jobs.recv() {
        for (index, slot) in (first..data.ends.len()).zip(buffer.chunks_exact_mut(CHUNK)) {
            block_bytes(data.block(index), block_len(data, index), slot);
        }
        if done.send(buffer).is_err() {
            // The caller stopped comparing and will join us.
            return;
        }
    }
}

struct Lookahead {
    send: SyncSender<Stripe>,
    receive: Receiver<Vec<u8>>,
    first: usize,
    ready: Option<Vec<u8>>,
}

impl Lookahead {
    fn submit(&self, buffer: Vec<u8>) {
        self.send
            .send((self.first, buffer))
            .expect("live workspace lookahead");
    }

    fn receive(&self) -> Vec<u8> {
        self.receive.recv().expect("decoded workspace stripe")
    }

    fn stripe(&mut self, index: usize, blocks: usize) -> Option<&[u8]> {
        let stripe = index / STRIPE_BLOCKS;
        let first = (stripe | 1) * STRIPE_BLOCKS;
        if first > self.first && first < blocks {
            let buffer = self.ready.take().unwrap_or_else(|| self.receive());
            self.first = first;
            self.submit(buffer);
        }
        if first != self.first || stripe % 2 == 0 {
            return None;
        }
        if self.ready.is_none() {
            self.ready = Some(self.receive());
        }
        let offset = (index - first) * CHUNK;
        Some(&self.ready.as_ref().unwrap()[offset..offset + CHUNK])
    }
}

// Keep the local block separate from the stack frame that allocates the worker
// so the native caller has room for its existing rooted read buffer.
#[inline(never)]
fn compare_prefetched<R>(
    data: &PackedData,
    lookahead: &mut Lookahead,
    callback: impl FnOnce(&mut dyn FnMut(usize, &[u8]) -> bool) -> R,
) -> R {
    let mut scratch = [0; CHUNK];
    let mut compare = |offset: usize, bytes: &[u8]| {
        if offset
            .checked_add(bytes.len())
            .is_none_or(|end| end > data.logical)
        {
            return false;
        }
        compare_ranges(data, offset, bytes, |index, range, actual| {
            let decoded = lookahead.stripe(index, data.ends.len());
            let stored = data.block(index);
            let length = block_len(data, index);
            let expected = match decoded {
                Some(bytes) if stored.len() < length => bytes,
                _ => block_bytes(stored, length, &mut scratch),
            };
            expected[range] == *actual
        })
    };
    callback(&mut compare)
}
