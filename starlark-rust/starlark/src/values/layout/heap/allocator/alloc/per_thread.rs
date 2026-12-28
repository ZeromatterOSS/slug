/*
 * Copyright 2019 The Starlark in Rust Authors.
 * Copyright (c) Facebook, Inc. and its affiliates.
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     https://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

use std::cell::RefCell;
use std::cmp;
use std::mem;

use crate::values::layout::aligned_size::AlignedSize;
use crate::values::layout::heap::allocator::alloc::chain::ChunkChain;
use crate::values::layout::heap::allocator::alloc::chunk::Chunk;
use crate::values::layout::heap::allocator::alloc::chunk_part::ChunkPart;
use crate::values::layout::heap::arena::MIN_ALLOC;

/// Minimum usable cached allocation.
const MIN_USABLE_ALLOC: AlignedSize = AlignedSize::new_bytes(
    (
        // * All chunks are used to store chains, so we need to include chain header.
        // * We need to be able to store at least one object after the header.
        ChunkChain::HEADER_SIZE.bytes() + MIN_ALLOC.bytes()
    ) as usize,
);

#[derive(Debug, Default)]
struct PerThreadChunkCache {
    /// Keep a few last chunks.
    ///
    /// Frozen heap has two arenas: drop and non-drop. So we should keep at least two chunks.
    last_chunks: [ChunkPart; 4],
}

impl PerThreadChunkCache {
    /// Save a chunk to the thread-local cache if it is large enough.
    fn store(&mut self, mut chunk: ChunkPart) {
        for next in &mut self.last_chunks {
            // Keep the largest chunks in the pool.
            if chunk.len() > next.len() {
                mem::swap(next, &mut chunk);
            }
        }
    }

    /// Fetch a chunk from the thread-local cache if the cache has a chunk large enough.
    fn fetch(&mut self, len: AlignedSize, target: AlignedSize) -> Option<ChunkPart> {
        // Multiple cached fragments can be their backing chunk's only owners.
        // Finish comparing their identities before dropping any of the handles.
        // Also release tails too large for this request's fresh allocation target.
        let mut release = [false; 4];
        for (i, chunk) in self.last_chunks.iter().enumerate() {
            let cached = self
                .last_chunks
                .iter()
                .filter(|other| chunk.chunk_ptr_eq(other))
                .count() as u32;
            release[i] = chunk.chunk_ref_count() == cached || chunk.len() > target;
        }
        for (chunk, release) in self.last_chunks.iter_mut().zip(release) {
            if release {
                *chunk = ChunkPart::default();
            }
        }
        for next in &mut self.last_chunks {
            // Reuse only capacity this allocator would otherwise request fresh.
            if next.len() >= len && next.len() <= target {
                let result = mem::take(next);
                return Some(result);
            }
        }
        None
    }
}

thread_local! {
    static PER_THREAD_ALLOCATOR: RefCell<PerThreadChunkCache> = RefCell::new(PerThreadChunkCache::default());
}

fn next_chunk_size(filled_bytes_in_bump: usize) -> AlignedSize {
    // Grow geometrically from filled bytes: cached fragments can add many
    // chain parts without filling the corresponding full-sized chunks.
    // This is a preference; a larger immediate allocation still takes precedence.
    const MAX_PREFERRED: usize = 1 << 31;
    let size = filled_bytes_in_bump
        .saturating_add(512)
        .checked_next_power_of_two()
        .unwrap_or(MAX_PREFERRED)
        .min(MAX_PREFERRED);
    AlignedSize::new_bytes(size)
}

/// Allocate chunk which is large enough for given number of words.
pub(crate) fn thread_local_alloc_at_least(
    len: AlignedSize,
    filled_bytes_in_bump: usize,
) -> ChunkPart {
    let preferred = next_chunk_size(filled_bytes_in_bump) - Chunk::HEADER_SIZE;
    let target = cmp::max(len, preferred);
    let chunk = match PER_THREAD_ALLOCATOR.with_borrow_mut(|allocator| allocator.fetch(len, target))
    {
        Some(chunk) => chunk,
        None => ChunkPart::alloc_at_least(target),
    };
    debug_assert!(chunk.len() >= len);
    chunk
}

/// Release chunk part to thread-local pool.
#[allow(clippy::if_same_then_else)]
#[inline]
pub(crate) fn thread_local_release(chunk: ChunkPart) {
    if chunk.is_full() {
        // Chunk part is the full chunk. Better return it to malloc.
        drop(chunk)
    } else if chunk.len() < MIN_USABLE_ALLOC {
        // It is not reusable.
        drop(chunk)
    } else if chunk.chunk_ref_count() == 1 {
        // We could reuse the chunk, but since it is not shared,
        // better return it to malloc.
        drop(chunk);
    } else {
        PER_THREAD_ALLOCATOR.with_borrow_mut(|allocator| allocator.store(chunk));
    }
}

#[cfg(test)]
mod tests {
    use super::next_chunk_size;
    use crate::values::layout::aligned_size::AlignedSize;
    use crate::values::layout::heap::allocator::alloc::chunk_part::ChunkPart;
    use crate::values::layout::heap::allocator::alloc::per_thread::PerThreadChunkCache;
    use crate::values::layout::heap::repr::AValueHeader;

    #[test]
    fn test_next_chunk_size_from_filled_bytes() {
        for (filled, preferred) in [
            (0, 512),
            (1, 1024),
            (512 - 24, 1024),
            (1536 - 48, 2048),
            (3584 - 72, 4096),
            (4080, 8192),
            (4096 - 512, 4096),
            (4096 - 512 + 1, 8192),
            ((1 << 31) - 512, 1 << 31),
            ((1 << 31) - 511, 1 << 31),
            (usize::MAX, 1 << 31),
        ] {
            assert_eq!(preferred, next_chunk_size(filled).bytes() as usize);
        }
    }

    #[test]
    fn test_release_partial() {
        let mut allocator = PerThreadChunkCache::default();
        let chunk = ChunkPart::alloc_at_least(AlignedSize::new_bytes(15 * AValueHeader::ALIGN));
        let (a, rest) = chunk.split_at_offset(AlignedSize::new_bytes(5 * AValueHeader::ALIGN));
        let (b, _survivor) = rest.split_at_offset(AlignedSize::new_bytes(5 * AValueHeader::ALIGN));
        let old_a_ptr = a.begin().as_ptr();
        let old_b_ptr = b.begin().as_ptr();
        allocator.store(a);
        allocator.store(b);
        let a = allocator
            .fetch(
                AlignedSize::new_bytes(3 * AValueHeader::ALIGN),
                AlignedSize::new_bytes(1024),
            )
            .unwrap();
        let b = allocator
            .fetch(
                AlignedSize::new_bytes(3 * AValueHeader::ALIGN),
                AlignedSize::new_bytes(1024),
            )
            .unwrap();
        assert!(
            std::ptr::eq(old_a_ptr, a.begin().as_ptr())
                || std::ptr::eq(old_a_ptr, b.begin().as_ptr())
        );
        assert!(
            std::ptr::eq(old_b_ptr, a.begin().as_ptr())
                || std::ptr::eq(old_b_ptr, b.begin().as_ptr())
        );

        let chunk = ChunkPart::alloc_at_least(AlignedSize::new_bytes(10 * AValueHeader::ALIGN));
        let (stale, sibling) =
            chunk.split_at_offset(AlignedSize::new_bytes(5 * AValueHeader::ALIGN));
        allocator.store(stale);
        drop(sibling);
        assert_eq!(allocator.last_chunks[0].chunk_ref_count(), 1);

        let chunk = ChunkPart::alloc_at_least(AlignedSize::new_bytes(10 * AValueHeader::ALIGN));
        let (shared, survivor) =
            chunk.split_at_offset(AlignedSize::new_bytes(5 * AValueHeader::ALIGN));
        let shared_ptr = shared.begin().as_ptr();
        allocator.store(shared);
        assert!(
            allocator
                .fetch(
                    AlignedSize::new_bytes(100 * AValueHeader::ALIGN),
                    AlignedSize::new_bytes(1024)
                )
                .is_none()
        );
        assert_eq!(allocator.last_chunks[0], ChunkPart::default());
        let reused = allocator
            .fetch(
                AlignedSize::new_bytes(3 * AValueHeader::ALIGN),
                AlignedSize::new_bytes(1024),
            )
            .unwrap();
        assert_eq!(reused.begin().as_ptr(), shared_ptr);
        assert!(reused.chunk_ptr_eq(&survivor));

        let chunk = ChunkPart::alloc_at_least(AlignedSize::new_bytes(16 * AValueHeader::ALIGN));
        let (cached_a, cached_b) =
            chunk.split_at_offset(AlignedSize::new_bytes(8 * AValueHeader::ALIGN));
        allocator.store(cached_a);
        allocator.store(cached_b);
        let chunk = ChunkPart::alloc_at_least(AlignedSize::new_bytes(8 * AValueHeader::ALIGN));
        let (shared, survivor) =
            chunk.split_at_offset(AlignedSize::new_bytes(4 * AValueHeader::ALIGN));
        let shared_ptr = shared.begin().as_ptr();
        allocator.store(shared);
        assert!(allocator.last_chunks[0].chunk_ptr_eq(&allocator.last_chunks[1]));
        assert_eq!(allocator.last_chunks[0].chunk_ref_count(), 2);
        assert_eq!(allocator.last_chunks[3], ChunkPart::default());
        assert!(
            allocator
                .fetch(
                    AlignedSize::new_bytes(100 * AValueHeader::ALIGN),
                    AlignedSize::new_bytes(1024)
                )
                .is_none()
        );
        assert_eq!(allocator.last_chunks[0], ChunkPart::default());
        assert_eq!(allocator.last_chunks[1], ChunkPart::default());
        assert!(allocator.last_chunks[2].chunk_ptr_eq(&survivor));
        let reused = allocator
            .fetch(
                AlignedSize::new_bytes(3 * AValueHeader::ALIGN),
                AlignedSize::new_bytes(1024),
            )
            .unwrap();
        assert_eq!(reused.begin().as_ptr(), shared_ptr);
        assert!(reused.chunk_ptr_eq(&survivor));

        // Evict a shared oversized tail while preserving its live sibling.
        let mut allocator = PerThreadChunkCache::default();
        let large = ChunkPart::alloc_at_least(AlignedSize::new_bytes(4096));
        let (large_survivor, large) = large.split_at_offset(AlignedSize::new_bytes(64));
        let large_len = large.len();
        let survivor_ptr = large_survivor.begin();
        let survivor_end = large_survivor.end();
        let survivor_len = large_survivor.len();
        let small = ChunkPart::alloc_at_least(AlignedSize::new_bytes(128));
        let (small_survivor, small) = small.split_at_offset(AlignedSize::new_bytes(64));
        let small_len = small.len();
        let small_ptr = small.begin();
        allocator.store(large);
        allocator.store(small);
        assert_eq!(large_survivor.chunk_ref_count(), 2);
        let required = AlignedSize::new_bytes(AValueHeader::ALIGN);
        let reused = allocator.fetch(required, small_len).unwrap();
        assert_eq!(reused.len(), small_len);
        assert_eq!(reused.begin(), small_ptr);
        assert!(reused.chunk_ptr_eq(&small_survivor));
        assert_eq!(large_survivor.chunk_ref_count(), 1);
        assert_eq!(large_survivor.begin(), survivor_ptr);
        assert_eq!(large_survivor.end(), survivor_end);
        assert_eq!(large_survivor.len(), survivor_len);
        assert!(
            allocator
                .last_chunks
                .iter()
                .all(|part| { !part.chunk_ptr_eq(&large_survivor) })
        );
        assert!(allocator.fetch(required, small_len).is_none());
        assert!(allocator.fetch(required, large_len - required).is_none());
        assert!(
            allocator
                .fetch(large_len + required, large_len + required)
                .is_none()
        );
        assert!(allocator.fetch(large_len, large_len).is_none());

        // Under-target tails survive a too-large request; exact-target reuse stays valid.
        let exact = ChunkPart::alloc_at_least(AlignedSize::new_bytes(256));
        let (exact_survivor, exact) = exact.split_at_offset(AlignedSize::new_bytes(64));
        let exact_len = exact.len();
        let exact_ptr = exact.begin();
        allocator.store(exact);
        assert!(
            allocator
                .fetch(exact_len + required, exact_len + required)
                .is_none()
        );
        assert_eq!(exact_survivor.chunk_ref_count(), 2);
        let reused = allocator.fetch(exact_len, exact_len).unwrap();
        assert_eq!(reused.begin(), exact_ptr);
        assert!(reused.chunk_ptr_eq(&exact_survivor));
        allocator.store(reused);
        assert!(allocator.fetch(required, exact_len - required).is_none());
        assert_eq!(exact_survivor.chunk_ref_count(), 1);
        assert!(
            allocator
                .last_chunks
                .iter()
                .all(|part| { !part.chunk_ptr_eq(&exact_survivor) })
        );

        // Exercise the actual TLS/fresh path and frozen value lifetime in isolation.
        std::thread::spawn(|| {
            use super::PER_THREAD_ALLOCATOR;
            use super::thread_local_alloc_at_least;
            use crate::values::FrozenHeap;
            use crate::values::layout::heap::allocator::alloc::chunk::Chunk;

            let donor_text = "d".repeat(65 << 10);
            let donor = FrozenHeap::new();
            let donor_value = donor.alloc_str(&donor_text).to_frozen_value();
            let donor_owner = donor.into_ref();
            assert!(PER_THREAD_ALLOCATOR.with_borrow(|cache| {
                cache
                    .last_chunks
                    .iter()
                    .any(|part| part.len().bytes() > 512)
            }));
            let target = FrozenHeap::new();
            let value = target.alloc_str("tiny").to_frozen_value();
            assert!(PER_THREAD_ALLOCATOR.with_borrow(|cache| {
                cache
                    .last_chunks
                    .iter()
                    .all(|part| part.len().bytes() <= 512)
            }));
            assert!(target.allocated_bytes() <= 512);
            let filled = target.allocated_bytes() - target.available_bytes();
            let owner = target.into_ref();
            let clone = owner.clone();
            drop(owner);
            assert_eq!(clone.allocated_bytes(), filled);
            assert_eq!(clone.available_bytes(), 0);
            assert_eq!(value.to_value().unpack_str(), Some("tiny"));
            assert_eq!(
                donor_value.to_value().unpack_str(),
                Some(donor_text.as_str())
            );
            drop(clone);
            assert_eq!(
                donor_value.to_value().unpack_str(),
                Some(donor_text.as_str())
            );

            let required = AlignedSize::new_bytes(2048);
            let chunk = thread_local_alloc_at_least(required, 0);
            let header = Chunk::HEADER_SIZE.bytes() as usize;
            let rounded = (2048 + header).next_power_of_two() - header;
            assert_eq!(chunk.len().bytes() as usize, rounded);
            drop(chunk);
            drop(donor_owner);
        })
        .join()
        .unwrap();
    }
}
