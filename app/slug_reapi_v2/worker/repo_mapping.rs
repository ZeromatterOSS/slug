//! Bounded worker-side repository-mapping recipe decoding and rendering.

use super::WorkerResult;

pub(super) const RECIPE_PATH: &str = "__slug_native_support__/repo_mapping";
const MAGIC: &[u8; 8] = b"SLUGRM\x01\0";
const MAX_ROWS: u32 = 65536;
const MAX_FIELD_BYTES: usize = 4095;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const BUFFER_BYTES: usize = 4096;

struct Input<R> {
    read: R,
    buffer: [u8; BUFFER_BYTES],
    next: usize,
    end: usize,
    remaining: usize,
}

impl<R: FnMut(&mut [u8]) -> WorkerResult<usize>> Input<R> {
    fn available(&mut self) -> WorkerResult<&[u8]> {
        if self.next == self.end {
            // The extra byte distinguishes exact EOF at the limit from excess.
            let request = (self.remaining + 1).min(self.buffer.len());
            let count = (self.read)(&mut self.buffer[..request])?;
            if count > request || count > self.remaining {
                return Err("repository mapping recipe exceeds its byte bound");
            }
            self.remaining -= count;
            self.next = 0;
            self.end = count;
        }
        Ok(&self.buffer[self.next..self.end])
    }

    fn read_exact(&mut self, mut out: &mut [u8]) -> WorkerResult<()> {
        while !out.is_empty() {
            let available = self.available()?;
            if available.is_empty() {
                return Err("truncated repository mapping recipe");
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

struct Output<W> {
    write: W,
    buffer: [u8; BUFFER_BYTES],
    used: usize,
    remaining: usize,
}

impl<W: FnMut(&[u8]) -> WorkerResult<()>> Output<W> {
    fn append(&mut self, mut bytes: &[u8]) -> WorkerResult<()> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or("repository mapping output exceeds its byte bound")?;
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

    fn flush(&mut self) -> WorkerResult<()> {
        if self.used != 0 {
            (self.write)(&self.buffer[..self.used])?;
            self.used = 0;
        }
        Ok(())
    }
}

pub(super) fn render(
    read: impl FnMut(&mut [u8]) -> WorkerResult<usize>,
    write: impl FnMut(&[u8]) -> WorkerResult<()>,
) -> WorkerResult<()> {
    render_bounded(read, write, MAX_BYTES, MAX_BYTES)
}

fn render_bounded(
    read: impl FnMut(&mut [u8]) -> WorkerResult<usize>,
    write: impl FnMut(&[u8]) -> WorkerResult<()>,
    input_limit: usize,
    output_limit: usize,
) -> WorkerResult<()> {
    let mut input = Input {
        read,
        buffer: [0; BUFFER_BYTES],
        next: 0,
        end: 0,
        remaining: input_limit,
    };
    let mut magic = [0; MAGIC.len()];
    input.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err("invalid repository mapping recipe magic");
    }
    let mut count = [0; 4];
    input.read_exact(&mut count)?;
    let rows = u32::from_le_bytes(count);
    if rows > MAX_ROWS {
        return Err("repository mapping recipe exceeds its row bound");
    }

    let mut output = Output {
        write,
        buffer: [0; BUFFER_BYTES],
        used: 0,
        remaining: output_limit,
    };
    let mut field = [0; MAX_FIELD_BYTES];
    for _ in 0..rows {
        for (column, separator) in [b",", b",", b"\n"].into_iter().enumerate() {
            let mut length = [0; 2];
            input.read_exact(&mut length)?;
            let length = usize::from(u16::from_le_bytes(length));
            if length == 0 && column != 0 {
                return Err("repository mapping apparent and canonical names must be nonempty");
            }
            let field = field
                .get_mut(..length)
                .ok_or("repository mapping recipe field exceeds its byte bound")?;
            input.read_exact(field)?;
            if core::str::from_utf8(field).is_err()
                || field
                    .iter()
                    .any(|&byte| matches!(byte, b',' | b'\n' | b'\r' | 0))
            {
                return Err("invalid repository mapping recipe field");
            }
            output.append(field)?;
            output.append(separator)?;
        }
    }
    if !input.available()?.is_empty() {
        return Err("trailing bytes in repository mapping recipe");
    }
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(rows: &[[&[u8]; 3]]) -> Vec<u8> {
        let mut result = MAGIC.to_vec();
        result.extend((rows.len() as u32).to_le_bytes());
        for row in rows {
            for field in row {
                result.extend((field.len() as u16).to_le_bytes());
                result.extend(*field);
            }
        }
        result
    }

    fn run(recipe: &[u8], input_limit: usize, output_limit: usize) -> WorkerResult<Vec<u8>> {
        let mut remaining = recipe;
        let mut output = Vec::new();
        render_bounded(
            |bytes| {
                let count = bytes.len().min(remaining.len()).min(3);
                bytes[..count].copy_from_slice(&remaining[..count]);
                remaining = &remaining[count..];
                Ok(count)
            },
            |bytes| {
                output.extend_from_slice(bytes);
                Ok(())
            },
            input_limit,
            output_limit,
        )?;
        Ok(output)
    }

    #[test]
    fn repo_mapping_worker_renders_ordered_rows_and_empty_first_field() {
        let recipe_bytes = recipe(&[[b"", b"dep", "dép+".as_bytes()], [b"dep+", b"z", b"z+"]]);
        let expected = ",dep,dép+\ndep+,z,z+\n".as_bytes();
        assert_eq!(
            run(&recipe_bytes, recipe_bytes.len(), expected.len()).unwrap(),
            expected
        );
        assert!(run(&recipe(&[]), 12, 0).unwrap().is_empty());
    }

    #[test]
    fn repo_mapping_worker_refuses_trailing_truncated_and_bad_magic() {
        let mut bytes = recipe(&[[b"", b"dep", b"dep+"]]);
        for length in 0..bytes.len() {
            assert!(run(&bytes[..length], MAX_BYTES, MAX_BYTES).is_err());
        }
        bytes.push(0);
        assert_eq!(
            run(&bytes, MAX_BYTES, MAX_BYTES).unwrap_err(),
            "trailing bytes in repository mapping recipe"
        );
        bytes[0] ^= 1;
        assert_eq!(
            run(&bytes, MAX_BYTES, MAX_BYTES).unwrap_err(),
            "invalid repository mapping recipe magic"
        );
    }

    #[test]
    fn repo_mapping_worker_refuses_bad_fields() {
        for field in [b",", b"\n", b"\r", b"\0", b"\xff"] {
            assert!(run(&recipe(&[[field, b"dep", b"dep+"]]), MAX_BYTES, MAX_BYTES).is_err());
        }
        for row in [[b"".as_slice(), b"", b"dep+"], [b"", b"dep", b""]] {
            assert!(run(&recipe(&[row]), MAX_BYTES, MAX_BYTES).is_err());
        }
        let oversized = [b'a'; MAX_FIELD_BYTES + 1];
        assert!(
            run(
                &recipe(&[[&oversized, b"dep", b"dep+"]]),
                MAX_BYTES,
                MAX_BYTES
            )
            .is_err()
        );
    }

    #[test]
    fn repo_mapping_worker_checks_input_output_and_row_bounds() {
        let bytes = recipe(&[[b"", b"a", b"b"]]);
        assert_eq!(run(&bytes, bytes.len(), 5).unwrap(), b",a,b\n");
        assert_eq!(
            run(&bytes, bytes.len() - 1, 5).unwrap_err(),
            "repository mapping recipe exceeds its byte bound"
        );
        assert_eq!(
            run(&bytes, bytes.len(), 4).unwrap_err(),
            "repository mapping output exceeds its byte bound"
        );
        let mut many = MAGIC.to_vec();
        many.extend((MAX_ROWS + 1).to_le_bytes());
        assert_eq!(
            run(&many, MAX_BYTES, MAX_BYTES).unwrap_err(),
            "repository mapping recipe exceeds its row bound"
        );
    }
}
