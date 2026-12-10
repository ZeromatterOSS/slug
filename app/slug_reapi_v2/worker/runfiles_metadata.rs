//! Virtual RunfilesTree metadata derived from actual declared input nodes.

use super::WorkerResult;
use super::manifest_stream::Input;
use super::manifest_stream::MAX_BYTES;
use super::manifest_stream::MAX_FIELD_BYTES;
use super::manifest_stream::MAX_ROWS;
use super::manifest_stream::Output;
use super::path_depth;

pub(super) const RECIPE_PATH: &str = "__slug_native_support__/runfiles_virtual";
#[cfg(not(test))]
pub(super) const RESULT_PATH: &str = "__slug_native_support__/runfiles_virtual_result";
const INPUT_MAGIC: &[u8; 8] = b"SLUGVR\x02\0";
const OUTPUT_MAGIC: &[u8; 8] = b"SLUGVO\x02\0";
const MAX_OUTPUT_BYTES: usize = 9 * 1024 * 1024;
const TRUNCATED: &str = "truncated runfiles metadata recipe";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    File,
    Directory,
}

#[derive(Clone, Copy)]
pub(super) enum Metadata {
    File { length: u64, executable: bool },
    Directory,
}

pub(super) fn validate(read: impl FnMut(&mut [u8]) -> WorkerResult<usize>) -> WorkerResult<()> {
    render(
        read,
        |_| Ok(()),
        |kind, _| {
            Ok(match kind {
                Kind::File => Metadata::File {
                    length: 0,
                    executable: false,
                },
                Kind::Directory => Metadata::Directory,
            })
        },
    )
}

pub(super) fn render(
    read: impl FnMut(&mut [u8]) -> WorkerResult<usize>,
    write: impl FnMut(&[u8]) -> WorkerResult<()>,
    mut observe: impl FnMut(Kind, &str) -> WorkerResult<Metadata>,
) -> WorkerResult<()> {
    let mut input = Input::new(
        read,
        MAX_BYTES,
        "runfiles metadata recipe exceeds its byte bound",
    );
    let mut output = Output::new(
        write,
        MAX_OUTPUT_BYTES,
        "runfiles metadata result exceeds its byte bound",
    );
    let mut magic = [0; INPUT_MAGIC.len()];
    input.read_exact(&mut magic, TRUNCATED)?;
    if &magic != INPUT_MAGIC {
        return Err("invalid runfiles metadata recipe magic");
    }
    let [raw, logical, facts] = [count(&mut input)?, count(&mut input)?, count(&mut input)?];
    output.append(OUTPUT_MAGIC)?;
    for rows in [raw, logical, facts] {
        output.append(&rows.to_le_bytes())?;
    }

    let mut path = [0; MAX_FIELD_BYTES];
    let mut previous = [0; MAX_FIELD_BYTES];
    let mut previous_len = 0;
    for _ in 0..raw {
        let (kind, path) = binding(&mut input, &mut path)?;
        check_order(path, &mut previous, &mut previous_len)?;
        check_metadata(kind, observe(kind, path)?)?;
        write_binding(&mut output, kind, path)?;
    }
    previous_len = 0;
    for _ in 0..logical {
        let mut index = [0; 4];
        input.read_exact(&mut index, TRUNCATED)?;
        let raw_index = u32::from_le_bytes(index);
        if raw_index != u32::MAX && raw_index >= raw {
            return Err("runfiles logical row has an invalid raw index");
        }
        let path = read_path(&mut input, &mut path)?;
        check_order(path, &mut previous, &mut previous_len)?;
        output.append(&index)?;
        write_path(&mut output, path)?;
    }

    previous_len = 0;
    for _ in 0..facts {
        let (kind, path) = binding(&mut input, &mut path)?;
        check_order(path, &mut previous, &mut previous_len)?;
        let metadata = observe(kind, path)?;
        check_metadata(kind, metadata)?;
        write_binding(&mut output, kind, path)?;
        if let Metadata::File { length, executable } = metadata {
            output.append(&length.to_le_bytes())?;
            output.append(&[u8::from(executable)])?;
        }
    }
    if input.has_remaining()? {
        return Err("trailing bytes in runfiles metadata recipe");
    }
    output.flush()
}

fn count(input: &mut Input<impl FnMut(&mut [u8]) -> WorkerResult<usize>>) -> WorkerResult<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes, TRUNCATED)?;
    let count = u32::from_le_bytes(bytes);
    if count > MAX_ROWS {
        return Err("runfiles metadata recipe exceeds its row bound");
    }
    Ok(count)
}

fn binding<'a>(
    input: &mut Input<impl FnMut(&mut [u8]) -> WorkerResult<usize>>,
    path: &'a mut [u8; MAX_FIELD_BYTES],
) -> WorkerResult<(Kind, &'a str)> {
    let mut kind = [0];
    input.read_exact(&mut kind, TRUNCATED)?;
    let kind = match kind[0] {
        0 => Kind::File,
        1 => Kind::Directory,
        _ => return Err("invalid runfiles input kind"),
    };
    let path = read_path(input, path)?;
    if path.split('/').next() == RECIPE_PATH.split('/').next() {
        return Err("runfiles metadata path overlaps the reserved worker namespace");
    }
    Ok((kind, path))
}

fn read_path<'a>(
    input: &mut Input<impl FnMut(&mut [u8]) -> WorkerResult<usize>>,
    path: &'a mut [u8; MAX_FIELD_BYTES],
) -> WorkerResult<&'a str> {
    let mut length = [0; 2];
    input.read_exact(&mut length, TRUNCATED)?;
    let bytes = path
        .get_mut(..usize::from(u16::from_le_bytes(length)))
        .ok_or("runfiles metadata path exceeds its byte bound")?;
    input.read_exact(bytes, TRUNCATED)?;
    let path = core::str::from_utf8(bytes).map_err(|_| "runfiles metadata path must be UTF-8")?;
    path_depth(path)?;
    Ok(path)
}

fn check_metadata(kind: Kind, metadata: Metadata) -> WorkerResult<()> {
    if matches!(
        (kind, metadata),
        (Kind::File, Metadata::File { .. }) | (Kind::Directory, Metadata::Directory)
    ) {
        Ok(())
    } else {
        Err("runfiles input has a different kind from its declaration")
    }
}

fn check_order(
    path: &str,
    previous: &mut [u8; MAX_FIELD_BYTES],
    previous_len: &mut usize,
) -> WorkerResult<()> {
    let bytes = path.as_bytes();
    if bytes <= &previous[..*previous_len] {
        return Err("runfiles metadata paths must be sorted and unique within each section");
    }
    previous[..bytes.len()].copy_from_slice(bytes);
    *previous_len = bytes.len();
    Ok(())
}

fn write_path(
    output: &mut Output<impl FnMut(&[u8]) -> WorkerResult<()>>,
    path: &str,
) -> WorkerResult<()> {
    output.append(&(path.len() as u16).to_le_bytes())?;
    output.append(path.as_bytes())
}

fn write_binding(
    output: &mut Output<impl FnMut(&[u8]) -> WorkerResult<()>>,
    kind: Kind,
    path: &str,
) -> WorkerResult<()> {
    output.append(&[match kind {
        Kind::File => 0,
        Kind::Directory => 1,
    }])?;
    write_path(output, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path_row(bytes: &mut Vec<u8>, path: &str) {
        bytes.extend_from_slice(&(path.len() as u16).to_le_bytes());
        bytes.extend_from_slice(path.as_bytes());
    }

    fn input_row(bytes: &mut Vec<u8>, row: (u8, &str)) {
        bytes.push(row.0);
        path_row(bytes, row.1);
    }

    fn recipe(raw: &[(u8, &str)], logical: &[(u32, &str)], facts: &[(u8, &str)]) -> Vec<u8> {
        let mut bytes = INPUT_MAGIC.to_vec();
        for count in [raw.len(), logical.len(), facts.len()] {
            bytes.extend_from_slice(&(count as u32).to_le_bytes());
        }
        for &row in raw {
            input_row(&mut bytes, row);
        }
        for &(index, destination) in logical {
            bytes.extend_from_slice(&index.to_le_bytes());
            path_row(&mut bytes, destination);
        }
        for &row in facts {
            input_row(&mut bytes, row);
        }
        bytes
    }

    fn reader(mut bytes: &[u8]) -> impl FnMut(&mut [u8]) -> WorkerResult<usize> {
        move |buffer| {
            let count = bytes.len().min(buffer.len()).min(3);
            buffer[..count].copy_from_slice(&bytes[..count]);
            bytes = &bytes[count..];
            Ok(count)
        }
    }

    #[test]
    fn runfiles_metadata_worker_records_actual_file_metadata_after_explicit_binding() {
        let raw = [(0, "src/file"), (1, "src/tree")];
        let logical = [
            (u32::MAX, "__slug_native_support__/logical_empty"),
            (0, "_main/file"),
            (1, "_main/tree"),
        ];
        let facts = [(0, "src/file"), (1, "src/tree"), (0, "src/tree/child")];
        let bytes = recipe(&raw, &logical, &facts);
        let mut expected = recipe(&raw, &logical, &[]);
        expected[..OUTPUT_MAGIC.len()].copy_from_slice(OUTPUT_MAGIC);
        expected[16..20].copy_from_slice(&3u32.to_le_bytes());
        let file_length = 0x8877_6655_4433_2211u64;
        input_row(&mut expected, facts[0]);
        expected.extend_from_slice(&file_length.to_le_bytes());
        expected.push(1);
        input_row(&mut expected, facts[1]);
        input_row(&mut expected, facts[2]);
        expected.extend_from_slice(&0u64.to_le_bytes());
        expected.push(0);

        let mut out = Vec::new();
        let mut checked = Vec::new();
        render(
            reader(&bytes),
            |chunk| {
                out.extend_from_slice(chunk);
                Ok(())
            },
            |kind, path| {
                checked.push((kind, path.to_owned()));
                Ok(match path {
                    "src/file" => Metadata::File {
                        length: file_length,
                        executable: true,
                    },
                    "src/tree" => Metadata::Directory,
                    "src/tree/child" => Metadata::File {
                        length: 0,
                        executable: false,
                    },
                    _ => panic!("unexpected input path"),
                })
            },
        )
        .unwrap();
        assert_eq!(out, expected);
        assert_eq!(
            checked
                .iter()
                .map(|(kind, path)| (*kind, path.as_str()))
                .collect::<Vec<_>>(),
            [
                (Kind::File, "src/file"),
                (Kind::Directory, "src/tree"),
                (Kind::File, "src/file"),
                (Kind::Directory, "src/tree"),
                (Kind::File, "src/tree/child")
            ],
        );
        assert!(render(reader(&bytes), |_| Ok(()), |_, _| Ok(Metadata::Directory)).is_err());
    }

    #[test]
    fn runfiles_metadata_worker_refuses_bad_counts_paths_indices_and_section_order() {
        for offset in [8, 12, 16] {
            let mut bytes = recipe(&[], &[], &[]);
            bytes[offset..offset + 4].copy_from_slice(&(MAX_ROWS + 1).to_le_bytes());
            assert!(validate(reader(&bytes)).is_err());
        }
        for bytes in [
            recipe(&[(2, "file")], &[], &[]),
            recipe(&[(0, "../file")], &[], &[]),
            recipe(&[], &[(0, "destination")], &[]),
            recipe(&[(0, "source")], &[(1, "destination")], &[]),
            recipe(&[(1, "b"), (0, "a")], &[], &[]),
            recipe(&[], &[(u32::MAX, "b"), (u32::MAX, "a")], &[]),
            recipe(&[], &[], &[(1, "a"), (0, "a")]),
            recipe(&[], &[], &[(0, RECIPE_PATH)]),
        ] {
            assert!(validate(reader(&bytes)).is_err());
        }
        let mut bytes = recipe(&[(0, "file")], &[(0, "destination")], &[(0, "file")]);
        assert!(validate(reader(&bytes)).is_ok());
        assert!(validate(reader(&bytes[..bytes.len() - 1])).is_err());
        bytes.push(0);
        assert!(validate(reader(&bytes)).is_err());
    }
}
