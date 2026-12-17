//! Optional LZMA2 dictionary reduction for a closed, single indexed XZ block.

use std::fs::File;
use std::io::Read;
use std::io::{self};
use std::os::unix::fs::FileExt;

use crate::runtime::dice::source_service::XZ_DECODER_MEMORY_LIMIT;

const STREAM_HEADER_BYTES: usize = 12;
const BLOCK_HEADER_BYTES: usize = 12;
const FOOTER_BYTES: usize = 12;
// Indicator, single-record count, two canonical 9-byte VLIs, CRC32.
const MAX_INDEX_BYTES: usize = 24;
const CRC_BYTES: usize = 4;
const DICTIONARY: usize = 4;

pub(super) struct HeaderOverlay {
    original: [u8; BLOCK_HEADER_BYTES],
    replacement: [u8; BLOCK_HEADER_BYTES],
}

impl HeaderOverlay {
    pub(super) fn from_verified_file(
        file: &File,
        length: u64,
        decoded_limit: u64,
        active: &dyn Fn() -> bool,
    ) -> Option<Self> {
        Self::plan(length, decoded_limit, |offset, bytes| {
            if !active() {
                return None;
            }
            file.read_exact_at(bytes, offset).ok()?;
            active().then_some(())
        })
    }

    fn plan(
        length: u64,
        decoded_limit: u64,
        mut read_at: impl FnMut(u64, &mut [u8]) -> Option<()>,
    ) -> Option<Self> {
        let mut prefix = [0; STREAM_HEADER_BYTES + BLOCK_HEADER_BYTES];
        let mut file_footer = [0; FOOTER_BYTES];
        let footer_at = length.checked_sub(FOOTER_BYTES as u64)?;
        if footer_at < prefix.len() as u64 + 8 {
            return None;
        }
        read_at(0, &mut prefix)?;
        read_at(footer_at, &mut file_footer)?;

        let flags = stream_flags(prefix[..STREAM_HEADER_BYTES].try_into().ok()?, &file_footer)?;
        let index_size = usize::try_from(flags.backward_size).ok()?;
        if !(8..=MAX_INDEX_BYTES).contains(&index_size) {
            return None;
        }
        let index_at = footer_at.checked_sub(index_size as u64)?;
        let mut index_bytes = [0; MAX_INDEX_BYTES];
        let index = &mut index_bytes[..index_size];
        read_at(index_at, index)?;
        let (unpadded, decoded) = single_record(index)?;
        // The sole block must own the whole span between Stream Header and
        // Index. This also excludes a concatenated or stream-padded input.
        let block_bytes = unpadded.checked_add(3)? & !3;
        // SAFETY: the accepted Stream Flags carry a supported Check ID.
        let check_bytes = unsafe { lzma_sys::lzma_check_size(flags.check) };
        if unpadded <= BLOCK_HEADER_BYTES as u64 + u64::from(check_bytes)
            || block_bytes.checked_add(STREAM_HEADER_BYTES as u64)? != index_at
            || !(1..=decoded_limit).contains(&decoded)
        {
            return None;
        }

        let original: [u8; BLOCK_HEADER_BYTES] = prefix[STREAM_HEADER_BYTES..].try_into().ok()?;
        // One LZMA2 filter, no optional sizes, one property, zero padding.
        // Verify the ORIGINAL Block Header CRC before making a private copy.
        if original[..DICTIONARY] != [2, 0, lzma_sys::LZMA_FILTER_LZMA2 as u8, 1]
            || original[5..8] != [0; 3]
            || !valid_crc(&original)
        {
            return None;
        }
        let property = original[DICTIONARY];
        let old = dictionary_bytes(property)?;
        if declared_memory(old) > XZ_DECODER_MEMORY_LIMIT {
            return None;
        }
        let smaller = (0..property)
            .find(|p| dictionary_bytes(*p).is_some_and(|size| u64::from(size) >= decoded))?;
        // The XZ LZMA2 property carries no preset dictionary. A valid Block
        // cannot refer to more earlier output than its exact indexed length.
        // The stock decoder still validates actual output against this Index.
        let mut replacement = original;
        replacement[DICTIONARY] = smaller;
        let crc = crc32(&replacement[..BLOCK_HEADER_BYTES - CRC_BYTES]);
        replacement[BLOCK_HEADER_BYTES - CRC_BYTES..].copy_from_slice(&crc.to_le_bytes());
        Some(Self {
            original,
            replacement,
        })
    }

    pub(super) fn reader<R>(self, read: R) -> OverlayReader<R> {
        OverlayReader {
            read,
            header: self,
            offset: 0,
        }
    }
}

fn stream_flags(
    header: &[u8; STREAM_HEADER_BYTES],
    footer: &[u8; FOOTER_BYTES],
) -> Option<lzma_sys::lzma_stream_flags> {
    // SAFETY: the Rust bindings are C value structs with integer fields.
    // Both live buffers have exactly the required 12 bytes.
    unsafe {
        let mut a: lzma_sys::lzma_stream_flags = std::mem::zeroed();
        let mut b: lzma_sys::lzma_stream_flags = std::mem::zeroed();
        (lzma_sys::lzma_stream_header_decode(&mut a, header.as_ptr()) == lzma_sys::LZMA_OK
            && lzma_sys::lzma_stream_footer_decode(&mut b, footer.as_ptr()) == lzma_sys::LZMA_OK
            && lzma_sys::lzma_stream_flags_compare(&a, &b) == lzma_sys::LZMA_OK
            && lzma_sys::lzma_check_is_supported(a.check) != 0)
            .then_some(b)
    }
}

fn single_record(index: &[u8]) -> Option<(u64, u64)> {
    if !index.starts_with(&[0, 1]) || !valid_crc(index) {
        return None;
    }
    let body = &index[..index.len() - CRC_BYTES];
    let mut offset = 2;
    let encoded = vli(body, &mut offset)?;
    let decoded = vli(body, &mut offset)?;
    let padding = &body[offset..];
    (padding.len() < 4 && padding.iter().all(|&byte| byte == 0)).then_some((encoded, decoded))
}

fn vli(bytes: &[u8], offset: &mut usize) -> Option<u64> {
    let mut value = 0;
    // SAFETY: liblzma receives the exact live slice and a local cursor.
    // Null vli_pos selects the canonical single-call VLI decoder.
    (unsafe {
        lzma_sys::lzma_vli_decode(
            &mut value,
            std::ptr::null_mut(),
            bytes.as_ptr(),
            offset,
            bytes.len(),
        )
    } == lzma_sys::LZMA_OK)
        .then_some(value)
}

fn dictionary_bytes(property: u8) -> Option<u32> {
    match property {
        0..=39 => Some(u32::from(2 | (property & 1)) << (property / 2 + 11)),
        40 => Some(u32::MAX),
        _ => None,
    }
}

fn declared_memory(dictionary: u32) -> u64 {
    // SAFETY: this C options struct has only scalar and pointer fields.
    // A single LZMA2 filter's raw memusage uses dict_size, like the stock
    // Stream decoder after lzma_lzma2_props_decode. The sentinel is required.
    let mut options: lzma_sys::lzma_options_lzma = unsafe { std::mem::zeroed() };
    options.dict_size = dictionary;
    let filters = [
        lzma_sys::lzma_filter {
            id: lzma_sys::LZMA_FILTER_LZMA2,
            options: std::ptr::from_mut(&mut options).cast(),
        },
        lzma_sys::lzma_filter {
            id: lzma_sys::LZMA_VLI_UNKNOWN,
            options: std::ptr::null_mut(),
        },
    ];
    unsafe { lzma_sys::lzma_raw_decoder_memusage(filters.as_ptr()) }
}

fn crc32(bytes: &[u8]) -> u32 {
    // SAFETY: the buffer stays live for the synchronous library checksum.
    unsafe { lzma_sys::lzma_crc32(bytes.as_ptr(), bytes.len(), 0) }
}

fn valid_crc(bytes: &[u8]) -> bool {
    let Some(body_size) = bytes.len().checked_sub(CRC_BYTES) else {
        return false;
    };
    let (body, expected) = bytes.split_at(body_size);
    crc32(body).to_le_bytes().as_slice() == expected
}

pub(super) struct OverlayReader<R> {
    read: R,
    header: HeaderOverlay,
    offset: u64,
}

impl<R: Read> Read for OverlayReader<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let n = self.read.read(output)?;
        let next = self
            .offset
            .checked_add(n as u64)
            .ok_or_else(|| io::Error::other("verified XZ input offset overflow"))?;
        let start = self.offset.max(STREAM_HEADER_BYTES as u64);
        let end = next.min((STREAM_HEADER_BYTES + BLOCK_HEADER_BYTES) as u64);
        if start < end {
            let source = (start - STREAM_HEADER_BYTES as u64) as usize
                ..(end - STREAM_HEADER_BYTES as u64) as usize;
            let target = &mut output[(start - self.offset) as usize..(end - self.offset) as usize];
            if &*target != &self.header.original[source.clone()] {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "verified XZ header changed",
                ));
            }
            target.copy_from_slice(&self.header.replacement[source]);
        }
        self.offset = next;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::io::Write;
    use std::time::Duration;
    use std::time::Instant;

    use slug_workspace_v2::NormalizedAbsolutePath;

    use super::*;
    use crate::runtime::dice::source_service::SourceServiceError;
    use crate::runtime::dice::source_service::SourceServiceLimits;
    use crate::runtime::dice::source_service::SourceServiceScope;
    use crate::runtime::dice::source_service::SourceXzDecoder;
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
    use crate::runtime::repository_physical_root::RepositoryRootResources;

    const PAYLOAD: &[u8] = b"one bounded LZMA2 block";
    const INDEX_SIZE: usize = 8;
    const PROPERTY_AT: usize = STREAM_HEADER_BYTES + DICTIONARY;

    fn update_crc(frame: &mut [u8]) {
        let (body, tail) = frame.split_at_mut(frame.len() - CRC_BYTES);
        tail.copy_from_slice(&crc32(body).to_le_bytes());
    }

    fn fixture() -> Vec<u8> {
        fixture_with_check(xz2::stream::Check::Crc64)
    }

    fn fixture_with_check(check: xz2::stream::Check) -> Vec<u8> {
        let stream = xz2::stream::Stream::new_easy_encoder(1, check).unwrap();
        let mut writer = xz2::write::XzEncoder::new_stream(Vec::new(), stream);
        writer.write_all(PAYLOAD).unwrap();
        let mut archive = writer.finish().unwrap();
        assert_eq!(&archive[STREAM_HEADER_BYTES..PROPERTY_AT], &[2, 0, 0x21, 1]);
        // The small genuine payload needs no extra history. Declare a large
        // dictionary with the corresponding ORIGINAL Block Header CRC.
        archive[PROPERTY_AT] = 28;
        update_crc(&mut archive[STREAM_HEADER_BYTES..STREAM_HEADER_BYTES + BLOCK_HEADER_BYTES]);
        archive
    }

    fn plan(archive: &[u8]) -> Option<HeaderOverlay> {
        HeaderOverlay::plan(archive.len() as u64, 128, |offset, destination| {
            let start = usize::try_from(offset).ok()?;
            destination.copy_from_slice(archive.get(start..start.checked_add(destination.len())?)?);
            Some(())
        })
    }

    fn index(archive: &mut [u8]) -> &mut [u8] {
        let footer = archive.len() - FOOTER_BYTES;
        assert_eq!(&archive[footer + 4..footer + 8], &[1, 0, 0, 0]);
        &mut archive[footer - INDEX_SIZE..footer]
    }

    #[test]
    fn indexed_xz_verified_overlay_keeps_all_other_bytes_and_payload() {
        let archive = fixture_with_check(xz2::stream::Check::None);
        assert_eq!(archive[7], lzma_sys::LZMA_CHECK_NONE as u8);
        let patch = plan(&archive).unwrap();
        assert_eq!(patch.replacement[DICTIONARY], 0);
        let mut expected = archive.clone();
        expected[PROPERTY_AT] = 0;
        update_crc(&mut expected[STREAM_HEADER_BYTES..STREAM_HEADER_BYTES + BLOCK_HEADER_BYTES]);
        for chunk in [1, 3, 7, 23, 64] {
            let mut reader = plan(&archive).unwrap().reader(archive.as_slice());
            let mut delivered = Vec::new();
            let mut buf = [0; 64];
            loop {
                let n = reader.read(&mut buf[..chunk]).unwrap();
                if n == 0 {
                    break;
                }
                delivered.extend_from_slice(&buf[..n]);
            }
            assert_eq!(delivered, expected);
        }
        // The same verified compressed bytes must distinguish actual native
        // allocation admission without changing the logical decoder allowance.
        const BANK: usize = 2 * 1024 * 1024;
        let bank =
            RepositoryRootResources::new(RepositoryRootResourceLimits::new(BANK, 4, 1).unwrap())
                .unwrap();
        let baseline = bank.snapshot().retained_bytes;
        let make_scope = || {
            let deadline = Instant::now() + Duration::from_secs(5);
            SourceServiceScope::new_command(
                NormalizedAbsolutePath::new("/indexed-xz-fixture").unwrap(),
                deadline,
                deadline + Duration::from_secs(1),
                SourceServiceLimits::default(),
                bank.clone(),
            )
            .unwrap()
        };
        let scope = make_scope();
        let mut old = SourceXzDecoder::new(archive.as_slice(), Some(&scope)).unwrap();
        let mut output = Vec::new();
        assert!(old.read_to_end(&mut output).is_err());
        assert!(output.is_empty());
        assert!(matches!(
            scope.first_error(),
            Some(SourceServiceError::RetainedBytes { requested, limit, .. })
                if requested >= 64 * 1024 * 1024 && limit == BANK as u64
        ));
        drop((old, scope));
        assert_eq!(bank.snapshot().retained_bytes, baseline);

        let scope = make_scope();
        let mut decoder =
            SourceXzDecoder::new(patch.reader(archive.as_slice()), Some(&scope)).unwrap();
        decoder.read_to_end(&mut output).unwrap();
        assert_eq!(output, PAYLOAD);
        assert_eq!(scope.first_error(), None);
        assert_eq!(
            scope.snapshot().peak_decoder_bytes,
            XZ_DECODER_MEMORY_LIMIT as usize
        );
        assert_eq!(archive[PROPERTY_AT], 28);
        drop((decoder, scope));
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }

    #[test]
    fn indexed_xz_malformed_or_unsupported_framing_declines_overlay() {
        let mut bad_header = fixture();
        bad_header[STREAM_HEADER_BYTES + BLOCK_HEADER_BYTES - 1] ^= 1;
        assert!(plan(&bad_header).is_none());

        let mut bad_span = fixture();
        let rows = index(&mut bad_span);
        rows[2] += 4;
        update_crc(rows);
        assert!(plan(&bad_span).is_none());

        let mut bad_vli = fixture();
        let rows = index(&mut bad_vli);
        rows[2..4].copy_from_slice(&[0x80, 0]);
        update_crc(rows);
        assert!(plan(&bad_vli).is_none());

        let mut bad_index_size = fixture();
        let footer = bad_index_size.len() - FOOTER_BYTES;
        bad_index_size[footer + 4] = 6;
        let crc = crc32(&bad_index_size[footer + 4..footer + 10]);
        bad_index_size[footer..footer + 4].copy_from_slice(&crc.to_le_bytes());
        assert!(plan(&bad_index_size).is_none());

        let mut unsupported_check = fixture();
        unsupported_check[7] = 15;
        let crc = crc32(&unsupported_check[6..8]);
        unsupported_check[8..12].copy_from_slice(&crc.to_le_bytes());
        let footer = unsupported_check.len() - FOOTER_BYTES;
        unsupported_check[footer + 9] = 15;
        let crc = crc32(&unsupported_check[footer + 4..footer + 10]);
        unsupported_check[footer..footer + 4].copy_from_slice(&crc.to_le_bytes());
        assert!(plan(&unsupported_check).is_none());

        let mut other_filter = fixture();
        other_filter[STREAM_HEADER_BYTES + 2] = 0x22;
        update_crc(
            &mut other_filter[STREAM_HEADER_BYTES..STREAM_HEADER_BYTES + BLOCK_HEADER_BYTES],
        );
        assert!(plan(&other_filter).is_none());

        let concat = [fixture(), fixture()].concat();
        assert!(plan(&concat).is_none());
        let mut above_original_memlimit = fixture();
        above_original_memlimit[PROPERTY_AT] = 40;
        update_crc(
            &mut above_original_memlimit
                [STREAM_HEADER_BYTES..STREAM_HEADER_BYTES + BLOCK_HEADER_BYTES],
        );
        assert!(plan(&above_original_memlimit).is_none());
    }

    #[test]
    fn indexed_xz_stock_decoder_still_checks_claimed_size_and_original_check() {
        let mut wrong_size = fixture();
        let rows = index(&mut wrong_size);
        rows[3] -= 1;
        update_crc(rows);

        let mut wrong_check = fixture();
        assert_eq!(wrong_check[7], lzma_sys::LZMA_CHECK_CRC64 as u8);
        let last_check = wrong_check.len() - FOOTER_BYTES - INDEX_SIZE - 1;
        wrong_check[last_check] ^= 1;

        for archive in [wrong_size, wrong_check] {
            let patch = plan(&archive).unwrap();
            let mut decoder =
                SourceXzDecoder::new(patch.reader(Cursor::new(archive)), None).unwrap();
            assert!(decoder.read_to_end(&mut Vec::new()).is_err());
        }
    }
}
