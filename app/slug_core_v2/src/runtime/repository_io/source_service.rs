//! Diagnostic source accounting; none of these helpers mints source authority.
use std::fs::File;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Chain;
use std::io::Cursor;
use std::io::Read;
use std::io::Write;
use std::io::{self};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
use std::sync::Arc;

use flate2::Crc;
use flate2::bufread::GzDecoder;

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

// Archive callers supply verified regular-file readers and never expose gzip
// metadata. Keep the compressed input buffer, and validate optional fields
// directly in its borrowed windows.
const GZIP_INPUT_BYTES: usize = 8 * 1024;
const GZIP_MAX_OPTIONAL_FIELD: usize = u16::MAX as usize;
const GZIP_PLAIN_HEADER: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];

type GzipMember<R> = GzDecoder<Chain<Cursor<[u8; 10]>, BufReader<R>>>;

enum GzipState<R: Read> {
    Member(GzipMember<R>),
    Error(io::Error),
    End,
}

const fn gzip_buffer_bytes<R: Read>() -> usize {
    // The state includes the inline decoder and synthetic header. The
    // original header scan uses a CRC, ten fixed bytes and one two-byte word.
    GZIP_INPUT_BYTES + std::mem::size_of::<GzipState<R>>() + std::mem::size_of::<Option<Crc>>() + 12
}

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
    let input_credit = buffer_at(scope, gzip_buffer_bytes::<R>(), SourceBufferSite::GzipInput)?;
    let decoder_credit = match scope {
        Some(scope) => Some(
            scope
                .reserve_gzip_decoder()
                .map_err(|error| error.to_string())?,
        ),
        None => None,
    };
    Ok(ScopedGzipDecoder {
        state: start_gzip_member(BufReader::with_capacity(GZIP_INPUT_BYTES, input)),
        _input: input_credit,
        _decoder: decoder_credit,
    })
}

struct ScopedGzipDecoder<R: Read> {
    // Drop the input and codec before releasing the associated charges.
    state: GzipState<R>,
    _input: Option<SourceBufferReservation>,
    _decoder: Option<SourceDecoderReservation>,
}

fn start_gzip_member<R: Read>(mut input: BufReader<R>) -> GzipState<R> {
    match discard_gzip_header(&mut input) {
        // flate2 authenticates the actual body, CRC32 and ISIZE. The synthetic
        // header supplies only the same DEFLATE mode, with no retained metadata.
        Ok(()) => GzipState::Member(GzDecoder::new(Cursor::new(GZIP_PLAIN_HEADER).chain(input))),
        Err(error) => GzipState::Error(error),
    }
}

fn discard_gzip_header(input: &mut impl BufRead) -> io::Result<()> {
    let mut fixed = [0u8; 10];
    gzip_read_exact(input, &mut fixed)?;
    let flags = fixed[3];
    if fixed[..3] != GZIP_PLAIN_HEADER[..3] || flags & 0xe0 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid gzip header",
        ));
    }
    let mut crc = (flags & 0x02 != 0).then(Crc::new);
    if let Some(crc) = &mut crc {
        crc.update(&fixed);
    }
    let mut word = [0u8; 2];
    if flags & 0x04 != 0 {
        gzip_read_exact(input, &mut word)?;
        if let Some(crc) = &mut crc {
            crc.update(&word);
        }
        discard_gzip_field(input, u16::from_le_bytes(word) as usize, false, &mut crc)?;
    }
    for flag in [0x08, 0x10] {
        if flags & flag != 0 {
            discard_gzip_field(input, GZIP_MAX_OPTIONAL_FIELD, true, &mut crc)?;
        }
    }
    if let Some(crc) = crc {
        gzip_read_exact(input, &mut word)?;
        if u16::from_le_bytes(word) != crc.sum() as u16 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "corrupt gzip stream does not have a matching checksum",
            ));
        }
    }
    Ok(())
}

fn gzip_read_exact(input: &mut impl Read, bytes: &mut [u8]) -> io::Result<()> {
    // Preserve flate2's EOF diagnostic for an incomplete header.
    input.read_exact(bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            io::ErrorKind::UnexpectedEof.into()
        } else {
            error
        }
    })
}

fn discard_gzip_field(
    input: &mut impl BufRead,
    mut remaining: usize,
    nul_terminated: bool,
    crc: &mut Option<Crc>,
) -> io::Result<()> {
    while remaining != 0 || nul_terminated {
        let bytes = match input.fill_buf() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if bytes.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let bytes = &bytes[..bytes.len().min(remaining + usize::from(nul_terminated))];
        let end = nul_terminated
            .then(|| bytes.iter().position(|&byte| byte == 0))
            .flatten();
        if end.is_none() && bytes.len() > remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "gzip header field too long",
            ));
        }
        let consume = end.map_or(bytes.len(), |position| position + 1);
        if let Some(crc) = crc {
            crc.update(&bytes[..consume]);
        }
        input.consume(consume);
        if end.is_some() {
            return Ok(());
        }
        remaining -= consume;
    }
    Ok(())
}

impl<R: Read> Read for ScopedGzipDecoder<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        loop {
            match &mut self.state {
                GzipState::Member(member) => {
                    let count = match member.read(output) {
                        Ok(count) => count,
                        Err(error) => {
                            if !matches!(
                                error.kind(),
                                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                            ) {
                                self.state = GzipState::End;
                            }
                            return Err(error);
                        }
                    };
                    if count != 0 || output.is_empty() {
                        return Ok(count);
                    }
                    // Only a completed member may accept raw EOF. An
                    // incomplete next header is still an error.
                    if member.get_mut().get_mut().1.fill_buf()?.is_empty() {
                        self.state = GzipState::End;
                        return Ok(0);
                    }
                }
                GzipState::Error(_) => {
                    let GzipState::Error(error) =
                        std::mem::replace(&mut self.state, GzipState::End)
                    else {
                        unreachable!()
                    };
                    return Err(error);
                }
                GzipState::End => return Ok(0),
            }
            let GzipState::Member(member) = std::mem::replace(&mut self.state, GzipState::End)
            else {
                unreachable!()
            };
            let (_, input) = member.into_inner().into_inner();
            self.state = start_gzip_member(input);
        }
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

    fn member_with_maximum_header() -> (Vec<u8>, usize) {
        let mut member = GzBuilder::new()
            .extra(vec![42; GZIP_MAX_OPTIONAL_FIELD])
            .filename(vec![b'f'; GZIP_MAX_OPTIONAL_FIELD])
            .comment(vec![b'c'; GZIP_MAX_OPTIONAL_FIELD])
            .write(Vec::new(), Compression::fast());
        member.write_all(b"payload").unwrap();
        let mut member = member.finish().unwrap();
        let crc_at = 10 + 2 + 3 * GZIP_MAX_OPTIONAL_FIELD + 2;
        member[3] |= 0x02;
        let mut crc = Crc::new();
        crc.update(&member[..crc_at]);
        member.splice(crc_at..crc_at, (crc.sum() as u16).to_le_bytes());
        (member, crc_at)
    }

    #[test]
    fn gzip_member_validation_keeps_credits_until_drop() {
        let (member, header_crc) = member_with_maximum_header();
        let mut gzip = member.clone();
        gzip.extend(&member);

        let buffer_bytes = gzip_buffer_bytes::<&[u8]>();
        let scope = scope(buffer_bytes, GZIP_DECODER_BYTES);
        let mut decoder = gzip_decoder(gzip.as_slice(), Some(&scope)).unwrap();
        let mut output = Vec::new();
        decoder.read_to_end(&mut output).unwrap();
        assert_eq!(output, b"payloadpayload");
        assert_eq!(scope.snapshot().live_buffer_bytes, buffer_bytes);
        assert_eq!(scope.snapshot().live_decoder_bytes, GZIP_DECODER_BYTES);
        drop(decoder);
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        assert_eq!(scope.snapshot().live_decoder_bytes, 0);

        for corrupt in [member.len() + header_crc, gzip.len() - 8, gzip.len() - 4] {
            gzip[corrupt] ^= 1;
            let mut decoder = gzip_decoder(gzip.as_slice(), Some(&scope)).unwrap();
            assert!(decoder.read_to_end(&mut Vec::new()).is_err());
            drop(decoder);
            assert_eq!(scope.snapshot().live_buffer_bytes, 0);
            assert_eq!(scope.snapshot().live_decoder_bytes, 0);
            gzip[corrupt] ^= 1;
        }
        let mut decoder = gzip_decoder(&gzip[..gzip.len() - 1], Some(&scope)).unwrap();
        assert_eq!(
            decoder.read_to_end(&mut Vec::new()).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn gzip_member_boundaries_keep_empty_interrupted_and_trailing_semantics() {
        struct InterruptedOnce<R> {
            input: R,
            interrupt: bool,
        }
        impl<R: Read> Read for InterruptedOnce<R> {
            fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
                self.interrupt = !self.interrupt;
                if self.interrupt {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let count = output.len().min(1024);
                self.input.read(&mut output[..count])
            }
        }

        let mut decoder = gzip_decoder(&[][..], None).unwrap();
        assert_eq!(
            decoder.read(&mut []).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        let limit = GZIP_MAX_OPTIONAL_FIELD + 1;
        for builder in [
            GzBuilder::new().filename(vec![b'x'; limit]),
            GzBuilder::new().comment(vec![b'x'; limit]),
        ] {
            let data = builder
                .write(Vec::new(), Compression::fast())
                .finish()
                .unwrap();
            let mut decoder = gzip_decoder(data.as_slice(), None).unwrap();
            assert_eq!(
                decoder.read_to_end(&mut Vec::new()).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }

        let empty = GzBuilder::new()
            .write(Vec::new(), Compression::fast())
            .finish()
            .unwrap();
        let (member, _) = member_with_maximum_header();
        let stream = [empty.as_slice(), member.as_slice(), empty.as_slice()].concat();
        let mut reader = gzip_decoder(
            InterruptedOnce {
                input: stream.as_slice(),
                interrupt: false,
            },
            None,
        )
        .unwrap();
        assert_eq!(reader.read(&mut []).unwrap(), 0);
        let mut output = Vec::new();
        reader.read_to_end(&mut output).unwrap();
        assert_eq!(output, b"payload");
        drop(reader);

        let mut trailing = stream;
        trailing.push(0);
        let mut decoder = gzip_decoder(trailing.as_slice(), None).unwrap();
        assert_eq!(
            decoder.read_to_end(&mut Vec::new()).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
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

        struct AdmissionInput<'a>(Option<&'a [u8]>);
        impl Read for AdmissionInput<'_> {
            fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
                self.0
                    .as_mut()
                    .expect("gzip header read before native admission")
                    .read(output)
            }
        }

        const BANK: usize = 1024 * 1024;
        const DECODER: usize = 49_280 + std::mem::size_of::<SourceDecoderReservation>();
        const INPUT: usize = gzip_buffer_bytes::<AdmissionInput<'static>>()
            + std::mem::size_of::<SourceBufferReservation>();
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
                .reserve(BANK - baseline - INPUT - DECODER + extra, 0, 0)
                .unwrap();
            if extra == 0 {
                let mut encoder = GzBuilder::new().write(Vec::new(), Compression::fast());
                encoder.write_all(b"gzip").unwrap();
                let input = encoder.finish().unwrap();
                let mut decoder = gzip_decoder(AdmissionInput(Some(&input)), Some(&scope)).unwrap();
                assert_eq!(bank.snapshot().retained_bytes, BANK);
                assert_eq!(scope.snapshot().live_decoder_bytes, GZIP_DECODER_BYTES);
                let mut output = Vec::new();
                decoder.read_to_end(&mut output).unwrap();
                assert_eq!(output, b"gzip");
                drop(decoder);
                assert_eq!(scope.first_error(), None);
            } else {
                let caller = line!() + 1;
                assert!(gzip_decoder(AdmissionInput(None), Some(&scope)).is_err());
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

        let buffer_bytes = gzip_buffer_bytes::<Unreadable>();
        for (buf, codec) in [
            (buffer_bytes - 1, GZIP_DECODER_BYTES),
            (buffer_bytes, GZIP_DECODER_BYTES - 1),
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
