//! Bounded, in-process tar.xz/tar.gz extraction for ordered repository effects.
//!
//! Generated repositories use ordered regular-file replacement and their own
//! shared decode limits, while BCR retains its stricter extraction policy.

use std::fs::File;
use std::fs::FileTimes;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use std::time::UNIX_EPOCH;

use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;
#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
use xz2::read::XzDecoder;
#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
use xz2::stream::CONCATENATED;
#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
use xz2::stream::Stream;

use super::repository_io::ArchiveMaterializationError;
use super::repository_io::source_service::SourceCounter;
use super::repository_io::source_service::SourceServiceScope;
use super::repository_io::source_service::{self};
use crate::runtime::dice::source_service::SourceBufferReservation;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
use crate::runtime::dice::source_service::SourceXzDecoder;

mod destination;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod indexed_xz;
use destination::ArchiveDestination;
use destination::PathDestination;
#[cfg(target_os = "linux")]
pub(super) use destination::RootedArchiveWrites;
#[cfg(target_os = "linux")]
use destination::RootedDestination;

const BLOCK: usize = 512;
// Regular payload, skipped entries, and EOF padding use the same
// bounded transfer buffer. GNU names have separate PATH_LIMIT storage.
const TRANSFER_CHUNK_BYTES: usize = 32 * 1024;
#[cfg(target_os = "linux")]
const REDUCED_TRANSFER_CHUNK_BYTES: usize = 8 * 1024;
#[cfg(target_os = "linux")]
const MIN_TRANSFER_CHUNK_BYTES: usize = 2 * 1024;

const fn parser_buffer_bytes(transfer_bytes: usize) -> usize {
    transfer_bytes + 2 * BLOCK
}

#[cfg(test)]
const PARSER_BUFFER_BYTES: usize = parser_buffer_bytes(TRANSFER_CHUNK_BYTES);

pub(super) struct ReplayTarParserPermit {
    transfer_bytes: usize,
    credit: SourceBufferReservation,
}

impl ReplayTarParserPermit {
    #[cfg(target_os = "linux")]
    fn try_preferred(
        scope: &Arc<SourceServiceScope>,
    ) -> Result<Option<Self>, source_service::SourceServiceError> {
        use source_service::SourceServiceError;

        for transfer_bytes in [TRANSFER_CHUNK_BYTES, REDUCED_TRANSFER_CHUNK_BYTES] {
            match scope.try_reserve_buffer(parser_buffer_bytes(transfer_bytes)) {
                Ok(credit) => {
                    return Ok(Some(Self {
                        transfer_bytes,
                        credit,
                    }));
                }
                Err(SourceServiceError::RetainedBytes { .. } | SourceServiceError::BufferLimit) => {
                }
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn try_reserve(
        scope: &Arc<SourceServiceScope>,
    ) -> Result<Self, source_service::SourceServiceError> {
        if let Some(permit) = Self::try_preferred(scope)? {
            return Ok(permit);
        }
        let transfer_bytes = MIN_TRANSFER_CHUNK_BYTES;
        let credit = scope.try_reserve_buffer(parser_buffer_bytes(transfer_bytes))?;
        Ok(Self {
            transfer_bytes,
            credit,
        })
    }

    fn reserve(
        scope: &Arc<SourceServiceScope>,
    ) -> Result<Self, source_service::SourceServiceError> {
        #[cfg(target_os = "linux")]
        if let Some(permit) = Self::try_preferred(scope)? {
            return Ok(permit);
        }
        #[cfg(target_os = "linux")]
        let transfer_bytes = MIN_TRANSFER_CHUNK_BYTES;
        #[cfg(not(target_os = "linux"))]
        let transfer_bytes = TRANSFER_CHUNK_BYTES;
        let credit = scope.reserve_buffer_at(
            parser_buffer_bytes(transfer_bytes),
            source_service::SourceBufferSite::GeneratedTarParser,
        )?;
        Ok(Self {
            transfer_bytes,
            credit,
        })
    }
}

pub(in crate::runtime) const CALL_DECODED_LIMIT: u64 = 512 * 1024 * 1024;
pub(in crate::runtime) const AGGREGATE_DECODED_LIMIT: u64 = 1024 * 1024 * 1024;
const HEADER_LIMIT: usize = 1024;
const PATH_LIMIT: usize = 256;
const COMPONENT_LIMIT: usize = 32;
const DESTINATION_TEXT_BYTES: usize = HEADER_LIMIT * PATH_LIMIT;
// The two packed arrays never grow after admission. Keep the existing local
// allowance for header paths, the pending GNU name and diagnostics. TAR
// transfer buffers, codec memory and rooted I/O are admitted separately.
#[cfg(any(target_os = "linux", test))]
pub(super) const DECODE_CONTROL: usize =
    DESTINATION_TEXT_BYTES + HEADER_LIMIT * std::mem::size_of::<DestinationSpan>() + 4096;

const _: () = {
    assert!(DESTINATION_TEXT_BYTES <= u32::MAX as usize);
    assert!(PATH_LIMIT <= u16::MAX as usize);
};

#[derive(Default)]
struct TarDestinations {
    names: Vec<u8>,
    sorted: Vec<DestinationSpan>,
}

struct DestinationSpan {
    start: u32,
    len: u16,
}

impl TarDestinations {
    fn record(&mut self, path: &str) -> Result<(), ArchiveMaterializationError> {
        let incoming = path.as_bytes();
        let index = match self.sorted.binary_search_by(|span| {
            let start = span.start as usize;
            self.names[start..start + usize::from(span.len)].cmp(incoming)
        }) {
            Ok(_) => {
                return Err(materialization(
                    "generated tar repeats a stripped destination",
                ));
            }
            Err(index) => index,
        };
        let limit = || materialization("generated tar destination storage limit");
        let start = self.names.len();
        if self.sorted.len() == HEADER_LIMIT
            || incoming.len() > PATH_LIMIT
            || start
                .checked_add(incoming.len())
                .is_none_or(|len| len > DESTINATION_TEXT_BYTES)
        {
            return Err(limit());
        }
        if self.sorted.capacity() == 0 {
            let mut sorted = Vec::new();
            let mut names = Vec::new();
            sorted
                .try_reserve_exact(HEADER_LIMIT)
                .map_err(|_| limit())?;
            names
                .try_reserve_exact(DESTINATION_TEXT_BYTES)
                .map_err(|_| limit())?;
            if sorted.capacity() != HEADER_LIMIT || names.capacity() != DESTINATION_TEXT_BYTES {
                return Err(limit());
            }
            self.sorted = sorted;
            self.names = names;
        }
        self.names.extend_from_slice(incoming);
        self.sorted.insert(
            index,
            DestinationSpan {
                start: start as u32,
                len: incoming.len() as u16,
            },
        );
        Ok(())
    }
}

// Shared decoder allocation ceiling, independent of archive identity.
#[cfg(any(
    test,
    not(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))
))]
const XZ_DECODER_MEMORY_LIMIT: u64 = 136 * 1024 * 1024;

#[derive(Clone, Copy)]
struct DecodeLimits {
    per_call: u64,
    aggregate: u64,
}

const GENERATED_DECODE_LIMITS: DecodeLimits = DecodeLimits {
    per_call: CALL_DECODED_LIMIT,
    aggregate: AGGREGATE_DECODED_LIMIT,
};

/// Apply one verified archive to an unpublished, caller-owned staging root.
///
/// The caller invokes this in source order, owns SHA-verified capture and root
/// publication, and discards the root on any error or cancellation. Decoded
/// accounting includes every physical header, payload, padding, end marker,
/// and trailing zero block; it is shared across the complete invocation.
pub(super) fn extract_selected_generated_archive(
    capture: &File,
    root: &Path,
    strip_prefix: &str,
    active: &dyn Fn() -> bool,
    aggregate_decoded: &mut u64,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<(), ArchiveMaterializationError> {
    extract_generated_archive(
        capture,
        root,
        strip_prefix,
        GeneratedRepositoryArchiveFormat::TarXz,
        active,
        aggregate_decoded,
        scope,
    )
}

pub(super) fn extract_generated_archive(
    capture: &File,
    root: &Path,
    strip_prefix: &str,
    format: GeneratedRepositoryArchiveFormat,
    active: &dyn Fn() -> bool,
    aggregate_decoded: &mut u64,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<(), ArchiveMaterializationError> {
    extract_with_format_and_limits(
        capture,
        root,
        strip_prefix,
        format,
        active,
        aggregate_decoded,
        GENERATED_DECODE_LIMITS,
        scope,
    )
}

#[cfg(test)]
fn extract_with_limits(
    capture: &File,
    root: &Path,
    strip_prefix: &str,
    active: &dyn Fn() -> bool,
    aggregate_decoded: &mut u64,
    limits: DecodeLimits,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<(), ArchiveMaterializationError> {
    extract_with_format_and_limits(
        capture,
        root,
        strip_prefix,
        GeneratedRepositoryArchiveFormat::TarXz,
        active,
        aggregate_decoded,
        limits,
        scope,
    )
}

fn extract_with_format_and_limits(
    capture: &File,
    root: &Path,
    strip_prefix: &str,
    format: GeneratedRepositoryArchiveFormat,
    active: &dyn Fn() -> bool,
    aggregate_decoded: &mut u64,
    limits: DecodeLimits,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<(), ArchiveMaterializationError> {
    extract_with_destination_and_limits(
        capture,
        &PathDestination(root),
        strip_prefix,
        format,
        active,
        aggregate_decoded,
        limits,
        scope,
        None,
    )
}

/// The optional length belongs to the same sealed and SHA-matched file.
pub(super) struct GeneratedArchiveCapture<'a> {
    file: &'a File,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pinned_bytes: Option<u64>,
}

impl<'a> From<&'a File> for GeneratedArchiveCapture<'a> {
    fn from(file: &'a File) -> Self {
        Self {
            file,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            pinned_bytes: None,
        }
    }
}

#[cfg(target_os = "linux")]
impl<'a> GeneratedArchiveCapture<'a> {
    pub(super) fn pinned(
        file: &'a File,
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        bytes: u64,
    ) -> Self {
        Self {
            file,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            pinned_bytes: Some(bytes),
        }
    }
}

/// The decoder and decoded-byte limits are shared with the legacy archive lane.
/// This entrypoint never interprets a display path as ambient Host authority.
/// The write observer sees regular-file opens and the completed descriptor after
/// metadata updates. Its observations are usable only after extraction succeeds.
#[cfg(target_os = "linux")]
#[allow(dead_code)] // Activated only with the complete general-workspace owner.
pub(super) fn extract_generated_archive_at<'a>(
    capture: impl Into<GeneratedArchiveCapture<'a>>,
    root: &super::repository_root_io::RootIo<'_>,
    strip_prefix: &str,
    format: GeneratedRepositoryArchiveFormat,
    active: &dyn Fn() -> bool,
    aggregate_decoded: &mut u64,
    scope: Option<&Arc<SourceServiceScope>>,
    writes: Option<&dyn RootedArchiveWrites>,
    record_decoded: Option<&mut dyn FnMut(&[u8])>,
) -> Result<(), ArchiveMaterializationError> {
    extract_with_destination_and_limits(
        capture,
        &RootedDestination::new(root, writes)?,
        strip_prefix,
        format,
        active,
        aggregate_decoded,
        GENERATED_DECODE_LIMITS,
        scope,
        record_decoded,
    )
}

#[cfg(target_os = "linux")]
pub(super) fn extract_replayed_archive_at(
    decoded: impl Read,
    root: &super::repository_root_io::RootIo<'_>,
    strip_prefix: &str,
    active: &dyn Fn() -> bool,
    aggregate_decoded: &mut u64,
    scope: Option<&Arc<SourceServiceScope>>,
    writes: Option<&dyn RootedArchiveWrites>,
    parser: Option<&ReplayTarParserPermit>,
) -> Result<(), ArchiveMaterializationError> {
    let root = RootedDestination::new(root, writes)?;
    check_extraction(
        &root,
        strip_prefix,
        active,
        *aggregate_decoded,
        GENERATED_DECODE_LIMITS,
    )?;
    extract_tar(
        decoded,
        &root,
        strip_prefix,
        active,
        aggregate_decoded,
        GENERATED_DECODE_LIMITS,
        scope,
        parser,
    )
}

fn extract_with_destination_and_limits<'a>(
    capture: impl Into<GeneratedArchiveCapture<'a>>,
    root: &dyn ArchiveDestination,
    strip_prefix: &str,
    format: GeneratedRepositoryArchiveFormat,
    active: &dyn Fn() -> bool,
    aggregate_decoded: &mut u64,
    limits: DecodeLimits,
    scope: Option<&Arc<SourceServiceScope>>,
    record_decoded: Option<&mut dyn FnMut(&[u8])>,
) -> Result<(), ArchiveMaterializationError> {
    check_extraction(root, strip_prefix, active, *aggregate_decoded, limits)?;

    let capture = capture.into();
    let reader = source_service::archive_reader(capture.file, "generated archive")
        .map_err(materialization)?;
    match format {
        GeneratedRepositoryArchiveFormat::TarXz => {
            // The stock decoder still checks the complete stream and every
            // original Check, including EOF after the Index and Footer.
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            {
                let remaining = limits.per_call.min(limits.aggregate - *aggregate_decoded);
                let overlay = capture.pinned_bytes.and_then(|length| {
                    indexed_xz::HeaderOverlay::from_verified_file(
                        capture.file,
                        length,
                        remaining,
                        active,
                    )
                });
                if capture.pinned_bytes.is_some() && !active() {
                    return Err(materialization("repository session is no longer active"));
                }
                if let Some(overlay) = overlay {
                    return extract_bounded_xz(
                        overlay.reader(reader),
                        root,
                        strip_prefix,
                        active,
                        aggregate_decoded,
                        limits,
                        scope,
                        record_decoded,
                    );
                }
                extract_bounded_xz(
                    reader,
                    root,
                    strip_prefix,
                    active,
                    aggregate_decoded,
                    limits,
                    scope,
                    record_decoded,
                )
            }
            #[cfg(not(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            )))]
            {
                let _decoder_credit =
                    source_service::decoder(scope, XZ_DECODER_MEMORY_LIMIT as usize)
                        .map_err(materialization)?;
                let stream = Stream::new_stream_decoder(XZ_DECODER_MEMORY_LIMIT, CONCATENATED)
                    .map_err(|error| {
                        materialization(format!("initializing bounded xz decoder: {error}"))
                    })?;
                extract_tar(
                    RecordedReader {
                        decoder: XzDecoder::new_stream(reader, stream),
                        record: record_decoded,
                    },
                    root,
                    strip_prefix,
                    active,
                    aggregate_decoded,
                    limits,
                    scope,
                    None,
                )
            }
        }
        GeneratedRepositoryArchiveFormat::TarGz => {
            let decoder = source_service::gzip_decoder(reader, scope).map_err(materialization)?;
            extract_tar(
                decoder,
                root,
                strip_prefix,
                active,
                aggregate_decoded,
                limits,
                scope,
                None,
            )
        }
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
fn extract_bounded_xz(
    reader: impl Read,
    root: &dyn ArchiveDestination,
    strip_prefix: &str,
    active: &dyn Fn() -> bool,
    aggregate_decoded: &mut u64,
    limits: DecodeLimits,
    scope: Option<&Arc<SourceServiceScope>>,
    record_decoded: Option<&mut dyn FnMut(&[u8])>,
) -> Result<(), ArchiveMaterializationError> {
    let mut initialization_refusal = None;
    let mut decoder = SourceXzDecoder::new_observed(reader, scope, &mut initialization_refusal)
        .map_err(|error| {
            let mut failure = materialization(format!("initializing bounded xz decoder: {error}"));
            failure.xz_library_retained = initialization_refusal;
            failure
        })?;
    extract_tar(
        RecordedReader {
            decoder: &mut decoder,
            record: record_decoded,
        },
        root,
        strip_prefix,
        active,
        aggregate_decoded,
        limits,
        scope,
        None,
    )
    .map_err(|mut failure| {
        failure.xz_library_retained = decoder.library_retained_refusal();
        failure
    })
}

fn check_extraction(
    root: &dyn ArchiveDestination,
    strip_prefix: &str,
    active: &dyn Fn() -> bool,
    aggregate_decoded: u64,
    limits: DecodeLimits,
) -> Result<(), ArchiveMaterializationError> {
    validate_strip_prefix(strip_prefix)?;
    root.validate_root()?;
    if aggregate_decoded > limits.aggregate {
        return Err(materialization(
            "generated archives exceed aggregate decoded limit",
        ));
    }
    if !active() {
        return Err(materialization("repository session is no longer active"));
    }
    Ok(())
}

struct RecordedReader<'a, R> {
    decoder: R,
    record: Option<&'a mut dyn FnMut(&[u8])>,
}

impl<R: Read> Read for RecordedReader<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let count = self.decoder.read(bytes)?;
        if count != 0
            && let Some(record) = &mut self.record
        {
            record(&bytes[..count]);
        }
        Ok(count)
    }
}

fn extract_tar(
    decoder: impl Read,
    root: &dyn ArchiveDestination,
    strip_prefix: &str,
    active: &dyn Fn() -> bool,
    aggregate_decoded: &mut u64,
    limits: DecodeLimits,
    scope: Option<&Arc<SourceServiceScope>>,
    parser: Option<&ReplayTarParserPermit>,
) -> Result<(), ArchiveMaterializationError> {
    let local_parser = if parser.is_none() {
        scope
            .map(ReplayTarParserPermit::reserve)
            .transpose()
            .map_err(|error| materialization(error.to_string()))?
    } else {
        None
    };
    let transfer_bytes = match parser.or(local_parser.as_ref()) {
        Some(parser) if scope.is_some_and(|scope| parser.credit.same_scope(scope)) => {
            parser.transfer_bytes
        }
        Some(_) => {
            return Err(materialization(
                source_service::SourceServiceError::ForeignScope.to_string(),
            ));
        }
        None => TRANSFER_CHUNK_BYTES,
    };
    let mut tar = BoundedTarReader::new(decoder, active, aggregate_decoded, limits, scope);
    let mut parse = |buffer: &mut [u8]| parse_tar(&mut tar, root, strip_prefix, buffer);
    match transfer_bytes {
        TRANSFER_CHUNK_BYTES => with_tar_buffer::<TRANSFER_CHUNK_BYTES>(&mut parse),
        #[cfg(target_os = "linux")]
        REDUCED_TRANSFER_CHUNK_BYTES => with_tar_buffer::<REDUCED_TRANSFER_CHUNK_BYTES>(&mut parse),
        #[cfg(target_os = "linux")]
        MIN_TRANSFER_CHUNK_BYTES => with_tar_buffer::<MIN_TRANSFER_CHUNK_BYTES>(&mut parse),
        _ => unreachable!("transfer capacity is selected by generated TAR admission"),
    }
}

// Keep each transfer array in its own frame. The selected credit pays for
// exactly this array plus the existing fixed TAR blocks.
#[inline(never)]
fn with_tar_buffer<const N: usize>(
    parse: &mut dyn FnMut(&mut [u8]) -> Result<(), ArchiveMaterializationError>,
) -> Result<(), ArchiveMaterializationError> {
    let mut buffer = [0u8; N];
    parse(&mut buffer)
}

fn parse_tar(
    tar: &mut BoundedTarReader<'_, impl Read>,
    root: &dyn ArchiveDestination,
    strip_prefix: &str,
    payload_buffer: &mut [u8],
) -> Result<(), ArchiveMaterializationError> {
    let active = tar.active;
    let mut physical_headers = 0usize;
    let mut pending_longname: Option<String> = None;
    let mut prefix_found = strip_prefix.is_empty();
    let mut seen_stripped_paths = TarDestinations::default();

    loop {
        let block = tar.block("reading generated tar header")?;
        if is_zero(&block) {
            if !is_zero(&tar.block("reading generated tar end block")?) {
                return Err(materialization("generated tar has only one zero end block"));
            }
            if pending_longname.is_some() {
                return Err(materialization("generated tar has an orphan GNU long name"));
            }
            tar.finish_zero_padding(payload_buffer)?;
            break;
        }
        physical_headers = physical_headers
            .checked_add(1)
            .filter(|count| *count <= HEADER_LIMIT)
            .ok_or_else(|| materialization("generated tar exceeds physical header limit"))?;
        validate_checksum(&block)?;
        let header = tar::Header::from_byte_slice(&block);
        let entry_type = header.entry_type();
        let size = header
            .size()
            .map_err(|error| materialization(format!("reading generated tar size: {error}")))?;

        if entry_type.is_gnu_longname() {
            if pending_longname.is_some() {
                return Err(materialization("generated tar has doubled GNU long names"));
            }
            // The payload may include one terminating NUL after a 256-byte path.
            if size == 0 || size > PATH_LIMIT as u64 + 1 {
                return Err(materialization(
                    "generated GNU long name exceeds path limit",
                ));
            }
            let mut bytes = [0u8; PATH_LIMIT + 1];
            tar.read_exact(&mut bytes[..size as usize], "reading GNU long name")?;
            tar.padding(size)?;
            let name = bytes[..size as usize]
                .strip_suffix(&[0])
                .unwrap_or(&bytes[..size as usize]);
            pending_longname = Some(validate_path_text(name)?.to_owned());
            continue;
        }
        let kind = if entry_type.is_file() {
            EntryKind::Regular
        } else if entry_type.is_dir() {
            EntryKind::Directory
        } else {
            // Includes PAX, GNU longlink/sparse, symlinks, hardlinks and nodes.
            return Err(materialization(
                "generated tar contains an unsupported entry type",
            ));
        };
        let mode = header
            .mode()
            .map_err(|error| materialization(format!("reading generated tar mode: {error}")))?;
        // Older writers can include the Unix file type in the mode field.
        // The header type governs extraction. Remove its redundant bits
        // before admitting permissions, leaving conflicting bits to refuse.
        let type_bits = match kind {
            EntryKind::Regular => 0o100000,
            EntryKind::Directory => 0o040000,
        };
        let mode = mode & !type_bits;
        if (kind == EntryKind::Regular && !matches!(mode, 0o640 | 0o644 | 0o664 | 0o755))
            || (kind == EntryKind::Directory && mode != 0o755)
        {
            return Err(materialization(
                "generated tar has an unsupported entry mode",
            ));
        }
        if kind == EntryKind::Directory && size != 0 {
            return Err(materialization("generated tar directory has a payload"));
        }
        if kind == EntryKind::Regular {
            tar.admit_payload(size)?;
        }
        let longname = pending_longname.take();
        let header_path;
        let raw_path = match longname.as_deref() {
            Some(path) => path,
            None => {
                header_path = header.path_bytes();
                validate_path_text(&header_path)?
            }
        };
        let Some(path) = normalize_path(raw_path, kind)? else {
            if kind != EntryKind::Directory {
                return Err(materialization("generated tar has an invalid root entry"));
            }
            tar.padding(size)?;
            continue;
        };
        let stripped = if strip_prefix.is_empty() {
            Some(path)
        } else if path == strip_prefix {
            if kind != EntryKind::Directory {
                return Err(materialization(
                    "generated tar strip prefix root is not a directory",
                ));
            }
            prefix_found = true;
            seen_stripped_paths.record("")?;
            None
        } else if let Some(suffix) = path
            .strip_prefix(strip_prefix)
            .and_then(|suffix| suffix.strip_prefix('/'))
        {
            prefix_found = true;
            Some(suffix)
        } else {
            None
        };
        if let Some(path) = stripped {
            seen_stripped_paths.record(path)?;
            match kind {
                EntryKind::Directory => root.ensure_directory(path)?,
                EntryKind::Regular => {
                    root.admit_file_size(size)?;
                    root.write_regular(path, active, &mut |output| {
                        tar.read_payload(size, Some((output, path)), payload_buffer)?;
                        output.flush().map_err(|error| {
                            materialization(format!("flushing generated file {path}: {error}"))
                        })?;
                        root.set_mode(path, output, mode | 0o400)?;
                        set_file_mtime(output, header, path)
                    })?;
                }
            }
        } else if kind == EntryKind::Regular {
            tar.read_payload(size, None, payload_buffer)?;
        }
        tar.padding(size)?;
    }
    if !prefix_found {
        return Err(materialization("generated tar strip prefix was not found"));
    }
    if !active() {
        return Err(materialization("repository session is no longer active"));
    }
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum EntryKind {
    Regular,
    Directory,
}

fn validate_strip_prefix(prefix: &str) -> Result<(), ArchiveMaterializationError> {
    if prefix.is_empty() {
        return Ok(());
    }
    if prefix.len() > PATH_LIMIT
        || prefix.starts_with('/')
        || prefix.ends_with('/')
        || prefix.contains('\\')
        || prefix.as_bytes().contains(&0)
    {
        return Err(materialization("generated tar has an invalid strip prefix"));
    }
    for (index, component) in prefix.split('/').enumerate() {
        if index >= COMPONENT_LIMIT || component.is_empty() || matches!(component, "." | "..") {
            return Err(materialization("generated tar has an invalid strip prefix"));
        }
    }
    Ok(())
}

fn validate_path_text(bytes: &[u8]) -> Result<&str, ArchiveMaterializationError> {
    if bytes.is_empty() || bytes.contains(&0) || bytes.contains(&b'\\') || bytes.len() > PATH_LIMIT
    {
        return Err(materialization("generated tar has an invalid path"));
    }
    std::str::from_utf8(bytes)
        .map_err(|_| materialization("generated tar path is not valid Unicode"))
}

fn normalize_path(
    path: &str,
    kind: EntryKind,
) -> Result<Option<&str>, ArchiveMaterializationError> {
    let mut path = path;
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    if kind == EntryKind::Directory {
        path = path.strip_suffix('/').unwrap_or(path);
    } else if path.ends_with('/') {
        return Err(materialization(
            "generated regular path has a trailing slash",
        ));
    }
    if path.is_empty() {
        return Ok(None);
    }
    if path.starts_with('/') {
        return Err(materialization("generated tar path is absolute"));
    }
    let mut components = 0usize;
    for component in path.split('/') {
        if component.is_empty() || matches!(component, "." | "..") {
            return Err(materialization("generated tar path is not normalized"));
        }
        components += 1;
    }
    if components > COMPONENT_LIMIT {
        return Err(materialization(
            "generated tar path exceeds component limit",
        ));
    }
    Ok(Some(path))
}

fn set_file_mtime(
    output: &File,
    header: &tar::Header,
    subject: &str,
) -> Result<(), ArchiveMaterializationError> {
    // An omitted legacy timestamp is an all-NUL field and denotes the epoch.
    let seconds = if header.as_old().mtime == [0; 12] {
        0
    } else {
        header
            .mtime()
            .map_err(|error| materialization(format!("reading generated tar mtime: {error}")))?
    };
    let modified = UNIX_EPOCH
        .checked_add(Duration::from_secs(seconds))
        .ok_or_else(|| materialization("generated tar mtime is out of range"))?;
    output
        .set_times(FileTimes::new().set_modified(modified))
        .map_err(|error| materialization(format!("setting generated mtime for {subject}: {error}")))
}

fn validate_checksum(block: &[u8; BLOCK]) -> Result<(), ArchiveMaterializationError> {
    let header = tar::Header::from_byte_slice(block);
    let expected = header
        .cksum()
        .map_err(|error| materialization(format!("reading generated tar checksum: {error}")))?;
    let actual = block[..148]
        .iter()
        .chain([b' '; 8].iter())
        .chain(block[156..].iter())
        .map(|byte| u32::from(*byte))
        .sum::<u32>();
    if expected != actual {
        return Err(materialization("generated tar header checksum mismatch"));
    }
    Ok(())
}

fn is_zero(block: &[u8; BLOCK]) -> bool {
    block.iter().all(|byte| *byte == 0)
}

struct BoundedTarReader<'a, R> {
    reader: R,
    active: &'a dyn Fn() -> bool,
    scope: Option<&'a Arc<SourceServiceScope>>,
    call_decoded: u64,
    aggregate_decoded: &'a mut u64,
    limits: DecodeLimits,
}

impl<'a, R: Read> BoundedTarReader<'a, R> {
    fn new(
        reader: R,
        active: &'a dyn Fn() -> bool,
        aggregate_decoded: &'a mut u64,
        limits: DecodeLimits,
        scope: Option<&'a Arc<SourceServiceScope>>,
    ) -> Self {
        Self {
            reader,
            active,
            scope,
            call_decoded: 0,
            aggregate_decoded,
            limits,
        }
    }

    fn block(&mut self, operation: &str) -> Result<[u8; BLOCK], ArchiveMaterializationError> {
        let mut block = [0; BLOCK];
        self.read_exact(&mut block, operation)?;
        Ok(block)
    }

    fn read_exact(
        &mut self,
        mut bytes: &mut [u8],
        operation: &str,
    ) -> Result<(), ArchiveMaterializationError> {
        while !bytes.is_empty() {
            let allowed = self.allowed(bytes.len().min(TRANSFER_CHUNK_BYTES))?;
            if allowed == 0 {
                return Err(self.limit_error());
            }
            let count = source_service::read_counted(
                &mut self.reader,
                &mut bytes[..allowed],
                self.active,
                self.scope,
                SourceCounter::DecodedBytes,
            )
            .map_err(|error| materialization(format!("{operation}: {error}")))?;
            if count == 0 {
                return Err(materialization(format!(
                    "{operation}: unexpected end of stream"
                )));
            }
            self.account(count as u64);
            bytes = &mut bytes[count..];
        }
        Ok(())
    }

    fn read_payload(
        &mut self,
        mut remaining: u64,
        mut destination: Option<(&mut File, &str)>,
        buffer: &mut [u8],
    ) -> Result<(), ArchiveMaterializationError> {
        while remaining != 0 {
            let length = buffer.len().min(remaining as usize);
            self.read_exact(&mut buffer[..length], "reading generated tar payload")?;
            if let Some((output, path)) = destination.as_mut() {
                source_service::write_counted(*output, &buffer[..length], self.active, self.scope)
                    .map_err(|error| {
                        materialization(format!("writing generated file {path}: {error}"))
                    })?;
            }
            remaining -= length as u64;
        }
        Ok(())
    }

    fn padding(&mut self, size: u64) -> Result<(), ArchiveMaterializationError> {
        let padding = (BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64;
        let mut bytes = [0u8; BLOCK];
        self.read_exact(
            &mut bytes[..padding as usize],
            "reading generated tar padding",
        )
    }

    fn admit_payload(&self, size: u64) -> Result<(), ArchiveMaterializationError> {
        let padding = (BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64;
        let payload = size.checked_add(padding).ok_or_else(|| {
            materialization("generated tar payload size overflows decoded accounting")
        })?;
        if payload > self.limits.per_call.saturating_sub(self.call_decoded) {
            return Err(materialization(
                "generated tar exceeds per-call decoded limit",
            ));
        }
        if payload
            > self
                .limits
                .aggregate
                .saturating_sub(*self.aggregate_decoded)
        {
            return Err(materialization(
                "generated archives exceed aggregate decoded limit",
            ));
        }
        Ok(())
    }

    fn finish_zero_padding(
        &mut self,
        buffer: &mut [u8],
    ) -> Result<(), ArchiveMaterializationError> {
        loop {
            let allowed = self.allowed(buffer.len())?;
            if allowed == 0 {
                // At the exact cap, distinguish a valid EOF from one extra
                // decoded byte. The probe itself is never retained or written.
                let mut extra = [0u8; 1];
                return match source_service::read_counted(
                    &mut self.reader,
                    &mut extra,
                    self.active,
                    self.scope,
                    SourceCounter::DecodedBytes,
                ) {
                    Ok(0) => Ok(()),
                    Ok(_) => Err(self.limit_error()),
                    Err(error) => Err(materialization(format!(
                        "finishing generated compressed stream: {error}"
                    ))),
                };
            }
            let count = source_service::read_counted(
                &mut self.reader,
                &mut buffer[..allowed],
                self.active,
                self.scope,
                SourceCounter::DecodedBytes,
            )
            .map_err(|error| {
                materialization(format!("finishing generated compressed stream: {error}"))
            })?;
            if count == 0 {
                return Ok(());
            }
            self.account(count as u64);
            if buffer[..count].iter().any(|byte| *byte != 0) {
                return Err(materialization("generated tar has nonzero trailing data"));
            }
        }
    }

    fn allowed(&self, desired: usize) -> Result<usize, ArchiveMaterializationError> {
        if !(self.active)() {
            return Err(materialization("repository session is no longer active"));
        }
        let call_remaining = self.limits.per_call.saturating_sub(self.call_decoded);
        let aggregate_remaining = self
            .limits
            .aggregate
            .saturating_sub(*self.aggregate_decoded);
        Ok(desired
            .min(call_remaining as usize)
            .min(aggregate_remaining as usize))
    }

    fn account(&mut self, count: u64) {
        self.call_decoded += count;
        *self.aggregate_decoded += count;
    }

    fn limit_error(&self) -> ArchiveMaterializationError {
        if self.call_decoded >= self.limits.per_call {
            materialization("generated tar exceeds per-call decoded limit")
        } else {
            materialization("generated archives exceed aggregate decoded limit")
        }
    }
}

fn materialization(message: impl Into<String>) -> ArchiveMaterializationError {
    ArchiveMaterializationError::materialization(message)
}

#[cfg(test)]
#[path = "tests/repository_generated_archive_tests.rs"]
mod tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "repository_generated_archive/rooted_tests.rs"]
mod rooted_tests;

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "repository_generated_archive_xz_accounting_tests.rs"]
mod xz_accounting_tests;

#[cfg(test)]
#[path = "repository_generated_archive_high_level_xz_tests.rs"]
mod high_level_xz_tests;
