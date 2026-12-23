//! Bounded nofollow digest capture. Optional copying writes directly to the
//! selected backing. Only the installed diagnostic may separately retain
//! a bounded preview of requested leaves from the final digest walk.
use std::io::Write;
use std::os::unix::ffi::OsStrExt;

use slug_bzlmod_v2::REPOSITORY_SOURCE_SNAPSHOT_ENTRIES;
use slug_bzlmod_v2::REPOSITORY_SOURCE_SNAPSHOT_NAMES;
use slug_bzlmod_v2::REPOSITORY_SOURCE_SNAPSHOT_PATH;

use super::*;
use crate::runtime::repository_root_io::DigestParent;
use crate::runtime::repository_root_io::FILE_READ_BUFFER_BYTES;
use crate::runtime::repository_root_io::RootedFrame;

#[path = "tree/digest_window.rs"]
mod digest_window;
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[path = "tree/preview.rs"]
pub(super) mod preview;

pub(in crate::runtime::repository_physical_root) struct CapturedTree {
    entries: Vec<Entry>,
    frames: Vec<RootedFrame>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) preview: Option<Box<preview::Preview>>,
    _credit: ResourceCredit,
}

/// The immutable snapshot and the byte credit admitted for its exact allocation.
pub(in crate::runtime::repository_physical_root) struct CapturedSourceState {
    state: State,
    resources: Arc<RepositoryRootResources>,
    credit: ResourceCredit,
}

impl CapturedSourceState {
    pub(in crate::runtime::repository_physical_root) fn matches(
        &self,
        reservation: &Arc<Reservation>,
        resources: &Arc<RepositoryRootResources>,
    ) -> bool {
        Arc::ptr_eq(self.state.reservation(), reservation)
            && Arc::ptr_eq(&self.resources, resources)
    }

    pub(super) fn entries(&self) -> &[Entry] {
        self.state.entries()
    }

    pub(super) fn into_parts(self) -> (State, ResourceCredit) {
        (self.state, self.credit)
    }
}

struct WalkEntry {
    entry: Entry,
    frame: RootedFrame,
}

const WALK_ROW_BYTES: usize = REPOSITORY_SOURCE_SNAPSHOT_ENTRIES * std::mem::size_of::<WalkEntry>();
// CompactString 0.8 stores these short capacities inline in the heap descriptor.
// A spill has a 32-byte minimum on 64-bit, covered by two words per owned string.
const TEXT_STORAGE_BYTES: usize = REPOSITORY_SOURCE_SNAPSHOT_NAMES
    + 2 * REPOSITORY_SOURCE_SNAPSHOT_ENTRIES * (2 * std::mem::size_of::<usize>());

fn spilled_name_bytes(value: &CompactString) -> usize {
    if value.is_heap_allocated() {
        value.capacity()
    } else {
        0
    }
}

pub(super) struct RegularFileFrames {
    frames: Vec<(usize, RootedFrame)>,
    _credit: ResourceCredit,
}

impl RegularFileFrames {
    pub(super) fn get(&self, entry: usize) -> Option<&RootedFrame> {
        let index = self
            .frames
            .binary_search_by_key(&entry, |(index, _)| *index)
            .ok()?;
        Some(&self.frames[index].1)
    }
}

impl CapturedTree {
    pub(super) fn entries(&self) -> &[Entry] {
        &self.entries
    }
    pub(super) fn same_host_capture(&self, other: &Self) -> bool {
        self.entries == other.entries && self.frames == other.frames
    }
    pub(super) fn retain_regular_frames(
        &self,
        resources: &Arc<RepositoryRootResources>,
    ) -> Option<RegularFileFrames> {
        let count = self
            .entries
            .iter()
            .filter(|entry| matches!(entry.node(), Node::File(_)))
            .count();
        if count == 0 {
            return None;
        }
        let allocation = count
            .checked_mul(std::mem::size_of::<(usize, RootedFrame)>())?
            .checked_add(64)?;
        // The complete capture remains paid during fitting and copying. A
        // refused table leaves the sealed owner and ordinary observation intact.
        let credit = resources.reserve(allocation, 0, 0).ok()?;
        let mut frames = walk_storage(count).ok()?;
        frames.extend(
            self.entries
                .iter()
                .zip(&self.frames)
                .enumerate()
                .filter_map(|(index, (entry, frame))| {
                    matches!(entry.node(), Node::File(_)).then_some((index, *frame))
                }),
        );
        Some(RegularFileFrames {
            frames,
            _credit: credit,
        })
    }
    pub(in crate::runtime::repository_physical_root) fn into_state(
        self,
        reservation: Arc<Reservation>,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<CapturedSourceState, PhysicalRootError> {
        let bytes = State::retained_storage_bytes_for(&reservation, &self.entries)
            .map_err(PhysicalRootError::Protocol)?;
        let credit = resources.reserve(bytes, 0, 0)?;
        let state = State::new(reservation, self.entries).map_err(PhysicalRootError::Protocol)?;
        Ok(CapturedSourceState {
            state,
            resources: resources.clone(),
            credit,
        })
    }
}

fn walk_storage<T>(count: usize) -> Result<Vec<T>, PhysicalRootError> {
    let mut rows = Vec::new();
    rows.try_reserve_exact(count)
        .map_err(|_| PhysicalRootError::Resource)?;
    if rows.capacity() != count {
        return Err(PhysicalRootError::Resource);
    }
    Ok(rows)
}

pub(super) fn capture(
    source: &RootIo<'_>,
    reservation: &Arc<Reservation>,
    destination: Option<&RootIo<'_>>,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<CapturedTree, PhysicalRootError> {
    capture_tree(
        source,
        reservation,
        resources,
        scope,
        CaptureAccess::Ordinary(destination, active),
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        None,
    )
}

/// SourceRootBuilder supplies an exclusive populated root or its post-reap
/// read-only successor. Host observation and copying use `capture`.
pub(super) fn capture_native(
    source: &RootIo<'_>,
    reservation: &Arc<Reservation>,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &(dyn Fn() -> bool + Sync),
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] frozen: bool,
) -> Result<CapturedTree, PhysicalRootError> {
    capture_tree(
        source,
        reservation,
        resources,
        scope,
        CaptureAccess::Native(active),
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        frozen
            .then(|| preview::Capture::new(reservation, resources, scope))
            .flatten(),
    )
}

enum CaptureAccess<'a, 'root> {
    Ordinary(Option<&'a RootIo<'root>>, &'a dyn Fn() -> bool),
    Native(&'a (dyn Fn() -> bool + Sync)),
}

fn capture_tree(
    source: &RootIo<'_>,
    reservation: &Arc<Reservation>,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    access: CaptureAccess<'_, '_>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] mut preview: Option<
        preview::Capture,
    >,
) -> Result<CapturedTree, PhysicalRootError> {
    let (destination, active, native): (_, &dyn Fn() -> bool, _) = match access {
        CaptureAccess::Ordinary(destination, active) => (destination, active, None),
        CaptureAccess::Native(active) => (None, active, Some(active)),
    };
    check(scope, active)?;
    let mut credit = resources.reserve(WALK_ROW_BYTES + TEXT_STORAGE_BYTES, 0, 0)?;
    // The native scan can hold one parent alongside a rooted read (up to
    // three temporary FDs). Ordinary copying uses one output FD instead.
    // Lookahead workers reserve their own descriptors.
    let _scratch = resources.reserve(2 * IO_SCRATCH + REPOSITORY_SOURCE_SNAPSHOT_PATH, 8, 0)?;
    let mut directory_path = [0; REPOSITORY_SOURCE_SNAPSHOT_PATH];
    let mut file_buffer = [0; FILE_READ_BUFFER_BYTES];
    let mut walk = walk_storage(REPOSITORY_SOURCE_SNAPSHOT_ENTRIES)?;
    let root = source.root_stat()?;
    if root.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err(PhysicalRootError::Snapshot);
    }
    walk.push(WalkEntry {
        entry: Entry::new(
            CompactString::new(""),
            (root.st_mode & 0o7777) as u16,
            Node::Directory,
        )
        .map_err(PhysicalRootError::Protocol)?,
        frame: (&root).into(),
    });
    let running = || active() && scope.check().is_ok();
    let native_running = native.map(|active| move || active() && scope.check().is_ok());
    let mut digest_window = native_running
        .as_ref()
        .map(|_| digest_window::DigestWindow::new());
    let mut digest_parent: Option<(usize, DigestParent<'_, '_>)> = None;
    let mut total = 0u64;
    let mut names = 0usize;
    let mut spilled_names = 0usize;
    let mut index = 0;
    while index < walk.len() {
        check(scope, active)?;
        let framed = walk[index].frame;
        match walk[index].entry.node() {
            Node::Directory => {
                // Entry validates the path bound. Keep a scratch copy while
                // the directory visitor appends to the walk.
                let path = walk[index].entry.path();
                let bytes = &mut directory_path[..path.len()];
                bytes.copy_from_slice(path.as_bytes());
                let path = std::str::from_utf8(bytes).map_err(|_| PhysicalRootError::Snapshot)?;
                if let Some(target) = destination {
                    target.ensure_directory(Path::new(path), 0o755)?;
                }
                source.read_directory(Path::new(path), &running, |name, stat| {
                    if walk.len() == REPOSITORY_SOURCE_SNAPSHOT_ENTRIES {
                        return Err(io::Error::other("source entry limit"));
                    }
                    let name = name
                        .to_str()
                        .ok_or_else(|| io::Error::other("source path is not UTF-8"))?;
                    let length = path.len() + usize::from(!path.is_empty()) + name.len();
                    names = names
                        .checked_add(length)
                        .filter(|n| *n <= REPOSITORY_SOURCE_SNAPSHOT_NAMES)
                        .ok_or_else(|| io::Error::other("source path limit"))?;
                    let mut joined =
                        CompactString::try_with_capacity(length).map_err(io::Error::other)?;
                    if !path.is_empty() {
                        joined.push_str(path);
                        joined.push('/');
                    }
                    joined.push_str(name);
                    spilled_names = spilled_names
                        .checked_add(spilled_name_bytes(&joined))
                        .filter(|n| *n <= TEXT_STORAGE_BYTES)
                        .ok_or_else(|| io::Error::other("source name storage limit"))?;
                    let node = match stat.st_mode & libc::S_IFMT {
                        libc::S_IFDIR => Node::Directory,
                        libc::S_IFREG
                            if stat.st_nlink == 1
                                && stat.st_size >= 0
                                && stat.st_size as u64 <= 64 * 1024 * 1024 =>
                        {
                            total = total
                                .checked_add(stat.st_size as u64)
                                .filter(|n| *n <= 256 * 1024 * 1024)
                                .ok_or_else(|| io::Error::other("source byte limit"))?;
                            Node::File(
                                FileContentDigest::new([0; 32], stat.st_size as u64)
                                    .ok_or_else(|| io::Error::other("source size"))?,
                            )
                        }
                        libc::S_IFLNK if stat.st_nlink == 1 => {
                            Node::Link(CompactString::new("pending"))
                        }
                        _ => return Err(io::Error::other("source kind or hardlink refused")),
                    };
                    walk.push(WalkEntry {
                        entry: Entry::new(joined, (stat.st_mode & 0o7777) as u16, node)
                            .map_err(|_| io::Error::other("source path refused"))?,
                        frame: stat.into(),
                    });
                    Ok(())
                })?;
            }
            Node::File(_) => {
                let ahead = digest_window
                    .as_mut()
                    .zip(native_running.as_ref())
                    .and_then(|(window, running)| {
                        window.read(source, &walk, index, resources, running, &mut file_buffer)
                    });
                let path = Path::new(walk[index].entry.path());
                let mut output = destination
                    .map(|d| {
                        d.open_write_regular(
                            path,
                            super::super::super::repository_root_io::WriteMode::CreateNew,
                        )
                    })
                    .transpose()?;
                let captured = match ahead {
                    Some(capture) => capture?,
                    None if native.is_some() => {
                        let parent = path.parent().ok_or(PhysicalRootError::Snapshot)?;
                        if !digest_parent.as_ref().is_some_and(|(previous, _)| {
                            Path::new(walk[*previous].entry.path()).parent() == Some(parent)
                        }) {
                            drop(digest_parent.take());
                            let opened = source.open_digest_parent(parent, &running)?;
                            digest_parent = Some((index, opened));
                        }
                        let parent = &digest_parent.as_ref().unwrap().1;
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        let sink = preview.as_mut().and_then(|p| p.sink(path, framed.size));
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        if let Some(sink) = sink {
                            source.read_file_with_buffer(path, &running, &mut file_buffer, sink)?
                        } else {
                            parent.digest_file(path, &running, &mut file_buffer)?
                        }
                        #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
                        parent.digest_file(path, &running, &mut file_buffer)?
                    }
                    None => {
                        source.read_file_with_buffer(path, &running, &mut file_buffer, |bytes| {
                            if let Some(file) = &mut output {
                                crate::runtime::repository_io::source_service::write_counted(
                                    file,
                                    bytes,
                                    &running,
                                    Some(scope),
                                )?;
                            }
                            Ok(())
                        })?
                    }
                };
                if !framed.matches(&captured.metadata) {
                    return Err(PhysicalRootError::Snapshot);
                }
                if let (Some(target), Some(file)) = (destination, output.as_ref()) {
                    target.chmod_regular(file, (framed.mode & 0o7777) as u32)?;
                }
                walk[index].entry.replace_node(Node::File(
                    FileContentDigest::new(captured.digest, framed.size as u64)
                        .ok_or(PhysicalRootError::Snapshot)?,
                ));
            }
            Node::Link(_) => {
                let entry = &mut walk[index].entry;
                let path = Path::new(entry.path());
                let mut buffer = [0u8; 257];
                let target = source.read_link(path, &mut buffer)?;
                let target =
                    std::str::from_utf8(target).map_err(|_| PhysicalRootError::Snapshot)?;
                names = add(names, target.len())?;
                if names > REPOSITORY_SOURCE_SNAPSHOT_NAMES {
                    return Err(PhysicalRootError::Resource);
                }
                if let Some(destination) = destination {
                    destination.symlink_relative(path, Path::new(target))?;
                }
                if !framed.matches(&source.lstat(path)?) {
                    return Err(PhysicalRootError::Snapshot);
                }
                let target =
                    CompactString::try_new(target).map_err(|_| PhysicalRootError::Resource)?;
                spilled_names = add(spilled_names, spilled_name_bytes(&target))?;
                if spilled_names > TEXT_STORAGE_BYTES {
                    return Err(PhysicalRootError::Resource);
                }
                entry.replace_node(Node::Link(target));
            }
        }
        index += 1;
    }
    drop(digest_parent);
    if let Some(target) = destination {
        for WalkEntry { entry, .. } in walk.iter().rev() {
            if matches!(entry.node(), Node::Directory) {
                target.set_mode(Path::new(entry.path()), entry.mode() as u32)?;
            }
        }
    }
    // Preserve canonical path/frame association for the Local Host rewalk and
    // the native sealed owner. Frames never enter the semantic Source state.
    walk.sort_unstable_by(|a, b| a.entry.path().cmp(b.entry.path()));
    // The original walk Vec remains allocated as its entries move to the
    // output. Prepay both output arrays while the walk is still fully covered.
    let output_rows =
        walk.len() * (std::mem::size_of::<Entry>() + std::mem::size_of::<RootedFrame>());
    credit.grow_bytes(output_rows)?;
    let mut entries = walk_storage(walk.len())?;
    let mut frames = walk_storage(walk.len())?;
    for WalkEntry { entry, frame } in walk {
        entries.push(entry);
        frames.push(frame);
    }
    State::retained_storage_bytes_for(reservation, &entries)
        .map_err(PhysicalRootError::Protocol)?;
    check(scope, active)?;
    // The IntoIter and walk storage have dropped. The existing heap strings
    // moved with their rows, so only the observed capacities stay charged.
    credit.shrink_retained_to(add(output_rows, spilled_names)?)?;
    Ok(CapturedTree {
        entries,
        frames,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        preview: preview.and_then(|p| p.finish(reservation)),
        _credit: credit,
    })
}
pub(super) fn observation_storage(
    epoch: &PathObservationEpoch,
) -> Result<usize, PhysicalRootError> {
    epoch
        .observations()
        .iter()
        .try_fold(4096usize, |n, (d, _)| {
            add(n, add(d.path().as_path().as_os_str().len(), 1024)?)
        })
}
