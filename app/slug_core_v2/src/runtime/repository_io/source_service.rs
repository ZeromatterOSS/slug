//! Diagnostic source accounting; none of these helpers mints source authority.
use std::fs::File;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::io::{self};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
use std::sync::Arc;

use flate2::bufread::MultiGzDecoder;

use crate::runtime::dice::source_service::SourceBufferReservation;
pub(in crate::runtime) use crate::runtime::dice::source_service::SourceBufferSite;
pub(in crate::runtime) use crate::runtime::dice::source_service::SourceBufferUnit;
pub(in crate::runtime) use crate::runtime::dice::source_service::SourceCounter;
use crate::runtime::dice::source_service::SourceDecoderReservation;
pub(in crate::runtime) use crate::runtime::dice::source_service::SourceServiceError;
pub(in crate::runtime) use crate::runtime::dice::source_service::SourceServiceScope;

pub(in crate::runtime) fn check_identity(
    installed: Option<&Arc<SourceServiceScope>>,
    supplied: Option<&Arc<SourceServiceScope>>,
) -> Result<(), SourceServiceError> {
    match (installed, supplied) {
        (None, None) => Ok(()),
        (Some(a), Some(b)) if Arc::ptr_eq(a, b) => a.check(),
        _ => Err(SourceServiceError::ForeignScope),
    }
}

pub(in crate::runtime) fn check(scope: Option<&Arc<SourceServiceScope>>) -> Result<(), String> {
    scope.map_or(Ok(()), |s| s.check().map_err(|e| e.to_string()))
}

pub(in crate::runtime) fn charge(
    scope: Option<&Arc<SourceServiceScope>>,
    counter: SourceCounter,
    bytes: u64,
) -> Result<(), String> {
    scope.map_or(Ok(()), |s| {
        s.charge(counter, bytes).map_err(|e| e.to_string())
    })
}

#[cfg_attr(
    all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"),
    track_caller
)]
pub(in crate::runtime) fn buffer(
    scope: Option<&Arc<SourceServiceScope>>,
    bytes: usize,
) -> Result<Option<SourceBufferReservation>, String> {
    buffer_at(scope, bytes, SourceBufferSite::SharedIoBuffer)
}

#[cfg_attr(
    all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"),
    track_caller
)]
pub(in crate::runtime) fn buffer_at(
    scope: Option<&Arc<SourceServiceScope>>,
    bytes: usize,
    site: SourceBufferSite,
) -> Result<Option<SourceBufferReservation>, String> {
    match scope {
        Some(scope) => scope
            .reserve_buffer_at(bytes, site)
            .map(Some)
            .map_err(|error| error.to_string()),
        None => Ok(None),
    }
}

/// Reserve codec allocation before constructing a decoder. The token owns the
/// scope and stays live until the decoder has been dropped on every exit.
#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
pub(in crate::runtime) fn decoder(
    scope: Option<&Arc<SourceServiceScope>>,
    bytes: usize,
) -> Result<Option<SourceDecoderReservation>, String> {
    scope
        .map(|s| s.reserve_decoder(bytes).map_err(|e| e.to_string()))
        .transpose()
}

/// Start a decoder at byte zero of an already verified regular file.
pub(in crate::runtime) fn archive_reader<'a>(
    capture: &'a File,
    #[cfg_attr(unix, allow(unused_variables))] subject: &str,
) -> Result<impl Read + use<'a>, String> {
    #[cfg(unix)]
    {
        Ok(ArchiveCursor { capture, offset: 0 })
    }
    #[cfg(not(unix))]
    {
        use std::io::Seek;

        let mut file = capture
            .try_clone()
            .map_err(|error| format!("opening verified {subject}: {error}"))?;
        file.rewind()
            .map_err(|error| format!("seeking verified {subject}: {error}"))?;
        Ok(file)
    }
}

#[cfg(unix)]
struct ArchiveCursor<'a> {
    capture: &'a File,
    offset: u64,
}

#[cfg(unix)]
impl Read for ArchiveCursor<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = self.capture.read_at(output, self.offset)?;
        self.offset = self
            .offset
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::other("archive input offset overflow"))?;
        Ok(count)
    }
}

// flate2 1.1.9 retains one member header with three fields capped at 65,535
// bytes each. Include Vec growth and the explicit compressed input buffer.
const GZIP_INPUT_BYTES: usize = 8 * 1024;
const GZIP_HEADER_BYTES: usize = 256 * 1024;
#[cfg_attr(
    all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ),
    track_caller
)]
pub(in crate::runtime) fn gzip_decoder<R: Read>(
    input: R,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<impl Read + use<R>, String> {
    // The constructor can read and allocate while parsing the first header.
    let header = buffer(scope, GZIP_HEADER_BYTES)?;
    let credit = match scope {
        Some(scope) => Some(
            scope
                .reserve_gzip_decoder()
                .map_err(|error| error.to_string())?,
        ),
        None => None,
    };
    Ok(ScopedGzipDecoder {
        stream: MultiGzDecoder::new(BufReader::with_capacity(GZIP_INPUT_BYTES, input)),
        _header: header,
        _decoder: credit,
    })
}

struct ScopedGzipDecoder<R: Read> {
    // Drop the codec and its header before releasing either charge.
    stream: MultiGzDecoder<BufReader<R>>,
    _header: Option<SourceBufferReservation>,
    _decoder: Option<SourceDecoderReservation>,
}

impl<R: Read> Read for ScopedGzipDecoder<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.stream.read(output)
    }
}

#[cfg(test)]
mod gzip_tests {
    use std::time::Duration;
    use std::time::Instant;

    use flate2::Compression;
    use flate2::GzBuilder;

    use super::*;
    use crate::runtime::dice::source_service::SourceServiceLimits;

    const GZIP_DECODER_BYTES: usize = SourceServiceScope::GZIP_DECODER_BYTES;

    fn scope(buffer_bytes: usize, decoder_bytes: usize) -> Arc<SourceServiceScope> {
        let deadline = Instant::now() + Duration::from_secs(5);
        SourceServiceScope::new_for_test(
            slug_workspace_v2::NormalizedAbsolutePath::new("/workspace").unwrap(),
            deadline,
            deadline + Duration::from_secs(1),
            SourceServiceLimits {
                live_buffer_bytes: buffer_bytes,
                live_decoder_bytes: decoder_bytes,
                ..SourceServiceLimits::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn gzip_member_validation_keeps_credits_until_drop() {
        let mut member = GzBuilder::new()
            .extra(vec![42; 65_535])
            .filename(vec![b'f'; 65_535])
            .comment(vec![b'c'; 65_535])
            .write(Vec::new(), Compression::fast());
        member.write_all(b"payload").unwrap();
        let member = member.finish().unwrap();
        let mut gzip = member.clone();
        gzip.extend(&member);

        let scope = scope(GZIP_HEADER_BYTES, GZIP_DECODER_BYTES);
        let mut decoder = gzip_decoder(gzip.as_slice(), Some(&scope)).unwrap();
        let mut output = Vec::new();
        decoder.read_to_end(&mut output).unwrap();
        assert_eq!(output, b"payloadpayload");
        assert_eq!(scope.snapshot().live_buffer_bytes, GZIP_HEADER_BYTES);
        assert_eq!(scope.snapshot().live_decoder_bytes, GZIP_DECODER_BYTES);
        drop(decoder);
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        assert_eq!(scope.snapshot().live_decoder_bytes, 0);

        let footer = gzip.len() - 8;
        gzip[footer] ^= 1;
        let mut decoder = gzip_decoder(gzip.as_slice(), Some(&scope)).unwrap();
        assert!(decoder.read_to_end(&mut Vec::new()).is_err());
        drop(decoder);
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        assert_eq!(scope.snapshot().live_decoder_bytes, 0);
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    #[test]
    fn gzip_native_debit_and_site_respect_exact_bank() {
        use crate::runtime::dice::source_service::InstalledCommandClock;
        use crate::runtime::dice::source_service::RetainedSourceReservationSite;
        use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
        use crate::runtime::repository_physical_root::RepositoryRootResources;

        struct Unreadable;
        impl Read for Unreadable {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("gzip header read before native admission");
            }
        }

        const BANK: usize = 1024 * 1024;
        const DECODER: usize = 49_280 + std::mem::size_of::<SourceDecoderReservation>();
        const HEADER: usize = GZIP_HEADER_BYTES + std::mem::size_of::<SourceBufferReservation>();
        for extra in [0, 1] {
            let bank = RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(BANK, 1, 4096).unwrap(),
            )
            .unwrap();
            let limits = SourceServiceLimits::default();
            let scope = SourceServiceScope::new_installed_command(
                slug_workspace_v2::NormalizedAbsolutePath::new("/workspace").unwrap(),
                limits,
                limits.into(),
                bank.clone(),
                InstalledCommandClock::BootstrapConfiguredGraph,
            )
            .unwrap();
            let baseline = bank.snapshot().retained_bytes;
            let hold = bank
                .reserve(BANK - baseline - HEADER - DECODER + extra, 0, 0)
                .unwrap();
            if extra == 0 {
                let mut encoder = GzBuilder::new().write(Vec::new(), Compression::fast());
                encoder.write_all(b"gzip").unwrap();
                let input = encoder.finish().unwrap();
                let mut decoder = gzip_decoder(input.as_slice(), Some(&scope)).unwrap();
                assert_eq!(bank.snapshot().retained_bytes, BANK);
                assert_eq!(scope.snapshot().live_decoder_bytes, GZIP_DECODER_BYTES);
                let mut output = Vec::new();
                decoder.read_to_end(&mut output).unwrap();
                assert_eq!(output, b"gzip");
                drop(decoder);
                assert_eq!(scope.first_error(), None);
            } else {
                let caller = line!() + 1;
                assert!(gzip_decoder(Unreadable, Some(&scope)).is_err());
                let refusal = SourceServiceError::RetainedBytes {
                    used: (BANK - DECODER + 1) as u64,
                    requested: DECODER as u64,
                    limit: BANK as u64,
                };
                assert_eq!(scope.first_error(), Some(refusal));
                let (site, location) = scope.retained_reservation_site(&refusal).unwrap();
                assert_eq!(site, RetainedSourceReservationSite::GzipDecoder);
                assert_eq!(location.file(), file!());
                assert_eq!(location.line(), caller);
                assert_eq!(
                    scope.retained_reservation_site(&SourceServiceError::Cancelled),
                    None
                );
            }
            assert_eq!(scope.snapshot().live_buffer_bytes, 0);
            assert_eq!(scope.snapshot().live_decoder_bytes, 0);
            drop(hold);
            assert_eq!(bank.snapshot().retained_bytes, baseline);
        }
    }

    #[test]
    fn gzip_denied_credits_prevent_header_reads() {
        struct Unreadable;
        impl Read for Unreadable {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("gzip header read before admission");
            }
        }

        for (buf, codec) in [
            (GZIP_HEADER_BYTES - 1, GZIP_DECODER_BYTES),
            (GZIP_HEADER_BYTES, GZIP_DECODER_BYTES - 1),
        ] {
            let scope = scope(buf, codec);
            assert!(gzip_decoder(Unreadable, Some(&scope)).is_err());
            assert_eq!(scope.snapshot().live_buffer_bytes, 0);
            assert_eq!(scope.snapshot().live_decoder_bytes, 0);
        }
    }
}

/// Bound the decoder request BEFORE read. At the exact service cap only a
/// fixed one-byte EOF probe is allowed; overflow poisons and is never output.
pub(in crate::runtime) fn read_counted(
    reader: &mut impl Read,
    bytes: &mut [u8],
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
    counter: SourceCounter,
) -> io::Result<usize> {
    if scope.is_none() {
        return reader.read(bytes);
    }
    let operational = |e: String| io::Error::other(e);
    if !active() {
        return Err(operational("repository session is no longer active".into()));
    }
    check(scope).map_err(operational)?;
    if bytes.is_empty() {
        return Ok(0);
    }
    let allowed = match scope {
        Some(s) => bytes.len().min(
            usize::try_from(
                s.remaining(counter)
                    .map_err(|e| operational(e.to_string()))?,
            )
            .unwrap_or(usize::MAX),
        ),
        None => bytes.len(),
    };
    if allowed == 0 {
        let mut probe = [0; 1];
        let n = reader.read(&mut probe)?;
        if n != 0 {
            let s = scope.expect("only a scoped counter can exhaust here");
            return Err(operational(
                s.poison(SourceServiceError::Limit(counter)).to_string(),
            ));
        }
        check(scope).map_err(operational)?;
        if !active() {
            return Err(operational("repository session is no longer active".into()));
        }
        return Ok(0);
    }
    let count = reader.read(&mut bytes[..allowed])?;
    charge(scope, counter, count as u64).map_err(operational)?;
    if !active() {
        return Err(operational("repository session is no longer active".into()));
    }
    Ok(count)
}

pub(in crate::runtime) fn write_counted(
    output: &mut impl Write,
    bytes: &[u8],
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> io::Result<()> {
    if scope.is_none() {
        return output.write_all(bytes);
    }
    if !active() {
        return Err(io::Error::other("repository session is no longer active"));
    }
    charge(scope, SourceCounter::WrittenBytes, bytes.len() as u64).map_err(io::Error::other)?;
    output.write_all(bytes)?;
    check(scope).map_err(io::Error::other)?;
    if !active() {
        return Err(io::Error::other("repository session is no longer active"));
    }
    Ok(())
}

pub(in crate::runtime) fn copy_counted(
    input: &mut impl Read,
    output: &mut impl Write,
    limit: u64,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> io::Result<u64> {
    let _credit = buffer(scope, 64 * 1024).map_err(io::Error::other)?;
    let mut buffer = [0; 64 * 1024];
    let mut total = 0u64;
    loop {
        if !active() {
            return Err(io::Error::other("repository session is no longer active"));
        }
        check(scope).map_err(io::Error::other)?;
        let allowed = buffer
            .len()
            .min(usize::try_from(limit - total).unwrap_or(usize::MAX));
        if allowed == 0 {
            let mut probe = [0; 1];
            return match input.read(&mut probe)? {
                0 => Ok(total),
                _ => Err(io::Error::other("verified copy exceeds size limit")),
            };
        }
        let n = input.read(&mut buffer[..allowed])?;
        if n == 0 {
            check(scope).map_err(io::Error::other)?;
            return Ok(total);
        }
        write_counted(output, &buffer[..n], active, scope)?;
        total += n as u64;
    }
}
