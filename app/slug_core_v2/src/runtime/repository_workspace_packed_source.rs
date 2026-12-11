//! Bounded optional recording of the verified BCR gzip decoder's TAR bytes.
use std::fs::File;
use std::io::Read;
use std::io::Write;
use std::io::{self};
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::Receiver;
use std::sync::mpsc::SyncSender;
use std::sync::mpsc::sync_channel;
use std::thread;

use super::BACKING_STEP;
use super::PhysicalRootError;
use super::RepositoryRootResources;
use super::ResourceCredit;
use super::SEALS;
use crate::runtime::dice::source_service::SourceBufferReservation;
use crate::runtime::dice::source_service::SourceServiceError;
use crate::runtime::dice::source_service::SourceServiceScope;
use crate::runtime::repository_archive_realize::DECOMPRESSED_LIMIT;
use crate::runtime::repository_archive_realize::PARSER_BUFFER_BYTES;

const FRAME: usize = 64 * 1024;
const OUTPUT: usize = lz4_flex::block::get_maximum_output_size(FRAME);
const WORKER_STACK: usize = 256 * 1024;
const CONTROL_BYTES: usize = 4096;
type Slab = Box<[u8]>;

pub(in crate::runtime::repository_physical_root) struct PackedTar {
    file: File,
    decoded: u64,
    encoded: u64,
    credit: ResourceCredit,
}

impl PackedTar {
    fn new(resources: &Arc<RepositoryRootResources>) -> Option<Self> {
        let credit = resources.reserve_optional(0, 1, 0).ok()?;
        // SAFETY: The flags and NUL-terminated name are valid for memfd_create.
        let fd = unsafe {
            libc::memfd_create(
                c"slug-packed-source".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        if fd < 0 {
            return None;
        }
        // SAFETY: A successful memfd_create returns a new owned descriptor.
        Some(Self {
            file: unsafe { File::from_raw_fd(fd) },
            decoded: 0,
            encoded: 0,
            credit,
        })
    }

    pub(super) fn replay_slots(&self) -> super::ReplaySlots {
        self.credit.replay_slots()
    }

    pub(super) fn logical_backing(&self) -> u64 {
        self.decoded.next_multiple_of(BACKING_STEP)
    }

    fn append(&mut self, input: &[u8], scratch: &mut [u8]) -> Result<(), PhysicalRootError> {
        let decoded = self
            .decoded
            .checked_add(input.len() as u64)
            .filter(|length| *length <= DECOMPRESSED_LIMIT)
            .ok_or(PhysicalRootError::Resource)?;
        let packed = lz4_flex::block::compress_into(input, scratch)
            .map_err(|_| PhysicalRootError::Snapshot)?;
        let frame = if packed < input.len() {
            &scratch[..packed]
        } else {
            input
        };
        let encoded = self.encoded + 8 + frame.len() as u64;
        let extra =
            encoded.next_multiple_of(BACKING_STEP) - self.encoded.next_multiple_of(BACKING_STEP);
        if extra != 0 {
            self.credit.grow_optional_backing(extra)?;
        }
        let mut header = [0u8; 8];
        header[..4].copy_from_slice(&(input.len() as u32).to_le_bytes());
        header[4..].copy_from_slice(&(frame.len() as u32).to_le_bytes());
        self.file.write_all(&header)?;
        self.file.write_all(frame)?;
        self.decoded = decoded;
        self.encoded = encoded;
        Ok(())
    }

    fn seal(self) -> Option<Self> {
        if self.decoded == 0 || self.encoded >= self.decoded {
            return None;
        }
        // SAFETY: This is the live, private recording descriptor.
        if unsafe { libc::fcntl(self.file.as_raw_fd(), libc::F_ADD_SEALS, SEALS) } != 0 {
            return None;
        }
        let frame = self.file.metadata().ok()?;
        if frame.len() != self.encoded
            || frame.blocks().checked_mul(512)? > self.encoded.next_multiple_of(BACKING_STEP)
        {
            return None;
        }
        Some(self)
    }

    pub(in crate::runtime::repository_physical_root) fn reader(
        &self,
        scope: &Arc<SourceServiceScope>,
    ) -> Result<impl Read + '_, SourceServiceError> {
        let credit = scope.reserve_buffer(2 * FRAME + PARSER_BUFFER_BYTES)?;
        Ok(PackedReader {
            tar: self,
            remaining: self.decoded,
            offset: 0,
            cursor: 0,
            end: 0,
            encoded: vec![0; FRAME].into_boxed_slice(),
            decoded: vec![0; FRAME].into_boxed_slice(),
            _credit: credit,
        })
    }
}

struct PackedReader<'a> {
    tar: &'a PackedTar,
    remaining: u64,
    offset: u64,
    cursor: usize,
    end: usize,
    encoded: Slab,
    decoded: Slab,
    _credit: SourceBufferReservation,
}

impl Read for PackedReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        if self.cursor == self.end {
            if self.remaining == 0 {
                return if self.offset == self.tar.encoded {
                    Ok(0)
                } else {
                    Err(invalid_frame())
                };
            }
            let mut header = [0u8; 8];
            self.tar.file.read_exact_at(&mut header, self.offset)?;
            let decoded = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
            let encoded = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
            if decoded as u64 != self.remaining.min(FRAME as u64)
                || encoded == 0
                || encoded > decoded
            {
                return Err(invalid_frame());
            }
            self.tar
                .file
                .read_exact_at(&mut self.encoded[..encoded], self.offset + 8)?;
            if decoded == encoded {
                self.decoded[..decoded].copy_from_slice(&self.encoded[..encoded]);
            } else if lz4_flex::block::decompress_into(
                &self.encoded[..encoded],
                &mut self.decoded[..decoded],
            )
            .ok()
                != Some(decoded)
            {
                return Err(invalid_frame());
            }
            self.offset += 8 + encoded as u64;
            self.remaining -= decoded as u64;
            self.cursor = 0;
            self.end = decoded;
        }
        let n = output.len().min(self.end - self.cursor);
        output[..n].copy_from_slice(&self.decoded[self.cursor..self.cursor + n]);
        self.cursor += n;
        Ok(n)
    }
}

fn invalid_frame() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid packed Source frame")
}

struct Recorder<R> {
    decoder: R,
    free: Receiver<Slab>,
    pending: Option<SyncSender<(Slab, usize)>>,
    slab: Option<Slab>,
    used: usize,
    eof: bool,
}

impl<R> Recorder<R> {
    fn append(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() && self.pending.is_some() {
            if self.slab.is_none() {
                self.slab = self.free.recv().ok();
            }
            let Some(slab) = self.slab.as_mut() else {
                self.pending = None;
                return;
            };
            let size = bytes.len().min(FRAME - self.used);
            slab[self.used..self.used + size].copy_from_slice(&bytes[..size]);
            self.used += size;
            bytes = &bytes[size..];
            if self.used == FRAME {
                self.send();
            }
        }
    }

    fn send(&mut self) {
        if let Some(slab) = self.slab.take()
            && self
                .pending
                .as_ref()
                .is_none_or(|sender| sender.send((slab, self.used)).is_err())
        {
            self.pending = None;
        }
        self.used = 0;
    }
}

impl<R: Read> Read for Recorder<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = self.decoder.read(output)?;
        self.eof |= count == 0 && !output.is_empty();
        self.append(&output[..count]);
        Ok(count)
    }
}

pub(super) fn record<R: Read, T, E>(
    resources: &Arc<RepositoryRootResources>,
    mut decoder: R,
    active: &(dyn Fn() -> bool + Sync),
    extract: impl FnOnce(&mut dyn Read) -> Result<T, E>,
) -> (Result<T, E>, Option<PackedTar>) {
    if !thread::available_parallelism().is_ok_and(|cpus| cpus.get() > 1) {
        return (extract(&mut decoder), None);
    }
    let Ok(_scratch) =
        resources.reserve_optional(2 * FRAME + OUTPUT + WORKER_STACK + CONTROL_BYTES, 0, 0)
    else {
        return (extract(&mut decoder), None);
    };
    let Some(mut tar) = PackedTar::new(resources) else {
        return (extract(&mut decoder), None);
    };
    let (recycle, free) = sync_channel(2);
    let (feed, pending) = sync_channel::<(Slab, usize)>(1);
    for _ in 0..2 {
        recycle
            .send(vec![0; FRAME].into_boxed_slice())
            .expect("two free recording slabs");
    }
    let stop = AtomicBool::new(false);
    thread::scope(|threads| {
        let stop = &stop;
        let child = thread::Builder::new()
            .stack_size(WORKER_STACK)
            .spawn_scoped(threads, move || {
                let mut scratch = vec![0; OUTPUT];
                while let Ok((slab, used)) = pending.recv() {
                    if stop.load(Relaxed)
                        || !active()
                        || tar.append(&slab[..used], &mut scratch).is_err()
                    {
                        return None;
                    }
                    let _ = recycle.send(slab);
                }
                (!stop.load(Relaxed) && active())
                    .then(|| tar.seal())
                    .flatten()
            });
        let Ok(child) = child else {
            return (extract(&mut decoder), None);
        };
        let mut reader = Recorder {
            decoder,
            free,
            pending: Some(feed),
            slab: None,
            used: 0,
            eof: false,
        };
        let result = extract(&mut reader);
        if result.is_ok() && reader.eof && active() {
            reader.send();
        } else {
            stop.store(true, Relaxed);
        }
        let complete = reader.pending.is_some();
        // Keep the recycle receiver alive through join so a final returned slab
        // cannot race destruction of the channel's queued buffers.
        drop(reader.pending.take());
        let tar = child
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (result, tar.filter(|_| complete))
    })
}
