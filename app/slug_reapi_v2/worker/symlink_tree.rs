//! Bounded decoder for the native Linux runfiles layout recipe.

use super::MAX_COMPONENTS;
use super::MAX_PATH_BYTES;
use super::RelativeTarget;
use super::WorkerResult;
use super::manifest_stream::Input;
use super::manifest_stream::MAX_BYTES;
use super::manifest_stream::MAX_FIELD_BYTES;
use super::manifest_stream::MAX_ROWS;
use super::path_depth;
use super::relative_target;

pub(super) const RECIPE_PATH: &str = "__slug_native_support__/symlink_tree";
const RESERVED: &str = "__slug_native_support__";
const MAGIC: &[u8; 8] = b"SLUGST\x01\0";
const TRUNCATED: &str = "truncated symlink tree recipe";

pub(super) struct SymlinkTree<'a> {
    pub(super) output: &'a str,
    pub(super) input_manifest: &'a str,
    pub(super) manifest_target: RelativeTarget<'a>,
    output_depth: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Row<'a> {
    Directory(&'a str),
    EmptyFile(&'a str),
    Symlink { path: &'a str, target: &'a str },
}

impl<'a> SymlinkTree<'a> {
    pub(super) fn parse(args: &[&'a str]) -> WorkerResult<Self> {
        let ["symlink-tree", output, input_manifest] = args else {
            return Err("expected symlink-tree OUTPUT_ROOT INPUT_MANIFEST");
        };
        let output_depth = path_depth(output)?;
        path_depth(input_manifest)?;
        if [*output, *input_manifest]
            .into_iter()
            .any(|path| path.split('/').next() == Some(RESERVED))
            || contains(output, input_manifest)
            || contains(input_manifest, output)
        {
            return Err("symlink tree paths overlap a reserved or declared path");
        }

        let mut manifest = [0; MAX_PATH_BYTES];
        let suffix = b"/MANIFEST";
        let length = output.len() + suffix.len();
        if length >= manifest.len() || output_depth == MAX_COMPONENTS {
            return Err("symlink tree MANIFEST path exceeds its bound");
        }
        manifest[..output.len()].copy_from_slice(output.as_bytes());
        manifest[output.len()..length].copy_from_slice(suffix);
        let manifest = core::str::from_utf8(&manifest[..length]).expect("valid manifest path");
        Ok(Self {
            output,
            input_manifest,
            manifest_target: relative_target(input_manifest, manifest)?,
            output_depth,
        })
    }

    pub(super) fn visit(
        &self,
        read: impl FnMut(&mut [u8]) -> WorkerResult<usize>,
        mut visit: impl FnMut(Row<'_>) -> WorkerResult<()>,
    ) -> WorkerResult<()> {
        let mut input = Input::new(
            read,
            MAX_BYTES,
            "symlink tree recipe exceeds its byte bound",
        );
        let mut magic = [0; MAGIC.len()];
        input.read_exact(&mut magic, TRUNCATED)?;
        if &magic != MAGIC {
            return Err("invalid symlink tree recipe magic");
        }
        let mut count = [0; 4];
        input.read_exact(&mut count, TRUNCATED)?;
        let rows = u32::from_le_bytes(count);
        if rows > MAX_ROWS {
            return Err("symlink tree recipe exceeds its row bound");
        }

        let mut leaves = false;
        let mut path = [0; MAX_FIELD_BYTES];
        let mut target = [0; MAX_FIELD_BYTES];
        for _ in 0..rows {
            let mut kind = [0];
            input.read_exact(&mut kind, TRUNCATED)?;
            let path = field(&mut input, &mut path)?;
            let depth = path_depth(path)?;
            if self.output_depth + depth > MAX_COMPONENTS
                || self.output.len() + 1 + path.len() >= MAX_PATH_BYTES
                || path.split('/').next() == Some("MANIFEST")
            {
                return Err("symlink tree entry overlaps MANIFEST or exceeds path bounds");
            }
            let row = match kind[0] {
                0 if !leaves => Row::Directory(path),
                0 => return Err("symlink tree directories must precede leaves"),
                1 => Row::EmptyFile(path),
                2 => {
                    let target = field(&mut input, &mut target)?;
                    self.check_target(path, depth, target)?;
                    Row::Symlink { path, target }
                }
                _ => return Err("invalid symlink tree entry kind"),
            };
            leaves |= kind[0] != 0;
            visit(row)?;
        }
        if input.has_remaining()? {
            return Err("trailing bytes in symlink tree recipe");
        }
        Ok(())
    }

    fn check_target(&self, path: &str, row_depth: usize, target: &str) -> WorkerResult<()> {
        let mut ascents = 0;
        let mut suffix = target;
        while let Some(rest) = suffix.strip_prefix("../") {
            ascents += 1;
            suffix = rest;
        }
        // A bare current or ancestor directory always overlaps the output tree.
        let suffix_depth = path_depth(suffix)?;
        let keep = (self.output_depth + row_depth - 1)
            .checked_sub(ascents)
            .ok_or("symlink tree target escapes its execution root")?;
        let target_depth = keep + suffix_depth;
        if target_depth > MAX_COMPONENTS || ascents + suffix_depth > MAX_COMPONENTS {
            return Err("symlink tree target exceeds its component bound");
        }
        let parent = path.rsplit_once('/').map(|(parent, _)| parent);
        let base = self
            .output
            .split('/')
            .chain(parent.into_iter().flat_map(|path| path.split('/')));
        if ascents != 0 && base.clone().nth(keep) == suffix.split('/').next() {
            return Err("symlink tree target is not the shortest relative spelling");
        }
        let resolved = base.take(keep).chain(suffix.split('/'));
        let common = resolved
            .clone()
            .zip(self.output.split('/'))
            .take_while(|(left, right)| left == right)
            .count();
        if common == self.output_depth.min(target_depth)
            || resolved.clone().next() == Some(RESERVED)
        {
            return Err("symlink tree target overlaps output or worker namespace");
        }
        if resolved.map(str::len).sum::<usize>() + target_depth - 1 >= MAX_PATH_BYTES {
            return Err("symlink tree target exceeds its resolved path bound");
        }
        Ok(())
    }
}

fn contains(parent: &str, path: &str) -> bool {
    parent == path
        || path
            .strip_prefix(parent)
            .is_some_and(|tail| tail.starts_with('/'))
}

fn field<'a, R: FnMut(&mut [u8]) -> WorkerResult<usize>>(
    input: &mut Input<R>,
    buffer: &'a mut [u8; MAX_FIELD_BYTES],
) -> WorkerResult<&'a str> {
    let mut length = [0; 2];
    input.read_exact(&mut length, TRUNCATED)?;
    let field = buffer
        .get_mut(..usize::from(u16::from_le_bytes(length)))
        .ok_or("symlink tree recipe field exceeds its byte bound")?;
    input.read_exact(field, TRUNCATED)?;
    core::str::from_utf8(field).map_err(|_| "symlink tree recipe field must be UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> SymlinkTree<'static> {
        SymlinkTree::parse(&[
            "symlink-tree",
            "bin/tool.runfiles",
            "bin/tool.runfiles_manifest",
        ])
        .unwrap()
    }

    fn recipe(rows: &[(u8, &str, Option<&str>)]) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for &(kind, path, target) in rows {
            bytes.push(kind);
            for field in [Some(path), target].into_iter().flatten() {
                bytes.extend_from_slice(&(field.len() as u16).to_le_bytes());
                bytes.extend_from_slice(field.as_bytes());
            }
        }
        bytes
    }

    fn check(mut bytes: &[u8], visit: impl FnMut(Row<'_>) -> WorkerResult<()>) -> WorkerResult<()> {
        tree().visit(
            |buffer| {
                let count = bytes.len().min(buffer.len()).min(3);
                buffer[..count].copy_from_slice(&bytes[..count]);
                bytes = &bytes[count..];
                Ok(count)
            },
            visit,
        )
    }

    #[test]
    fn runfiles_tree_worker_decodes_rows_and_derives_manifest_link() {
        let tree = tree();
        assert_eq!(tree.output, "bin/tool.runfiles");
        assert_eq!(tree.input_manifest, "bin/tool.runfiles_manifest");
        let mut manifest = [0; MAX_PATH_BYTES];
        let length = tree.manifest_target.write_nul_terminated(&mut manifest);
        assert_eq!(&manifest[..=length], b"../tool.runfiles_manifest\0");

        let mut count = 0;
        let bytes = recipe(&[
            (0, "_main", None),
            (1, "_main/empty", None),
            (2, "_main/tool", Some("../../tool")),
        ]);
        check(&bytes, |row| {
            assert_eq!(
                row,
                [
                    Row::Directory("_main"),
                    Row::EmptyFile("_main/empty"),
                    Row::Symlink {
                        path: "_main/tool",
                        target: "../../tool"
                    },
                ][count]
            );
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 3);
    }

    #[test]
    fn runfiles_tree_worker_refuses_escapes_internal_and_non_shortest_links() {
        for target in [
            "/bin/tool",
            "../../../../escape",
            "../../_main/../tool",
            "../_main/link",
            "../sibling",
            "../../tool.runfiles/inner",
            "../../../bin",
            "../../../__slug_native_support__/worker",
            "../../tool/",
            ".",
            "..",
        ] {
            assert!(
                check(&recipe(&[(2, "_main/tool", Some(target))]), |_| Ok(())).is_err(),
                "{target}"
            );
        }
        for input in ["bin/tool.runfiles/input", "bin", RECIPE_PATH, "../manifest"] {
            assert!(SymlinkTree::parse(&["symlink-tree", "bin/tool.runfiles", input]).is_err());
        }
    }

    #[test]
    fn runfiles_tree_worker_refuses_malformed_recipe() {
        let mut bytes = recipe(&[(0, "_main", None), (1, "_main/file", None)]);
        for length in 0..bytes.len() {
            assert!(check(&bytes[..length], |_| Ok(())).is_err());
        }
        bytes.push(0);
        assert!(check(&bytes, |_| Ok(())).is_err());
        let mut too_many = MAGIC.to_vec();
        too_many.extend_from_slice(&(MAX_ROWS + 1).to_le_bytes());
        assert!(check(&too_many, |_| Ok(())).is_err());
        for rows in [
            &[(3, "file", None)][..],
            &[(1, "MANIFEST", None)],
            &[(0, "MANIFEST/child", None)],
            &[(0, "../name", None)],
            &[(1, "leaf", None), (0, "directory", None)],
        ] {
            assert!(check(&recipe(rows), |_| Ok(())).is_err());
        }
    }
}
