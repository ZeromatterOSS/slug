//! Worker-side source runfiles manifest rendering from inert text records.

use super::WorkerResult;
use super::manifest_stream::Input;
use super::manifest_stream::MAX_BYTES;
use super::manifest_stream::MAX_FIELD_BYTES;
use super::manifest_stream::MAX_ROWS;
use super::manifest_stream::Output;

pub(super) const RECIPE_PATH: &str = "__slug_native_support__/source_manifest";
const MAGIC: &[u8; 8] = b"SLUGSM\x01\0";
const TRUNCATED: &str = "truncated source manifest recipe";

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
    let mut input = Input::new(
        read,
        input_limit,
        "source manifest recipe exceeds its byte bound",
    );
    let mut output = Output::new(
        write,
        output_limit,
        "source manifest output exceeds its byte bound",
    );
    let mut magic = [0; MAGIC.len()];
    input.read_exact(&mut magic, TRUNCATED)?;
    if &magic != MAGIC {
        return Err("invalid source manifest recipe magic");
    }
    let mut count = [0; 4];
    input.read_exact(&mut count, TRUNCATED)?;
    let rows = u32::from_le_bytes(count);
    if rows > MAX_ROWS {
        return Err("source manifest recipe exceeds its row bound");
    }

    let mut logical = [0; MAX_FIELD_BYTES];
    let mut target = [0; MAX_FIELD_BYTES];
    for _ in 0..rows {
        let logical = field(&mut input, &mut logical)?;
        if logical.contains('\0')
            || logical
                .split('/')
                .any(|part| matches!(part, "" | "." | ".."))
        {
            return Err("source manifest logical path must be canonical and relative");
        }
        let target = field(&mut input, &mut target)?;
        if !target.is_empty() && (!target.starts_with('/') || target.contains('\0')) {
            return Err("source manifest target must be empty or absolute");
        }

        let escaped = logical.contains([' ', '\n']) || target.contains('\n');
        if escaped {
            output.append(b" ")?;
        }
        append_path(&mut output, logical, escaped, true)?;
        output.append(b" ")?;
        append_path(&mut output, target, escaped, false)?;
        output.append(b"\n")?;
    }
    if input.has_remaining()? {
        return Err("trailing bytes in source manifest recipe");
    }
    output.flush()
}

fn field<'a, R: FnMut(&mut [u8]) -> WorkerResult<usize>>(
    input: &mut Input<R>,
    buffer: &'a mut [u8; MAX_FIELD_BYTES],
) -> WorkerResult<&'a str> {
    let mut length = [0; 2];
    input.read_exact(&mut length, TRUNCATED)?;
    let length = usize::from(u16::from_le_bytes(length));
    let field = buffer
        .get_mut(..length)
        .ok_or("source manifest recipe field exceeds its byte bound")?;
    input.read_exact(field, TRUNCATED)?;
    core::str::from_utf8(field).map_err(|_| "source manifest recipe field must be UTF-8")
}

fn append_path<W: FnMut(&[u8]) -> WorkerResult<()>>(
    output: &mut Output<W>,
    path: &str,
    escaped: bool,
    logical: bool,
) -> WorkerResult<()> {
    let bytes = path.as_bytes();
    if !escaped {
        return output.append(bytes);
    }
    let mut start = 0;
    for (index, byte) in path.bytes().enumerate() {
        let escape = match byte {
            b' ' if logical => b"\\s",
            b'\n' => b"\\n",
            b'\\' => b"\\b",
            _ => continue,
        };
        output.append(&bytes[start..index])?;
        output.append(escape)?;
        start = index + 1;
    }
    output.append(&bytes[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(rows: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        bytes.extend((rows.len() as u32).to_le_bytes());
        for (logical, target) in rows {
            for field in [logical, target] {
                bytes.extend((field.len() as u16).to_le_bytes());
                bytes.extend_from_slice(field);
            }
        }
        bytes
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
    fn source_manifest_worker_matches_runfiles_conditional_escape_in_recipe_order() {
        let bytes = recipe(&[
            (b"_main/a\\b", b"/target\\with space"),
            (b"_main/b space", b"/target\\plain"),
            (b"_main/c\\x", b"/new\nline\\x"),
            (b"_main/d\nline", b"/space and\\slash"),
            (b"_main/empty space", b""),
            (b"_main/empty", b""),
            ("_main/é".as_bytes(), "/inert/../é".as_bytes()),
        ]);
        assert_eq!(
            run(&bytes, MAX_BYTES, MAX_BYTES).unwrap(),
            concat!(
                "_main/a\\b /target\\with space\n",
                " _main/b\\sspace /target\\bplain\n",
                " _main/c\\bx /new\\nline\\bx\n",
                " _main/d\\nline /space and\\bslash\n",
                " _main/empty\\sspace \n",
                "_main/empty \n",
                "_main/é /inert/../é\n",
            )
            .as_bytes()
        );
        assert!(run(&recipe(&[]), 12, 0).unwrap().is_empty());
    }

    #[test]
    fn source_manifest_worker_refuses_malformed_paths_and_fields() {
        for path in [
            b"".as_slice(),
            b"/abs",
            b"a//b",
            b"a/",
            b"./a",
            b"a/../b",
            b"a\0b",
            b"\xff",
        ] {
            assert!(run(&recipe(&[(path, b"/t")]), MAX_BYTES, MAX_BYTES).is_err());
        }
        for target in [b"relative".as_slice(), b"/t\0ail", b"/\xff"] {
            assert!(run(&recipe(&[(b"path", target)]), MAX_BYTES, MAX_BYTES).is_err());
        }
        let long = [b'a'; MAX_FIELD_BYTES + 1];
        assert!(run(&recipe(&[(&long, b"/t")]), MAX_BYTES, MAX_BYTES).is_err());
        assert!(
            run(
                &recipe(&[(&long[..MAX_FIELD_BYTES], b"/t")]),
                MAX_BYTES,
                MAX_BYTES
            )
            .is_ok()
        );
    }

    #[test]
    fn source_manifest_worker_checks_exact_emitted_bytes_and_eof() {
        let mut bytes = recipe(&[(b"a b", b"/c\nd")]);
        let expected = b" a\\sb /c\\nd\n";
        assert_eq!(run(&bytes, bytes.len(), expected.len()).unwrap(), expected);
        assert_eq!(
            run(&bytes, bytes.len(), expected.len() - 1).unwrap_err(),
            "source manifest output exceeds its byte bound"
        );
        assert!(run(&bytes, bytes.len() - 1, expected.len()).is_err());
        for length in 0..bytes.len() {
            assert!(run(&bytes[..length], MAX_BYTES, MAX_BYTES).is_err());
        }
        bytes.push(0);
        assert_eq!(
            run(&bytes, MAX_BYTES, MAX_BYTES).unwrap_err(),
            "trailing bytes in source manifest recipe"
        );
        bytes[0] ^= 1;
        assert_eq!(
            run(&bytes, MAX_BYTES, MAX_BYTES).unwrap_err(),
            "invalid source manifest recipe magic"
        );
        let mut many = MAGIC.to_vec();
        many.extend((MAX_ROWS + 1).to_le_bytes());
        assert_eq!(
            run(&many, MAX_BYTES, MAX_BYTES).unwrap_err(),
            "source manifest recipe exceeds its row bound"
        );
    }
}
