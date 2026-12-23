//! The generated rules_rust 0.73.0 package. Repository ignore checks
//! precede BUILD.bazel. Its first glob starts by resolving bin/*.so.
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
    Marker(&'static str),
    BinEntries,
}

const READS: [Read; 5] = [
    Read::Root,
    Read::Absent("REPO.bazel"),
    Read::Absent(".bazelignore"),
    Read::BuildStat,
    Read::BuildBytes,
];
// Bazel checks for a nested package before expanding the wildcard.
// Both BUILD marker lookups carry metadata continuations.
const BIN_GLOB: [Read; 4] = [
    Read::Directory("bin"),
    Read::Marker("bin/BUILD.bazel"),
    Read::Marker("bin/BUILD"),
    Read::BinEntries,
];
pub(super) const SOURCE_END: usize = READS.len();
pub(super) const GLOB_END: usize = SOURCE_END + BIN_GLOB.len();

impl Read {
    fn path(self) -> &'static str {
        match self {
            Self::Root => "",
            Self::Absent(name) | Self::Directory(name) | Self::Marker(name) => name,
            Self::BuildStat | Self::BuildBytes => "BUILD.bazel",
            Self::BinEntries => "bin",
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
            (Self::Absent(_) | Self::Marker(_), None, Lstat(Missing)) => true,
            (
                Self::BinEntries,
                Some(dir),
                PathObservationResult::DirectoryEntries(Present(entries)),
            ) => {
                matches!(dir.node(), RepositoryWorkspaceNode::Directory)
                    && rust_glob::matches_bin(live.final_state().entries(), entries)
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

// Verify the whole prefix and reject any lookahead. The last request
// proves that the root moved past the generated source. Leave it pending.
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
    for (index, read) in READS
        .into_iter()
        .chain(BIN_GLOB)
        .chain([Read::Directory("lib")])
        .enumerate()
    {
        let path = if matches!(read, Read::Root) {
            root.clone()
        } else {
            NormalizedAbsolutePath::new(root.as_path().join(read.path()))
                .map_err(|_| refused("invalid_rust_generation_path"))?
        };
        let operation = match read {
            Read::BuildBytes => PathObservationOperation::FileBytes,
            Read::BinEntries => PathObservationOperation::DirectoryEntries,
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
    if matches!(read, Read::BuildBytes | Read::BinEntries) {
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
        Read::Directory(_) | Read::Marker(_) => route.prepare_metadata_read(paths),
        _ => route.prepare_file_read(paths),
    })
}
