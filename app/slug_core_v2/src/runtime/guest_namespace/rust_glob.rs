//! Same-transaction checks for the generated Rust tools globs.
//! Shared literal prefixes and directory listings are observed only once.
use std::ffi::OsStr;

use compact_str::CompactString;
use slug_bzlmod_v2::HostExternalPackageBoundaryKind;
use slug_bzlmod_v2::HostExternalPackageBoundaryObservationKey;
use slug_bzlmod_v2::HostRepositoryPathObservationKey;
use slug_bzlmod_v2::HostRepositorySourceInputDispositionView;
use slug_bzlmod_v2::HostRepositorySourceRoute;
use slug_bzlmod_v2::RepositoryWorkspaceEntry;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceRealization;
use slug_loading_v2::GlobSpec;
use slug_loading_v2::HostCanonicalRepositoryLoadRouteObservationKey;
use slug_loading_v2::PackageListing;
use slug_loading_v2::glob::expand_glob;
use slug_workspace_v2::PathDirectoryEntries;
use slug_workspace_v2::PathDirectoryEntryKind;
use slug_workspace_v2::PathDirectoryListing;
use slug_workspace_v2::PathDirectoryListingObservationKey;
use slug_workspace_v2::ResolvedPathState;

use super::*;

#[path = "rust_targets.rs"]
mod targets;

#[derive(Clone, Copy)]
pub(super) enum Segment {
    Missing(&'static str),
    File(&'static str),
    Directory {
        path: &'static str,
        markers: [&'static str; 2],
        listing: Option<Listing>,
        via_marker: bool,
    },
}

#[derive(Clone, Copy)]
pub(super) struct Listing {
    prefix: &'static str,
    rows: usize,
    subdirectory: Option<&'static str>,
}

macro_rules! directory {
    ($path:literal, $listing:expr) => {
        directory!($path, $listing, false)
    };
    ($path:literal, $listing:expr, $via_marker:expr) => {
        Segment::Directory {
            path: $path,
            markers: [concat!($path, "/BUILD.bazel"), concat!($path, "/BUILD")],
            listing: $listing,
            via_marker: $via_marker,
        }
    };
}

pub(super) const BIN: Listing = Listing {
    prefix: "bin/",
    rows: 10,
    subdirectory: None,
};
const LIB: Listing = Listing {
    prefix: "lib/",
    rows: 4,
    subdirectory: Some("rustlib"),
};
const TARGET_LIB: Listing = Listing {
    prefix: "lib/rustlib/x86_64-unknown-linux-gnu/lib/",
    rows: 37,
    subdirectory: Some("self-contained"),
};

pub(super) const LIBRARY_SEGMENTS: usize = 6;
pub(super) const SEGMENTS: [Segment; LIBRARY_SEGMENTS + 4] = [
    directory!("bin", Some(BIN)),
    directory!("lib", Some(LIB)),
    directory!("lib/rustlib", None),
    directory!("lib/rustlib/x86_64-unknown-linux-gnu", None),
    Segment::Missing("lib/rustlib/x86_64-unknown-linux-gnu/codegen-backends"),
    directory!("lib/rustlib/x86_64-unknown-linux-gnu/lib", Some(TARGET_LIB)),
    directory!(
        "lib/rustlib/x86_64-unknown-linux-gnu/bin",
        Some(Listing {
            prefix: "lib/rustlib/x86_64-unknown-linux-gnu/bin/",
            rows: 18,
            subdirectory: Some("gcc-ld"),
        })
    ),
    // *-ld sees gcc-ld in the parent listing. Its package boundary
    // requests BUILD.bazel before gcc-ld/* walks the literal prefix.
    directory!(
        "lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld",
        Some(Listing {
            prefix: "lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/",
            rows: 4,
            subdirectory: None,
        }),
        true
    ),
    Segment::File("lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-objcopy"),
    directory!(
        "lib/rustlib/x86_64-unknown-linux-gnu/lib/self-contained",
        Some(Listing {
            prefix: "lib/rustlib/x86_64-unknown-linux-gnu/lib/self-contained/",
            rows: 0,
            subdirectory: None,
        })
    ),
];

impl Listing {
    // Both tables are sorted by raw name. Walk only direct children of
    // the sealed subtree and require simultaneous exhaustion.
    pub(super) fn matches(
        self,
        state: &[RepositoryWorkspaceEntry],
        listing: &PathDirectoryEntries,
    ) -> bool {
        let rows = listing.entries();
        if rows.len() != self.rows {
            return false;
        }
        let start = state.partition_point(|entry| entry.path() < self.prefix);
        let mut children = state[start..]
            .iter()
            .map_while(|entry| {
                entry
                    .path()
                    .strip_prefix(self.prefix)
                    .map(|name| (name, entry.node()))
            })
            .filter(|(name, _)| !name.contains('/'));
        let mut expected_dir = self.subdirectory;
        for row in rows {
            let Some((name, node)) = children.next() else {
                return false;
            };
            if row.name().as_os_str() != OsStr::new(name) {
                return false;
            }
            match (row.kind(), node) {
                (PathDirectoryEntryKind::File, RepositoryWorkspaceNode::File(_)) => {
                    if self.prefix == BIN.prefix && name.ends_with(".so") {
                        return false;
                    }
                }
                (PathDirectoryEntryKind::Directory, RepositoryWorkspaceNode::Directory)
                    if expected_dir == Some(name) =>
                {
                    expected_dir = None
                }
                _ => return false,
            }
        }
        expected_dir.is_none() && children.next().is_none()
    }
}

// Generated BUILD.bazel lines 9–18, pinned by rust_files. Independently
// expand the verified regular files with Loading's matcher. This catches
// versioned names and preserves both copies of LLVM at distinct paths.
const PATTERNS: [&str; 5] = [
    "bin/*.so",
    "lib/*.so*",
    "lib/rustlib/x86_64-unknown-linux-gnu/codegen-backends/*.so",
    "lib/rustlib/x86_64-unknown-linux-gnu/lib/*.so*",
    "lib/rustlib/x86_64-unknown-linux-gnu/lib/*.rmeta",
];
const MATCHES: [&str; 6] = [
    "lib/libLLVM-21-rust-1.91.0-nightly.so",
    "lib/libLLVM.so.21.1-rust-1.91.0-nightly",
    "lib/librustc_driver-d4d82e1262b18198.so",
    "lib/rustlib/x86_64-unknown-linux-gnu/lib/libLLVM-21-rust-1.91.0-nightly.so",
    "lib/rustlib/x86_64-unknown-linux-gnu/lib/libLLVM.so.21.1-rust-1.91.0-nightly",
    "lib/rustlib/x86_64-unknown-linux-gnu/lib/libstd-689ca45c0c8af91f.so",
];

fn verify_expansion(files: Vec<CompactString>) -> bool {
    let spec = GlobSpec::new(PATTERNS, [] as [&str; 0], true, true).unwrap();
    let listing = PackageListing::new(files, vec![], vec![], vec![]);
    expand_glob(&listing, &spec).is_ok_and(|paths| paths == MATCHES)
}

pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    issued: &Arc<RepositoryMaterializationRequest>,
    live: &RepositoryWorkspaceRealization,
    segments: &[Segment],
) -> Result<(), NativeDemandSessionError> {
    let key = HostCanonicalRepositoryLoadRouteObservationKey::new(
        issued.id.workspace.clone(),
        issued.id.canonical_repo.clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(route))) = tx.compute(&key).await else {
        return Err(refused("missing_rust_glob_route"));
    };
    let input = route
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| refused("invalid_rust_glob_route"))?
        .input();
    let HostRepositorySourceInputDispositionView::Request(request) = input.view().disposition()
    else {
        return Err(refused("missing_rust_glob_request"));
    };
    if !Arc::ptr_eq(request, issued) && !command.repository_requests_equal(request, issued)? {
        return Err(refused("changed_rust_glob_request"));
    }
    let anchor = live
        .final_state()
        .resolution_anchor()
        .map_err(|_| refused("invalid_rust_generation_anchor"))?;
    let demand = |name: &str, op| {
        let path = NormalizedAbsolutePath::new(anchor.root().as_path().join(name))
            .map_err(|_| refused("invalid_rust_generation_path"))?;
        Ok::<_, NativeDemandSessionError>(PathObservationDemand::new(anchor.namespace(), path, op))
    };
    let observed = |epoch: &PathObservationEpoch, key: &PathObservationDemand| {
        epoch
            .get(key)
            .is_some_and(|value| command.path_observations.get(key) == Some(value))
    };
    let libraries = segments.len() >= LIBRARY_SEGMENTS;
    let mut files = Vec::new();
    for &segment in segments {
        let (path, markers, listing) = match segment {
            Segment::Directory {
                path,
                markers,
                listing,
                ..
            } => (path, markers, listing),
            Segment::Missing(path) | Segment::File(path) => {
                let leaf = demand(path, PathObservationOperation::Lstat)?;
                let key = HostRepositoryPathObservationKey::from_source_route(
                    HostRepositorySourceRoute::canonical(input.clone()),
                    path.into(),
                );
                let Ok(SourcePreparationOutcome::Complete(Ok(value))) = tx.compute(&key).await
                else {
                    return Err(refused("unresolved_rust_glob_path"));
                };
                let resolved = value
                    .result()
                    .as_ref()
                    .as_ref()
                    .map_err(|_| refused("invalid_rust_glob_path"))?
                    .resolved();
                let matches = match (segment, resolved.state()) {
                    (Segment::Missing(_), ResolvedPathState::Missing) => true,
                    (Segment::File(_), ResolvedPathState::Present(stat)) => {
                        matches!(command.path_observations.get(&leaf).map(Arc::as_ref),
                            Some(PathObservationResult::Lstat(PathOperationResult::Present(raw))) if *raw == stat)
                    }
                    _ => false,
                };
                if !matches
                    || resolved.anchor() != Some(&anchor)
                    || resolved.namespace() != anchor.namespace()
                    || resolved.requested_path() != leaf.path()
                    || resolved.real_path() != leaf.path()
                    || !resolved.symlinks().is_empty()
                    || !observed(value.observations(), &leaf)
                {
                    return Err(refused("changed_rust_glob_literal"));
                }
                continue;
            }
        };
        let dir = demand(path, PathObservationOperation::Lstat)?;
        let key = HostExternalPackageBoundaryObservationKey::new_canonical(
            input.clone(),
            PackagePath::parse(path).unwrap(),
        );
        let Ok(SourcePreparationOutcome::Complete(Ok(boundary))) = tx.compute(&key).await else {
            return Err(refused("missing_rust_glob_boundary"));
        };
        if !boundary
            .result()
            .as_ref()
            .is_ok_and(|v| v.kind() == HostExternalPackageBoundaryKind::NoPackage)
            || !observed(boundary.observations(), &dir)
        {
            return Err(refused("changed_rust_glob_boundary"));
        }
        for marker in markers {
            if !observed(
                boundary.observations(),
                &demand(marker, PathObservationOperation::Lstat)?,
            ) {
                return Err(refused("changed_rust_glob_marker"));
            }
        }
        let Some(profile) = listing else { continue };
        let entries = demand(path, PathObservationOperation::DirectoryEntries)?;
        let key =
            PathDirectoryListingObservationKey::new_anchored(anchor.clone(), dir.path().as_path())
                .map_err(|_| refused("invalid_rust_glob_path"))?;
        let Ok(PathOutcome::Complete(Ok(listing))) = tx.compute(&key).await else {
            return Err(refused("missing_rust_glob_listing"));
        };
        let Ok(PathDirectoryListing::Present(actual)) = listing.result() else {
            return Err(refused("invalid_rust_glob_listing"));
        };
        if !observed(listing.observations(), &dir)
            || !observed(listing.observations(), &entries)
            || !matches!(command.path_observations.get(&entries).map(Arc::as_ref),
                Some(PathObservationResult::DirectoryEntries(PathOperationResult::Present(raw))) if actual == raw)
        {
            return Err(refused("changed_rust_glob_listing"));
        }
        if libraries {
            for row in actual
                .entries()
                .iter()
                .filter(|row| row.kind() == PathDirectoryEntryKind::File)
            {
                let name = row
                    .name()
                    .as_os_str()
                    .to_str()
                    .ok_or_else(|| refused("invalid_rust_glob_name"))?;
                files.push(compact_str::format_compact!("{}{name}", profile.prefix));
            }
        }
    }
    if segments.len() == SEGMENTS.len() {
        targets::verify(tx, command, issued, live, files).await?;
    } else if libraries && !verify_expansion(files) {
        return Err(refused("changed_rust_library_matches"));
    }
    Ok(())
}

#[test]
fn locked_rust_tools_libraries_require_exact_paths_and_the_versioned_llvm_files() {
    let mut files = MATCHES.map(CompactString::from).to_vec();
    files.extend(["lib/unrelated.rlib".into(), "bin/rustc".into()]);
    assert!(verify_expansion(files.clone()));
    for index in 0..MATCHES.len() {
        let mut changed = files.clone();
        changed[index] = "lib/replacement.so.1".into();
        assert!(!verify_expansion(changed));
    }
    for extra in [
        "lib/rustlib/x86_64-unknown-linux-gnu/lib/planted.rmeta",
        "lib/rustlib/x86_64-unknown-linux-gnu/codegen-backends/planted.so",
        "bin/planted.so",
    ] {
        let mut changed = files.clone();
        changed.push(extra.into());
        assert!(!verify_expansion(changed));
    }
}

#[test]
fn locked_rust_tools_libraries_compare_direct_names_and_kinds_across_the_subtree() {
    use PathDirectoryEntryKind::Directory;
    use PathDirectoryEntryKind::File;
    use slug_workspace_v2::PathDirectoryEntry;
    use slug_workspace_v2::PathDirectoryName;
    let file = || RepositoryWorkspaceNode::File(vec![1].into());
    let dir = RepositoryWorkspaceNode::Directory;
    let state = [
        ("bin/z", file()),
        ("lib/a.so", file()),
        ("lib/rustlib", dir.clone()),
        ("lib/rustlib-sibling", file()),
        ("lib/rustlib/nested.so", file()),
        ("lib/z.so", file()),
        ("libexec/other", file()),
    ]
    .map(|(path, node)| RepositoryWorkspaceEntry::new(path.into(), 0o755, node).unwrap());
    let rows = [
        ("a.so", File),
        ("rustlib", Directory),
        ("rustlib-sibling", File),
        ("z.so", File),
    ];
    let check = |entries: [(&str, PathDirectoryEntryKind); 4]| {
        let listing = PathDirectoryEntries::new(entries.map(|(name, kind)| {
            PathDirectoryEntry::new(PathDirectoryName::new(name).unwrap(), kind)
        }));
        LIB.matches(&state, &listing)
    };
    assert!(check(rows));
    for (index, replacement) in [
        (1, ("rustlib", File)),
        (2, ("nested.so", File)),
        (3, ("z.so", Directory)),
    ] {
        let mut changed = rows;
        changed[index] = replacement;
        assert!(!check(changed));
    }
}
