//! Bounded operation-local range comparison; no decoded answer is retained.
use std::ops::Range;

use super::*;

pub(super) fn compare_packed_bodies<const DECODE: bool, E>(
    left: &PackedData,
    right: &PackedData,
    mut check: impl FnMut(usize) -> Result<(), E>,
) -> Result<bool, E> {
    debug_assert_eq!(left.logical, right.logical);
    for index in 0..left.ends.len() {
        let length = block_len(left, index);
        check(length)?;
        let a = left.block(index);
        let b = right.block(index);
        // Logical length determines whether each stored block is compressed.
        if a == b {
            continue;
        }
        if !DECODE
            || (a.len() == length && b.len() == length)
            || !decoded_blocks_equal(a, b, length)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

// Equal stored blocks need neither decoded storage nor a decode.
#[inline(never)]
fn decoded_blocks_equal(left: &[u8], right: &[u8], length: usize) -> bool {
    let mut left_scratch: DecodedBlock = [0; CHUNK];
    let mut right_scratch: DecodedBlock = [0; CHUNK];
    block_bytes(left, length, &mut left_scratch) == block_bytes(right, length, &mut right_scratch)
}

impl RepositoryWorkspaceBody {
    /// Run synchronous range comparisons against this immutable logical body.
    /// Every call independently checks bounds and compares the requested bytes.
    pub fn with_range_comparison<R>(
        &self,
        callback: impl FnOnce(&mut dyn FnMut(usize, &[u8]) -> bool) -> R,
    ) -> R {
        if let Some(bytes) = self.contiguous_logical_bytes() {
            return borrowed_range_comparison(bytes, callback);
        }
        let Repr::Packed(data) = &self.0 else {
            unreachable!("raw body already supplied its bytes")
        };
        prepared_packed_range_comparison(data, callback)
    }
}

// Keep callback frames out of the dispatcher and the decoder's stack frame.
#[inline(never)]
fn borrowed_range_comparison<R>(
    expected: &[u8],
    callback: impl FnOnce(&mut dyn FnMut(usize, &[u8]) -> bool) -> R,
) -> R {
    let mut compare = |offset: usize, bytes: &[u8]| {
        expected
            .get(offset..)
            .and_then(|tail| tail.get(..bytes.len()))
            == Some(bytes)
    };
    callback(&mut compare)
}

// Exactly one operation-owned block replaces repeated single-range blocks.
// Keep this frame out of the dispatcher and Raw/empty fallback. The closure
// borrows scratch in place; it never owns a moved/copied array or decoded tag.
#[inline(never)]
fn prepared_packed_range_comparison<R>(
    data: &PackedData,
    callback: impl FnOnce(&mut dyn FnMut(usize, &[u8]) -> bool) -> R,
) -> R {
    #[cfg(test)]
    super::range_comparison_work_for_test::initialize(CHUNK);
    let mut scratch: DecodedBlock = [0; CHUNK];
    let mut compare = |offset: usize, bytes: &[u8]| {
        if offset
            .checked_add(bytes.len())
            .is_none_or(|end| end > data.logical)
        {
            return false;
        }
        packed_range_eq(data, offset, bytes, &mut scratch)
    };
    callback(&mut compare)
}

// Called only after ordinary range_eq has checked bounds. Its array frame must
// not be inlined into Raw dispatch or a caller that owns another read block.
#[inline(never)]
pub(super) fn single_packed_range_eq(data: &PackedData, offset: usize, bytes: &[u8]) -> bool {
    #[cfg(test)]
    super::range_comparison_work_for_test::initialize(CHUNK);
    let mut scratch: DecodedBlock = [0; CHUNK];
    packed_range_eq(data, offset, bytes, &mut scratch)
}

// The caller has checked offset+bytes.len against data.logical. This kernel
// owns no array; both the single-range and future operation workspace use it.
pub(super) fn packed_range_eq(
    data: &PackedData,
    offset: usize,
    bytes: &[u8],
    scratch: &mut DecodedBlock,
) -> bool {
    compare_ranges(data, offset, bytes, |index, range, actual| {
        block_bytes(data.block(index), block_len(data, index), scratch)[range] == *actual
    })
}

pub(super) fn compare_ranges(
    data: &PackedData,
    offset: usize,
    bytes: &[u8],
    mut compare: impl FnMut(usize, Range<usize>, &[u8]) -> bool,
) -> bool {
    #[cfg(test)]
    super::range_comparison_work_for_test::range(bytes.len());
    let mut position = offset;
    let mut compared = 0;
    while compared < bytes.len() {
        let index = position / CHUNK;
        let within = position % CHUNK;
        let length = block_len(data, index);
        let count = (length - within).min(bytes.len() - compared);
        if !compare(
            index,
            within..within + count,
            &bytes[compared..compared + count],
        ) {
            return false;
        }
        position += count;
        compared += count;
    }
    true
}

pub(super) fn block_len(data: &PackedData, index: usize) -> usize {
    (data.logical - index * CHUNK).min(CHUNK)
}

pub(super) fn block_bytes<'a>(stored: &'a [u8], length: usize, scratch: &'a mut [u8]) -> &'a [u8] {
    if stored.len() == length {
        return stored;
    }
    #[cfg(test)]
    super::range_comparison_work_for_test::decode(length);
    codec::decode(stored, &mut scratch[..length]).expect("closed workspace body invariant");
    &scratch[..length]
}
