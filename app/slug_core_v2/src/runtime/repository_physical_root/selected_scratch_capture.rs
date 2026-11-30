//! Complete selected scratch bytes from the owned mount after actual reap.
use compact_str::CompactString;
use slug_bzlmod_v2::SelectedScratchBlob;
use slug_bzlmod_v2::SelectedScratchCapturedBytes;
use slug_bzlmod_v2::SelectedScratchCapturedEntry;
use slug_bzlmod_v2::SelectedScratchPrefix;
use slug_bzlmod_v2::SelectedScratchProcessResult;

use super::*;
use crate::runtime::repository_physical_root::process_owner::ReapedCapture;
use crate::runtime::repository_process_wire::MAX_SELECTED_OVERLAYS;
use crate::runtime::repository_root_io::RootedFrame;

pub(in super::super) struct ScratchTree {
    entries: Vec<Entry>,
    _credit: resources::ResourceCredit,
}

struct Entry {
    path: CompactString,
    frame: RootedFrame,
    bytes: Option<Contents>,
}

enum Contents {
    Owned(Vec<u8>),
    Sealed(SelectedScratchBlob),
}

impl Contents {
    #[cfg(test)]
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Owned(bytes) => bytes,
            Self::Sealed(blob) => blob.bytes(),
        }
    }
}

struct Overlay<'a> {
    path: &'a str,
    mode: u32,
    bytes: &'a SelectedScratchBlob,
}

impl ScratchTree {
    pub(in super::super) fn into_result(
        self,
        prefix: SelectedScratchPrefix,
        capture: &ReapedCapture,
    ) -> Result<SelectedScratchProcessResult, PhysicalRootError> {
        let Self { entries, _credit } = self;
        SelectedScratchProcessResult::capture(
            prefix,
            capture.return_code(),
            capture.stdout(),
            capture.stderr(),
            entries
                .into_iter()
                .map(|entry| SelectedScratchCapturedEntry {
                    path: entry.path,
                    mode: entry.frame.mode & 0o7777,
                    bytes: entry.bytes.map(|bytes| match bytes {
                        Contents::Owned(bytes) => SelectedScratchCapturedBytes::Owned(bytes),
                        Contents::Sealed(blob) => SelectedScratchCapturedBytes::Sealed(blob),
                    }),
                }),
        )
        .map_err(|error| {
            if error.is_transient() {
                PhysicalRootError::Resource
            } else {
                PhysicalRootError::Snapshot
            }
        })
    }

    fn lookup(&self, path: &str) -> Option<&Entry> {
        let index = self
            .entries
            .binary_search_by(|entry| entry.path.as_str().cmp(path))
            .ok()?;
        self.entries.get(index)
    }

    #[cfg(test)]
    pub(in super::super) fn entry_for_test(&self, path: &str) -> Option<(u32, Option<&[u8]>)> {
        let entry = self.lookup(path)?;
        Some((
            entry.frame.mode & 0o7777,
            entry.bytes.as_ref().map(Contents::as_slice),
        ))
    }
}

impl SelectedScratchVolume {
    pub(in super::super) fn capture(
        &self,
        overlays: &[std::ffi::CString],
        output_bytes: usize,
        active: &dyn Fn() -> bool,
    ) -> Result<ScratchTree, PhysicalRootError> {
        let scope = &self.scope;
        check(scope, active)?;
        let prefix = self.prefix.prefix();
        let limits = prefix.policy().limits();
        let fixed = add(prefix.occurrence_bytes(), output_bytes)?;
        let bodies = limits
            .max_occurrence_bytes
            .checked_sub(fixed)
            .ok_or(PhysicalRootError::Snapshot)?;
        let resources = &self.mount.resources;
        let _io = resources.reserve(IO_SCRATCH, 3, 0)?;
        if backing_identity_for_quota(&self.root, SELECTED_SCRATCH_QUOTA)? != self.mount.attached {
            return Err(PhysicalRootError::Backing);
        }
        let io = RootIo::new(
            &self.root,
            RootIoLimits {
                max_path_bytes: limits
                    .max_path_bytes
                    .saturating_sub(SELECTED_SCRATCH_ROOT.len() + 1),
                max_name_bytes: 255,
                max_depth: limits.max_depth,
                max_entries: limits.max_entries,
                max_directory_name_bytes: limits.max_descriptor_bytes,
                max_file_bytes: limits.max_file_bytes as u64,
                max_link_bytes: 0,
            },
        )?;
        let mut expected_overlays: [Option<Overlay<'_>>; MAX_SELECTED_OVERLAYS] =
            std::array::from_fn(|_| None);
        for (i, path) in overlays.iter().enumerate() {
            check(scope, active)?;
            let Some(relative) = path
                .to_str()
                .ok()
                .and_then(|path| path.strip_prefix(SELECTED_SCRATCH_ROOT))
                .and_then(|path| path.strip_prefix('/'))
            else {
                return Err(PhysicalRootError::Snapshot);
            };
            let position = prefix
                .entries()
                .binary_search_by(|entry| entry.path().relative().cmp(relative))
                .map_err(|_| PhysicalRootError::Snapshot)?;
            let expected = &prefix.entries()[position];
            let slot = expected_overlays
                .get_mut(i)
                .ok_or(PhysicalRootError::Snapshot)?;
            *slot = Some(Overlay {
                path: relative,
                mode: expected.mode(),
                bytes: expected.blob().ok_or(PhysicalRootError::Snapshot)?,
            });
        }
        let running = || check(scope, active).is_ok();
        let tree = capture(&io, resources, limits, bodies, &expected_overlays, &running)?;
        for overlay in expected_overlays.iter().flatten() {
            if !matches!(
                tree.lookup(overlay.path)
                    .and_then(|entry| entry.bytes.as_ref()),
                Some(Contents::Sealed(_))
            ) {
                return Err(PhysicalRootError::Snapshot);
            }
        }
        if backing_identity_for_quota(&self.root, SELECTED_SCRATCH_QUOTA)? != self.mount.attached {
            return Err(PhysicalRootError::Backing);
        }
        check(scope, active)?;
        Ok(tree)
    }
}

fn capture(
    io: &RootIo<'_>,
    resources: &Arc<RepositoryRootResources>,
    limits: &slug_bzlmod_v2::SelectedScratchLimits,
    mut remaining: usize,
    overlays: &[Option<Overlay<'_>>],
    active: &dyn Fn() -> bool,
) -> Result<ScratchTree, PhysicalRootError> {
    let mut credit = resources.reserve(std::mem::size_of::<ScratchTree>(), 0, 0)?;
    let mut entries = Vec::new();
    snapshot::grow(&mut credit, &mut entries, limits.max_entries)?;
    entries.push(Entry {
        path: "".into(),
        frame: RootedFrame::from(&io.root_stat()?),
        bytes: None,
    });
    let mut descriptor = std::mem::size_of::<Entry>();
    if descriptor > limits.max_descriptor_bytes {
        return Err(PhysicalRootError::Snapshot);
    }
    let mut index = 0;
    let mut name_buffer = [0u8; 4096];
    while index < entries.len() {
        if !active() {
            return Err(PhysicalRootError::Inactive);
        }
        let entry = &entries[index];
        let frame = entry.frame;
        if frame.mode & libc::S_IFMT == libc::S_IFDIR {
            // Directory traversal only records immediate names. Body reads
            // happen later with no recursive directory descriptors on stack.
            let mut visit_error = None;
            let mut parent = [0u8; 4096];
            let parent_len = entry.path.len();
            let separator = usize::from(parent_len != 0);
            parent[..parent_len].copy_from_slice(entry.path.as_bytes());
            name_buffer[..parent_len].copy_from_slice(&parent[..parent_len]);
            if separator != 0 {
                name_buffer[parent_len] = b'/';
            }
            let path =
                Path::new(std::str::from_utf8(&parent[..parent_len]).expect("validated names"));
            io.read_directory(path, active, |name, stat| {
                let visit = (|| {
                    let kind = stat.st_mode & libc::S_IFMT;
                    if kind != libc::S_IFDIR && (kind != libc::S_IFREG || stat.st_nlink != 1) {
                        return Err(PhysicalRootError::Snapshot);
                    }
                    let start = parent_len + separator;
                    let end = start + name.as_bytes().len();
                    name_buffer[start..end].copy_from_slice(name.as_bytes());
                    let path = std::str::from_utf8(&name_buffer[..end])
                        .map_err(|_| PhysicalRootError::Snapshot)?;
                    descriptor = add(descriptor, add(end, std::mem::size_of::<Entry>())?)?;
                    if descriptor > limits.max_descriptor_bytes {
                        return Err(PhysicalRootError::Snapshot);
                    }
                    snapshot::grow(&mut credit, &mut entries, limits.max_entries)?;
                    let allowance = end * 2 + 64;
                    credit
                        .bytes
                        .try_grow(allowance)
                        .map_err(|_| PhysicalRootError::Resource)?;
                    let path = CompactString::from(path);
                    if path.capacity() > allowance {
                        return Err(PhysicalRootError::Resource);
                    }
                    entries.push(Entry {
                        path,
                        frame: RootedFrame::from(stat),
                        bytes: None,
                    });
                    Ok(())
                })();
                if let Err(error) = visit {
                    visit_error = Some(error);
                    return Err(io::Error::other("selected scratch enumeration refused"));
                }
                Ok(())
            })
            .map_err(|error| visit_error.unwrap_or_else(|| error.into()))?;
        } else {
            let size = usize::try_from(frame.size).map_err(|_| PhysicalRootError::Snapshot)?;
            io.admit_file_size(size as u64)?;
            remaining = remaining
                .checked_sub(size)
                .ok_or(PhysicalRootError::Snapshot)?;
            let overlay = overlays
                .iter()
                .flatten()
                .find(|overlay| overlay.path == entry.path.as_str());
            entries[index].bytes = Some(read_body(io, entry, overlay, size, &mut credit, active)?);
        }
        index += 1;
    }
    for entry in &entries {
        if !active() {
            return Err(PhysicalRootError::Inactive);
        }
        if !entry
            .frame
            .matches(&io.lstat(Path::new(entry.path.as_str()))?)
        {
            return Err(PhysicalRootError::Snapshot);
        }
    }
    entries.sort_unstable_by(|left, right| left.path.cmp(&right.path));
    Ok(ScratchTree {
        entries,
        _credit: credit,
    })
}

fn read_body(
    io: &RootIo<'_>,
    entry: &Entry,
    overlay: Option<&Overlay<'_>>,
    size: usize,
    credit: &mut resources::ResourceCredit,
    active: &dyn Fn() -> bool,
) -> Result<Contents, PhysicalRootError> {
    let mut body = if let Some(sealed) = overlay {
        if entry.frame.mode & 0o7777 != sealed.mode || size != sealed.bytes.bytes().len() {
            return Err(PhysicalRootError::Snapshot);
        }
        Contents::Sealed(sealed.bytes.clone())
    } else {
        credit
            .bytes
            .try_grow(size)
            .map_err(|_| PhysicalRootError::Resource)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|_| PhysicalRootError::Resource)?;
        if bytes.capacity() > size {
            return Err(PhysicalRootError::Resource);
        }
        Contents::Owned(bytes)
    };
    let mut read = 0;
    let observed = io.read_file_contents(Path::new(entry.path.as_str()), active, |chunk| {
        if chunk.len() > size - read {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let end = read + chunk.len();
        match &mut body {
            Contents::Owned(bytes) => bytes.extend_from_slice(chunk),
            Contents::Sealed(blob) if &blob.bytes()[read..end] == chunk => {}
            Contents::Sealed(_) => return Err(io::ErrorKind::InvalidData.into()),
        }
        read = end;
        Ok(())
    })?;
    if read != size || !entry.frame.matches(&observed) {
        return Err(PhysicalRootError::Snapshot);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_scratch_capture_keeps_empty_dirs_and_refuses_excess_bytes() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join("empty")).unwrap();
        std::fs::write(directory.path().join("file"), b"exact").unwrap();
        let file = File::open(directory.path()).unwrap();
        let io = RootIo::new(
            &file,
            RootIoLimits {
                max_path_bytes: 4096,
                max_name_bytes: 255,
                max_depth: 32,
                max_entries: 4,
                max_directory_name_bytes: 4096,
                max_file_bytes: 5,
                max_link_bytes: 0,
            },
        )
        .unwrap();
        let resources = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(1 << 20, 8, 1 << 20).unwrap(),
        )
        .unwrap();
        let limits = slug_bzlmod_v2::SelectedScratchLimits::default();
        let base = resources.snapshot().retained_bytes;
        let tree = capture(&io, &resources, &limits, 5, &[], &|| true).unwrap();
        assert!(tree.lookup("empty").unwrap().bytes.is_none());
        assert_eq!(
            tree.lookup("file")
                .unwrap()
                .bytes
                .as_ref()
                .map(Contents::as_slice),
            Some(b"exact".as_slice())
        );
        assert_eq!(tree.entries.len(), 3);
        drop(tree);
        assert!(matches!(
            capture(&io, &resources, &limits, 4, &[], &|| true),
            Err(PhysicalRootError::Snapshot)
        ));
        assert!(matches!(
            capture(&io, &resources, &limits, 5, &[], &|| false),
            Err(PhysicalRootError::Inactive)
        ));
        assert_eq!(resources.snapshot().retained_bytes, base);
    }
}
