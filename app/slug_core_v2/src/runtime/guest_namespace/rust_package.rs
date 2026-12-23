//! The generated rules_rust 0.73.0 package. Repository ignore checks
//! precede BUILD.bazel and the ordered rustc_lib patterns.
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceRealization;
use slug_workspace_v2::AnchoredResolvedPathObservationKey;
use slug_workspace_v2::NeedPathObservations;
use slug_workspace_v2::PathNodeKind;

use super::*;

#[derive(Clone, Copy)]
enum Read {
    Root,
    Absent(&'static str),
    BuildStat,
    BuildBytes,
    Directory(&'static str),
    MissingMetadata(&'static str),
    Entries(&'static str, rust_glob::Listing),
}

const READS: [Read; 5] = [
    Read::Root,
    Read::Absent("REPO.bazel"),
    Read::Absent(".bazelignore"),
    Read::BuildStat,
    Read::BuildBytes,
];
pub(super) const SOURCE_END: usize = READS.len();
pub(super) const GLOB_END: usize = SOURCE_END + 4;
// Four directories with two BUILD checks each, one missing literal and
// two listings. The target library listing also serves the rmeta include.
pub(super) const LIBRARIES_END: usize = GLOB_END + 4 * 3 + 1 + 2;

fn glob_reads(segment: rust_glob::Segment) -> impl Iterator<Item = Read> {
    match segment {
        rust_glob::Segment::Missing(path) => [Some(Read::MissingMetadata(path)), None, None, None],
        rust_glob::Segment::Directory {
            path,
            markers: [bazel, build],
            listing,
        } => [
            Some(Read::Directory(path)),
            Some(Read::MissingMetadata(bazel)),
            Some(Read::MissingMetadata(build)),
            listing.map(|profile| Read::Entries(path, profile)),
        ],
    }
    .into_iter()
    .flatten()
}

impl Read {
    fn path(self) -> &'static str {
        match self {
            Self::Root => "",
            Self::Absent(name)
            | Self::Directory(name)
            | Self::MissingMetadata(name)
            | Self::Entries(name, _) => name,
            Self::BuildStat | Self::BuildBytes => "BUILD.bazel",
        }
    }

    // Reuse the sealed body authenticated by rust_files at issuance.
    // Native directory sizes, timestamps and inode numbers aren't semantic.
    fn matches(
        self,
        live: &RepositoryWorkspaceRealization,
        result: &PathObservationResult,
    ) -> bool {
        use PathObservationResult::FileBytes;
        use PathObservationResult::Lstat;
        use PathOperationResult::Missing;
        use PathOperationResult::Present;

        let entry = live.final_state().entry(self.path());
        match (self, entry, result) {
            (Self::Root | Self::Directory(_), Some(dir), Lstat(Present(stat))) => {
                matches!(dir.node(), RepositoryWorkspaceNode::Directory)
                    && stat.kind() == PathNodeKind::Directory
                    && stat.permissions() == i32::from(dir.mode())
            }
            (Self::Absent(_) | Self::MissingMetadata(_), None, Lstat(Missing)) => true,
            (
                Self::Entries(_, profile),
                Some(dir),
                PathObservationResult::DirectoryEntries(Present(entries)),
            ) => {
                matches!(dir.node(), RepositoryWorkspaceNode::Directory)
                    && profile.matches(live.final_state().entries(), entries)
            }
            (Self::BuildStat, Some(file), Lstat(Present(stat))) => {
                file.mode() == 0o755
                    && stat.kind() == PathNodeKind::RegularFile
                    && stat.permissions() == i32::from(file.mode())
                    && matches!(file.node(), RepositoryWorkspaceNode::File(body)
                        if usize::try_from(stat.size()) == Ok(body.len()))
            }
            (Self::BuildBytes, Some(file), FileBytes(Present(bytes))) => {
                matches!(file.node(), RepositoryWorkspaceNode::File(body) if body.equals_slice(bytes))
            }
            _ => false,
        }
    }
}

fn reads() -> impl Iterator<Item = Read> {
    READS
        .into_iter()
        .chain(rust_glob::RUSTC_LIB.into_iter().flat_map(glob_reads))
        .chain([Read::Directory("lib/rustlib/x86_64-unknown-linux-gnu/bin")])
}

// Verify the whole prefix and reject any lookahead. The last request
// belongs to rust-lld. Leave it pending.
pub(super) fn next(
    live: &RepositoryWorkspaceRealization,
    observed: &PathObservationEpoch,
    completed: usize,
) -> Result<NeedPathObservations, NativeDemandSessionError> {
    let anchor = live
        .final_state()
        .resolution_anchor()
        .map_err(|_| refused("invalid_rust_generation_anchor"))?;
    let root = anchor.root();
    let mut pending = None;
    for (index, read) in reads().enumerate() {
        let path = if matches!(read, Read::Root) {
            root.clone()
        } else {
            NormalizedAbsolutePath::new(root.as_path().join(read.path()))
                .map_err(|_| refused("invalid_rust_generation_path"))?
        };
        let operation = match read {
            Read::BuildBytes => PathObservationOperation::FileBytes,
            Read::Entries(..) => PathObservationOperation::DirectoryEntries,
            _ => PathObservationOperation::Lstat,
        };
        let key = PathObservationDemand::new(anchor.namespace(), path, operation);
        match observed.get(&key) {
            Some(value) if index < completed && read.matches(live, value) => {}
            None if index >= completed => {}
            _ => return Err(refused("unexpected_rust_package_observation")),
        }
        if index == completed {
            pending = Some((read, key));
        }
    }
    let (read, key) = pending.ok_or_else(|| refused("excess_rust_package_progress"))?;
    let paths = NeedPathObservations::singleton(key);
    if matches!(read, Read::BuildBytes | Read::Entries(..)) {
        return Ok(paths);
    }
    let logical = match read {
        Read::Root => "REPO.bazel",
        _ => read.path(),
    };
    let path = root.as_path().join(logical);
    let route = AnchoredResolvedPathObservationKey::new(anchor, path)
        .map_err(|_| refused("invalid_rust_generation_path"))?;
    Ok(match read {
        Read::Directory(_) | Read::MissingMetadata(_) => route.prepare_metadata_read(paths),
        _ => route.prepare_file_read(paths),
    })
}

#[test]
fn locked_rust_tools_libraries_share_prefixes_and_stop_before_the_linker() {
    let target = "lib/rustlib/x86_64-unknown-linux-gnu";
    let mut expected = Vec::new();
    for suffix in ["lib", "lib/rustlib", target] {
        expected.push((suffix.to_owned(), "directory"));
        expected.push((format!("{suffix}/BUILD.bazel"), "missing"));
        expected.push((format!("{suffix}/BUILD"), "missing"));
        if suffix == "lib" {
            expected.push((suffix.to_owned(), "listing"));
        }
    }
    expected.extend([
        (format!("{target}/codegen-backends"), "missing"),
        (format!("{target}/lib"), "directory"),
        (format!("{target}/lib/BUILD.bazel"), "missing"),
        (format!("{target}/lib/BUILD"), "missing"),
        (format!("{target}/lib"), "listing"),
        (format!("{target}/bin"), "directory"),
    ]);
    let actual = reads().skip(GLOB_END).map(|read| {
        let operation = match read {
            Read::Directory(_) => "directory",
            Read::MissingMetadata(_) => "missing",
            Read::Entries(..) => "listing",
            _ => panic!("unexpected source read during glob"),
        };
        (read.path().to_owned(), operation)
    });
    assert_eq!(LIBRARIES_END, 24);
    assert!(actual.eq(expected));
}
