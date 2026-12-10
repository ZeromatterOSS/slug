//! Fixed-buffer stream limits for the manifest workers.

use super::WorkerResult;

pub(super) const MAX_ROWS: u32 = 65536;
pub(super) const MAX_FIELD_BYTES: usize = 4095;
pub(super) const MAX_BYTES: usize = 8 * 1024 * 1024;
const BUFFER_BYTES: usize = 4096;

pub(super) struct Input<R> {
    read: R,
    buffer: [u8; BUFFER_BYTES],
    next: usize,
    end: usize,
    remaining: usize,
    limit_error: &'static str,
}

impl<R: FnMut(&mut [u8]) -> WorkerResult<usize>> Input<R> {
    pub(super) fn new(read: R, limit: usize, limit_error: &'static str) -> Self {
        Self {
            read,
            buffer: [0; BUFFER_BYTES],
            next: 0,
            end: 0,
            remaining: limit,
            limit_error,
        }
    }

    pub(super) fn has_remaining(&mut self) -> WorkerResult<bool> {
        Ok(!self.available()?.is_empty())
    }

    fn available(&mut self) -> WorkerResult<&[u8]> {
        if self.next == self.end {
            // The extra byte distinguishes exact EOF at the limit from excess.
            let request = (self.remaining + 1).min(self.buffer.len());
            let count = (self.read)(&mut self.buffer[..request])?;
            if count > request || count > self.remaining {
                return Err(self.limit_error);
            }
            self.remaining -= count;
            self.next = 0;
            self.end = count;
        }
        Ok(&self.buffer[self.next..self.end])
    }

    pub(super) fn read_exact(
        &mut self,
        mut out: &mut [u8],
        truncated: &'static str,
    ) -> WorkerResult<()> {
        while !out.is_empty() {
            let available = self.available()?;
            if available.is_empty() {
                return Err(truncated);
            }
            let count = out.len().min(available.len());
            let (used, rest) = out.split_at_mut(count);
            used.copy_from_slice(&available[..count]);
            self.next += count;
            out = rest;
        }
        Ok(())
    }
}

pub(super) struct Output<W> {
    write: W,
    buffer: [u8; BUFFER_BYTES],
    used: usize,
    remaining: usize,
    limit_error: &'static str,
}

impl<W: FnMut(&[u8]) -> WorkerResult<()>> Output<W> {
    pub(super) fn new(write: W, limit: usize, limit_error: &'static str) -> Self {
        Self {
            write,
            buffer: [0; BUFFER_BYTES],
            used: 0,
            remaining: limit,
            limit_error,
        }
    }

    pub(super) fn append(&mut self, mut bytes: &[u8]) -> WorkerResult<()> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or(self.limit_error)?;
        while !bytes.is_empty() {
            let count = bytes.len().min(self.buffer.len() - self.used);
            let (used, rest) = bytes.split_at(count);
            self.buffer[self.used..self.used + count].copy_from_slice(used);
            self.used += count;
            bytes = rest;
            if self.used == self.buffer.len() {
                self.flush()?;
            }
        }
        Ok(())
    }

    pub(super) fn flush(&mut self) -> WorkerResult<()> {
        if self.used != 0 {
            (self.write)(&self.buffer[..self.used])?;
            self.used = 0;
        }
        Ok(())
    }
}
