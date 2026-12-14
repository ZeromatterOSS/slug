//! Private bounded transport for the general repository helper. Correlation
//! bytes authenticate one anonymous channel, never semantic root authority.
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::fd::BorrowedFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;

pub(super) const HELPER_ARGUMENT: &str = "--internal-repository-helper-v1";
pub(super) const CONTROL_FD: i32 = 3;
pub(super) const PLAN_FD: i32 = 4;
pub(super) const RESERVED_PREFIX: &str = "/__slug_repositories__";
pub(super) use slug_bzlmod_v2::SELECTED_SCRATCH_GUEST_ROOT as SELECTED_SCRATCH_ROOT;
pub(super) const SELECTED_SCRATCH_QUOTA: (u64, u64) = (128 * 1024 * 1024, 4096);
pub(super) const SELECTED_MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
pub(super) const SELECTED_RUNTIME_ROOT: &str = "/__slug_runtime";
pub(super) const SELECTED_RUNTIME_QUOTA: (u64, u64) = (2 * 1024 * 1024 * 1024, 65_536);
pub(super) const ARCHIVE_READ_GROUP_ROOT: &str = "/__slug_archive_read_group";
pub(super) const MAX_ARCHIVE_READ_GROUP_MEMBERS: usize = 32;
pub(super) const MAX_PLAN: usize = 2 * 1024 * 1024;
pub(super) const MOUNTINFO_ROWS: usize = 2048;
pub(super) const MOUNTINFO_BYTES: usize = 256 * 1024;
pub(super) const MOUNT_PATH_BYTES: usize = 4096;
pub(super) const PROC_MOUNT_ROW_BYTES: usize = 8;
pub(super) const MAX_ITEMS: usize = 8192;
pub(super) const MAX_TIMEOUT_MILLIS: u64 = 27_000;
// Includes encoded+decoded overlap, CString/vector headers and cursor scratch.
// Native callers must reserve this allowance before invoking the codec/worker.
pub(super) const PLAN_RETAINED_BYTES: usize = 8 * 1024 * 1024;
// Header and argv/env/mirror/view counts.
pub(super) const PLAN_FIXED_BYTES: usize = 42 + 4 * 4;
const MAX_PLAN_PATH_BYTES: usize = 4096;
const MAX_METADATA_MIRROR_WIRE_BYTES: usize =
    MAX_MIRROR_TEXT + MAX_MIRRORS * (4 + MIRROR_BIND_BYTES);
// All three path length fields and the largest admitted mirror table.
const METADATA_PLAN_BASE_WIRE_BYTES: usize =
    PLAN_FIXED_BYTES + 3 * 4 + MAX_METADATA_MIRROR_WIRE_BYTES;
const METADATA_PLAN_WIRE_BYTES: usize = METADATA_PLAN_BASE_WIRE_BYTES + 3 * MAX_PLAN_PATH_BYTES;
// Closed plans have no payload or view tables. Bound the parent plan,
// encoding or decoding bytes, helper plan, and projected spawn text by
// four wire-sized copies. The per-mirror allowance covers the collection,
// decoded and spawn tables and the framing overhead. Other setup uses
// the separate process control allowance.
const METADATA_PLAN_RETAINED_BYTES: usize =
    metadata_retained_bytes(METADATA_PLAN_WIRE_BYTES, MAX_MIRRORS);

const fn metadata_retained_bytes(wire_bytes: usize, mirrors: usize) -> usize {
    (4 * wire_bytes + 8 * mirrors * 512).next_multiple_of(4096)
}
// Packing carries only the ordinary closed metadata and up to 32 framed
// archive mount coordinates. Account for both processes' plan/codec buffers,
// including the launch/decoder view and mirror tables and CString storage.
const ARCHIVE_PACK_PLAN_WIRE_BYTES: usize =
    METADATA_PLAN_WIRE_BYTES + MAX_ARCHIVE_READ_GROUP_MEMBERS * (4 + MAX_PLAN_PATH_BYTES + 4 * 8);
const ARCHIVE_PACK_PLAN_RETAINED_BYTES: usize = 2 * 1024 * 1024;
const _: () = assert!(ARCHIVE_PACK_PLAN_WIRE_BYTES <= MAX_PLAN);
const _: () = assert!(
    4 * ARCHIVE_PACK_PLAN_WIRE_BYTES + 8 * (MAX_MIRRORS + MAX_ARCHIVE_READ_GROUP_MEMBERS) * 512
        <= ARCHIVE_PACK_PLAN_RETAINED_BYTES
);
const PLAN_MAGIC: &[u8; 8] = b"SLUG425P";
const PLAN_PREFIX_BYTES: usize = PLAN_MAGIC.len() + 2;
const PLAN_VERSION: u8 = 2;
const MIRROR_BIND: u8 = 1;
const MIRROR_SYMLINK: u8 = 2;
const FRAME_MAGIC: &[u8; 8] = b"SLUG425C";
const FRAME_LEN: usize = 98;
const SEALS: i32 = libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid repository helper protocol",
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum RunMode {
    InitializeArchive = 1,
    FirstExecute = 2,
    ContinueExecute = 3,
    FinalizeArchive = 4,
    FinalizeProcess = 5,
    FinalizeSourceArchive = 6,
    InitializeSelectedScratch = 7,
    InitializeSelectedRuntime = 8,
    FinalizeSelectedRuntime = 9,
    AttachSelectedWorkspace = 10,
    ExecuteSelectedWorkspace = 11,
    ComposeSelectedRuntime = 12,
    ExecuteSelectedWorkspaceWithBase = 13,
    ExecuteSelectedLayeredWorkspace = 14,
    ComposeArchiveOverlay = 15,
    SealArchiveOverlay = 16,
    PrepareArchiveOverlayProcess = 17,
    FirstExecuteLayered = 18,
    ContinueExecuteLayered = 19,
    FinalizeProjectedArchiveLower = 20,
    // The retired mode 21 grew a fixed quota without receiving a growth frame.
    GrowArchiveUpper = 22,
    PackArchiveReadGroup = 23,
    InitializeCompactSourceArchive = 24,
    FinalizeCompactSourceArchive = 25,
}
impl RunMode {
    pub fn is_initialize(self) -> bool {
        matches!(
            self,
            Self::InitializeArchive
                | Self::InitializeCompactSourceArchive
                | Self::InitializeSelectedScratch
                | Self::InitializeSelectedRuntime
        )
    }
    pub fn has_payload(self) -> bool {
        matches!(
            self,
            Self::FirstExecute
                | Self::ContinueExecute
                | Self::FirstExecuteLayered
                | Self::ContinueExecuteLayered
        ) || self.selected_execution()
    }
    pub(super) fn temporary_tmpfs_quota(self) -> (u64, u64) {
        if self.has_payload() && !self.selected_execution() {
            (16 * 1024 * 1024, 4096)
        } else {
            // Closed helpers only use /tmp as mount scaffolding. Selected
            // execution detaches this setup mount in switch_root before launch.
            (1024 * 1024, 512)
        }
    }
    pub(super) fn temporary_backing(self) -> u64 {
        const PAGE_BYTES: u64 = 4096;
        let plan = (self.encoded_plan_limit() as u64).next_multiple_of(PAGE_BYTES);
        // Sealed plan memfd, new root and repository scaffold, private /tmp,
        // /dev and at most one single-page proc mask per mountinfo row.
        // Attached repository data and selected scratch have their own reservations.
        plan + 2 * 1024 * 1024
            + self.temporary_tmpfs_quota().0
            + PAGE_BYTES
            + MOUNTINFO_ROWS as u64 * PAGE_BYTES
    }
    pub(super) fn metadata_plan(self) -> bool {
        !self.has_payload() && !self.selected_workspace() && self != Self::PackArchiveReadGroup
    }
    pub(super) fn closed_plan(self) -> bool {
        self.metadata_plan() || self == Self::PackArchiveReadGroup
    }
    pub(super) fn encoded_plan_limit(self) -> usize {
        if self == Self::PackArchiveReadGroup {
            ARCHIVE_PACK_PLAN_WIRE_BYTES
        } else if self.metadata_plan() {
            METADATA_PLAN_WIRE_BYTES
        } else {
            MAX_PLAN
        }
    }
    pub(super) fn plan_retained_bytes(self) -> usize {
        if self == Self::PackArchiveReadGroup {
            ARCHIVE_PACK_PLAN_RETAINED_BYTES
        } else if self.metadata_plan() {
            METADATA_PLAN_RETAINED_BYTES
        } else {
            PLAN_RETAINED_BYTES
        }
    }
    pub(super) fn metadata_plan_allowance(self, display: &[u8], workspace: &[u8]) -> Option<usize> {
        if !self.metadata_plan() {
            return None;
        }
        metadata_wire_ceiling([display, workspace, display])
            .map(|bytes| metadata_retained_bytes(bytes, MAX_MIRRORS))
    }

    pub fn selected_execution(self) -> bool {
        matches!(
            self,
            Self::ExecuteSelectedWorkspace
                | Self::ExecuteSelectedWorkspaceWithBase
                | Self::ExecuteSelectedLayeredWorkspace
        )
    }
    pub fn selected_workspace(self) -> bool {
        self == Self::AttachSelectedWorkspace || self.selected_execution()
    }
    pub fn returns_selected_base(self) -> bool {
        matches!(
            self,
            Self::ExecuteSelectedWorkspaceWithBase | Self::ComposeSelectedRuntime
        )
    }
    pub fn archive_overlay(self) -> bool {
        matches!(
            self,
            Self::ComposeArchiveOverlay
                | Self::SealArchiveOverlay
                | Self::PrepareArchiveOverlayProcess
                | Self::FirstExecuteLayered
                | Self::ContinueExecuteLayered
        )
    }
    pub fn is_finalize(self) -> bool {
        matches!(
            self,
            Self::FinalizeArchive
                | Self::FinalizeProcess
                | Self::FinalizeSourceArchive
                | Self::FinalizeCompactSourceArchive
                | Self::FinalizeSelectedRuntime
                | Self::ComposeSelectedRuntime
                | Self::ComposeArchiveOverlay
                | Self::SealArchiveOverlay
                | Self::PrepareArchiveOverlayProcess
                | Self::FinalizeProjectedArchiveLower
                | Self::GrowArchiveUpper
                | Self::PackArchiveReadGroup
        )
    }
    pub fn expects_quota(self) -> bool {
        matches!(
            self,
            Self::FirstExecute
                | Self::FinalizeArchive
                | Self::FinalizeSourceArchive
                | Self::FinalizeCompactSourceArchive
                | Self::PrepareArchiveOverlayProcess
                | Self::FirstExecuteLayered
                | Self::SealArchiveOverlay
                | Self::FinalizeProjectedArchiveLower
                | Self::GrowArchiveUpper
        )
    }
    pub(super) fn compact_source_archive(self) -> bool {
        matches!(
            self,
            Self::InitializeCompactSourceArchive | Self::FinalizeCompactSourceArchive
        )
    }

    pub fn selected_root(self) -> Option<&'static str> {
        match self {
            Self::PackArchiveReadGroup => Some(ARCHIVE_READ_GROUP_ROOT),
            Self::InitializeSelectedScratch => Some(SELECTED_SCRATCH_ROOT),
            Self::InitializeSelectedRuntime
            | Self::FinalizeSelectedRuntime
            | Self::FinalizeProjectedArchiveLower
            | Self::ComposeSelectedRuntime
            | Self::AttachSelectedWorkspace
            | Self::ExecuteSelectedWorkspaceWithBase
            | Self::ExecuteSelectedLayeredWorkspace
            | Self::ExecuteSelectedWorkspace => Some(SELECTED_RUNTIME_ROOT),
            _ => None,
        }
    }
}
impl TryFrom<u8> for RunMode {
    type Error = io::Error;
    fn try_from(v: u8) -> io::Result<Self> {
        match v {
            1 => Ok(Self::InitializeArchive),
            2 => Ok(Self::FirstExecute),
            3 => Ok(Self::ContinueExecute),
            4 => Ok(Self::FinalizeArchive),
            5 => Ok(Self::FinalizeProcess),
            6 => Ok(Self::FinalizeSourceArchive),
            7 => Ok(Self::InitializeSelectedScratch),
            8 => Ok(Self::InitializeSelectedRuntime),
            9 => Ok(Self::FinalizeSelectedRuntime),
            10 => Ok(Self::AttachSelectedWorkspace),
            11 => Ok(Self::ExecuteSelectedWorkspace),
            12 => Ok(Self::ComposeSelectedRuntime),
            13 => Ok(Self::ExecuteSelectedWorkspaceWithBase),
            14 => Ok(Self::ExecuteSelectedLayeredWorkspace),
            15 => Ok(Self::ComposeArchiveOverlay),
            16 => Ok(Self::SealArchiveOverlay),
            17 => Ok(Self::PrepareArchiveOverlayProcess),
            18 => Ok(Self::FirstExecuteLayered),
            19 => Ok(Self::ContinueExecuteLayered),
            20 => Ok(Self::FinalizeProjectedArchiveLower),
            22 => Ok(Self::GrowArchiveUpper),
            23 => Ok(Self::PackArchiveReadGroup),
            24 => Ok(Self::InitializeCompactSourceArchive),
            25 => Ok(Self::FinalizeCompactSourceArchive),
            _ => Err(invalid()),
        }
    }
}
pub(super) const MAX_MIRRORS: usize = 128;
pub(super) const MAX_MIRROR_TEXT: usize = 64 * 1024;
pub(super) const MAX_MIRROR_LINK_BYTES: usize = 4096;
pub(super) const FIRST_MIRROR_FD: i32 = 6;
pub(super) const MIRROR_BIND_BYTES: usize = 1 + 8 + 8 + 4;
pub(super) const MAX_VIEWS: usize = 128;
pub(super) const MAX_SELECTED_TOOL_VIEWS: usize = 3;
pub(super) const MAX_SELECTED_OVERLAYS: usize = 3;
pub(super) const MAX_SELECTED_INTERPRETERS: usize = 3;
pub(super) const SELECTED_READ_PATH_BYTES: usize = 4096;
// Includes the scaffold root. Conservative component accounting permits no
// setup allocation to exceed the existing512-inode private scaffold mount.
const MAX_SCAFFOLD_COMPONENTS: usize = 511;
pub(super) struct ViewEntry {
    pub display: CString,
    pub instance: u64,
    pub device: u64,
    pub inode: u64,
    pub mount: u64,
}
pub(super) struct MirrorEntry {
    pub name: CString,
    pub source: MirrorSource,
}
pub(super) enum MirrorSource {
    Bind {
        fd: i32,
        device: u64,
        inode: u64,
        mode: u32,
    },
    Symlink(CString),
}
/// Borrowed executable search from the exact effective environment. This
/// counts the candidate table and the complete NUL-terminated allocations.
pub(super) struct ExecutableCandidates<'a> {
    executable: &'a [u8],
    // No PATH iteration for a spelling containing a slash.
    search_path: Option<&'a [u8]>,
    count: usize,
    retained: usize,
}

impl<'a> ExecutableCandidates<'a> {
    pub(super) fn forecast(
        executable: &'a [u8],
        effective_path: Option<&'a [u8]>,
    ) -> io::Result<Self> {
        let search_path = if executable.contains(&b'/') {
            None
        } else {
            Some(effective_path.unwrap_or(b"/bin:/usr/bin"))
        };
        let mut policy_bytes = 0usize;
        let mut retained = 0usize;
        let mut count = 0usize;
        for directory in candidate_directories(search_path) {
            let (policy, allocation) = candidate_sizes(executable, directory)?;
            count = count.checked_add(1).ok_or_else(invalid)?;
            if search_path.is_some() {
                policy_bytes = policy_bytes.checked_add(policy).ok_or_else(invalid)?;
                if count > MAX_ITEMS || policy > 4096 || policy_bytes > MAX_PLAN {
                    return Err(invalid());
                }
            }
            retained = retained.checked_add(allocation).ok_or_else(invalid)?;
        }
        retained = retained
            .checked_add(
                count
                    .checked_mul(std::mem::size_of::<CString>())
                    .ok_or_else(invalid)?,
            )
            .ok_or_else(invalid)?;
        Ok(Self {
            executable,
            search_path,
            count,
            retained,
        })
    }

    pub(super) fn retained_bytes(&self) -> usize {
        self.retained
    }

    pub(super) fn collect(self) -> io::Result<Vec<CString>> {
        let mut candidates = Vec::new();
        candidates
            .try_reserve_exact(self.count)
            .map_err(|_| invalid())?;
        if candidates.capacity() != self.count {
            return Err(invalid());
        }
        for directory in candidate_directories(self.search_path) {
            let (_, capacity) = candidate_sizes(self.executable, directory)?;
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(capacity).map_err(|_| invalid())?;
            if bytes.capacity() != capacity {
                return Err(invalid());
            }
            if !directory.is_empty() {
                bytes.extend_from_slice(directory);
                bytes.push(b'/');
            }
            bytes.extend_from_slice(self.executable);
            bytes.push(0);
            // Move the exact, full allocation into CString without a growth
            // or trim copy. At worst it is the next live candidate's body.
            debug_assert_eq!(bytes.len(), capacity);
            candidates.push(CString::from_vec_with_nul(bytes).map_err(|_| invalid())?);
        }
        Ok(candidates)
    }
}

fn candidate_directories(search_path: Option<&[u8]>) -> impl Iterator<Item = &[u8]> {
    // Splitting the empty slice produces one cwd component. Literal paths
    // use that same emission path while bypassing the historical search caps.
    search_path.unwrap_or_default().split(|byte| *byte == b':')
}

fn candidate_sizes(executable: &[u8], directory: &[u8]) -> io::Result<(usize, usize)> {
    // The search policy charges a separator even for an empty component.
    let policy = executable
        .len()
        .checked_add(directory.len())
        .and_then(|size| size.checked_add(1))
        .ok_or_else(invalid)?;
    let allocation = policy
        .checked_add(usize::from(!directory.is_empty()))
        .ok_or_else(invalid)?;
    Ok((policy, allocation))
}

pub(super) struct RunPlan {
    pub mode: RunMode,
    pub display: CString,
    pub workspace: CString,
    pub cwd: CString,
    pub argv: Vec<CString>,
    pub env: Vec<CString>,
    pub mirrors: Vec<MirrorEntry>,
    pub views: Vec<ViewEntry>,
    pub selected_overlays: Vec<CString>,
    pub selected_interpreters: Vec<CString>,
    pub nonce: [u8; 16],
    pub index: u64,
    pub timeout_millis: u64,
}
fn absolute(value: &[u8]) -> bool {
    value.starts_with(b"/")
        && value.len() <= MAX_PLAN_PATH_BYTES
        && (value == b"/"
            || value[1..]
                .split(|b| *b == b'/')
                .all(|s| !s.is_empty() && s != b"." && s != b".." && s.len() <= 255))
}
fn metadata_wire_ceiling(paths: [&[u8]; 3]) -> Option<usize> {
    paths
        .into_iter()
        .try_fold(METADATA_PLAN_BASE_WIRE_BYTES, |bytes, path| {
            if !absolute(path) || path.contains(&0) {
                return None;
            }
            bytes.checked_add(path.len())
        })
}

// Both callers either certified the mirror rows during acquisition or ran
// RunPlan::validate. Keep the original path and aggregate wire ceilings.
pub(super) fn metadata_wire_len(paths: [&[u8]; 3], mirrors: &[MirrorEntry]) -> Option<usize> {
    if mirrors.len() > MAX_MIRRORS {
        return None;
    }
    let ceiling = metadata_wire_ceiling(paths)?;
    let mut bytes = ceiling.checked_sub(MAX_METADATA_MIRROR_WIRE_BYTES)?;
    for row in mirrors {
        let source_bytes = match &row.source {
            MirrorSource::Bind { .. } => MIRROR_BIND_BYTES,
            MirrorSource::Symlink(target) => 1 + 4 + target.as_bytes().len(),
        };
        bytes = bytes.checked_add(4 + row.name.as_bytes().len() + source_bytes)?;
    }
    (bytes <= ceiling).then_some(bytes)
}

pub(super) fn closed_plan_wire_len(
    paths: [&[u8]; 3],
    mirrors: &[MirrorEntry],
    views: &[ViewEntry],
) -> Option<usize> {
    if views.len() > MAX_ARCHIVE_READ_GROUP_MEMBERS {
        return None;
    }
    views.iter().try_fold(metadata_wire_len(paths, mirrors)?, |bytes, view| {
        let path = view.display.as_bytes();
        absolute(path).then_some(())?;
        bytes.checked_add(4 + path.len() + 4 * 8)
    })
}

pub(super) fn actual_closed_plan_allowance(
    paths: [&[u8]; 3],
    mirrors: &[MirrorEntry],
    views: &[ViewEntry],
) -> Option<usize> {
    // Both process plans, both codec buffers and the variable part of spawn
    // argv are bounded by the same wire length. The fixed row allowance also
    // covers the parent and helper archive view tables. The original pinned
    // views on the launch owner and the fixed setup have separate credits.
    closed_plan_wire_len(paths, mirrors, views)
        .map(|bytes| metadata_retained_bytes(bytes, mirrors.len() + views.len()))
}

pub(super) fn exact_cstring(bytes: &[u8]) -> io::Result<CString> {
    let len = bytes.len().checked_add(1).ok_or_else(invalid)?;
    let mut owned = Vec::new();
    owned.try_reserve_exact(len).map_err(|_| invalid())?;
    if owned.capacity() != len {
        return Err(invalid());
    }
    owned.extend_from_slice(bytes);
    owned.push(0);
    CString::from_vec_with_nul(owned).map_err(|_| invalid())
}

fn beneath(value: &[u8], parent: &[u8]) -> bool {
    value == parent
        || value
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with(b"/"))
}
fn display_components(value: &[u8]) -> io::Result<usize> {
    if !absolute(value)
        || value == RESERVED_PREFIX.as_bytes()
        || !beneath(value, RESERVED_PREFIX.as_bytes())
    {
        return Err(invalid());
    }
    let components = value[RESERVED_PREFIX.len() + 1..]
        .split(|b| *b == b'/')
        .count();
    if components > 16 {
        return Err(invalid());
    }
    Ok(components)
}
fn plan_mode(bytes: &[u8]) -> io::Result<RunMode> {
    let header = bytes.get(..PLAN_PREFIX_BYTES).ok_or_else(invalid)?;
    if !header.starts_with(PLAN_MAGIC) || header[PLAN_MAGIC.len()] != PLAN_VERSION {
        return Err(invalid());
    }
    RunMode::try_from(header[PLAN_PREFIX_BYTES - 1])
}

impl RunPlan {
    pub(super) fn hello_words(&self) -> [u64; 8] {
        let mut words = [0; 8];
        if self.mode.selected_execution() {
            words[1] = self.mode as u64;
        }
        words
    }

    pub(super) fn hello_ack_words(
        &self,
        quote_proc: bool,
        qualified_clone3: bool,
    ) -> io::Result<[u64; 8]> {
        if (quote_proc && !self.mode.metadata_plan())
            || (qualified_clone3 && !self.mode.selected_execution())
        {
            return Err(invalid());
        }
        let mut words = self.hello_words();
        words[0] = u64::from(quote_proc);
        words[2] = u64::from(qualified_clone3);
        Ok(words)
    }

    pub(super) fn mirror_bind_count(&self) -> usize {
        self.mirrors
            .iter()
            .filter(|row| matches!(row.source, MirrorSource::Bind { .. }))
            .count()
    }

    pub fn validate(&self) -> io::Result<()> {
        let display = self.display.as_bytes();
        if self.mode.compact_source_archive()
            && !display
                .strip_prefix(b"/__slug_repositories__/s1/")
                .is_some_and(|slot| {
                    slot.len() == 64 && slot.iter().all(|&b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                })
        {
            return Err(invalid());
        }
        let selected_exec = self.mode.selected_execution();
        let pack = self.mode == RunMode::PackArchiveReadGroup;
        let selected = self.mode.selected_root();
        let mut scaffold = if let Some(selected) = selected {
            if display != selected.as_bytes() {
                return Err(invalid());
            }
            1
        } else {
            display_components(display)?
        };
        if !absolute(self.workspace.as_bytes())
            || !absolute(self.cwd.as_bytes())
            || !beneath(
                self.cwd.as_bytes(),
                if selected_exec {
                    SELECTED_SCRATCH_ROOT.as_bytes()
                } else {
                    display
                },
            )
            || !(1..=MAX_TIMEOUT_MILLIS).contains(&self.timeout_millis)
            || self.argv.len() > MAX_ITEMS
            || self.env.len() > MAX_ITEMS
            || (!self.mode.has_payload()
                && (!self.argv.is_empty() || !self.env.is_empty() || self.index != 0))
            || (self.mode.has_payload() && self.argv.is_empty())
            || (!self.mode.has_payload() && self.cwd != self.display)
            || self.views.len() > MAX_VIEWS
            || (pack && !(2..=MAX_ARCHIVE_READ_GROUP_MEMBERS).contains(&self.views.len()))
            || (!(pack || self.mode.selected_workspace() || self.mode.has_payload())
                && !self.views.is_empty())
            || (self.mode.selected_workspace() && self.views.len() > MAX_SELECTED_TOOL_VIEWS)
            || (selected_exec && self.index != 0)
        {
            return Err(invalid());
        }
        if self.mode.selected_workspace() {
            if self.selected_overlays.len() > MAX_SELECTED_OVERLAYS
                || self.selected_interpreters.len() > MAX_SELECTED_INTERPRETERS
            {
                return Err(invalid());
            }
            let scratch = SELECTED_SCRATCH_ROOT.as_bytes();
            for (index, overlay) in self.selected_overlays.iter().enumerate() {
                let path = overlay.as_bytes();
                if !absolute(path)
                    || path == scratch
                    || !beneath(path, scratch)
                    || self.selected_overlays[..index].iter().any(|prior| {
                        beneath(path, prior.as_bytes()) || beneath(prior.as_bytes(), path)
                    })
                {
                    return Err(invalid());
                }
            }
            if selected_exec {
                let program = &self.argv[0];
                let path = program.as_bytes();
                if path == b"/"
                    || !absolute(path)
                    || (beneath(path, scratch) && !self.selected_overlays.contains(program))
                {
                    return Err(invalid());
                }
            }
            for (index, interpreter) in self.selected_interpreters.iter().enumerate() {
                let path = interpreter.as_bytes();
                if path == b"/"
                    || !absolute(path)
                    || interpreter.as_bytes_with_nul().len() > SELECTED_READ_PATH_BYTES
                    || beneath(path, scratch)
                    || self.selected_interpreters[..index].contains(interpreter)
                {
                    return Err(invalid());
                }
            }
        } else if !self.selected_overlays.is_empty() || !self.selected_interpreters.is_empty() {
            return Err(invalid());
        }
        for (i, row) in self.views.iter().enumerate() {
            let path = row.display.as_bytes();
            scaffold = scaffold
                .checked_add(display_components(path)?)
                .filter(|n| *n <= MAX_SCAFFOLD_COMPONENTS)
                .ok_or_else(invalid)?;
            // The receiver attests the filesystem and exact root tuple. An
            // overlay root need not use the tmpfs root inode number.
            if row.instance == 0
                || row.inode == 0
                || row.mount == 0
                || beneath(path, display)
                || beneath(display, path)
                || self.views[..i].iter().any(|prior| {
                    prior.instance == row.instance
                        || (prior.device == row.device && prior.inode == row.inode)
                        || beneath(path, prior.display.as_bytes())
                        || beneath(prior.display.as_bytes(), path)
                })
            {
                return Err(invalid());
            }
        }
        let mut names = Vec::new();
        names
            .try_reserve_exact(self.env.len())
            .map_err(|_| invalid())?;
        for item in &self.env {
            let value = item.as_bytes();
            let split = value.iter().position(|b| *b == b'=').ok_or_else(invalid)?;
            // Empty names are accepted by the immutable API and passed literally.
            names.push(&value[..split]);
        }
        names.sort_unstable();
        if names.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(invalid());
        }
        if self.mirrors.len() > MAX_MIRRORS {
            return Err(invalid());
        }
        let mut text = 0usize;
        let mut next_fd = FIRST_MIRROR_FD;
        for (i, row) in self.mirrors.iter().enumerate() {
            let name = row.name.as_bytes();
            if name.is_empty()
                || name.len() > 255
                || name.contains(&b'/')
                || name == b"."
                || name == b".."
                || [
                    b"proc".as_slice(),
                    b"dev",
                    b"tmp",
                    &RESERVED_PREFIX.as_bytes()[1..],
                ]
                .contains(&name)
                || selected.is_some_and(|root| name == &root.as_bytes()[1..])
                || self.mirrors[..i].iter().any(|prior| prior.name == row.name)
            {
                return Err(invalid());
            }
            let link_bytes = match &row.source {
                MirrorSource::Bind {
                    fd, inode, mode, ..
                } => {
                    if *fd != next_fd
                        || *inode == 0
                        || !matches!(*mode & libc::S_IFMT, libc::S_IFDIR | libc::S_IFREG)
                    {
                        return Err(invalid());
                    }
                    next_fd += 1;
                    0
                }
                MirrorSource::Symlink(target) => {
                    let len = target.as_bytes().len();
                    if len == 0 || len > MAX_MIRROR_LINK_BYTES {
                        return Err(invalid());
                    }
                    len
                }
            };
            text = text
                .checked_add(name.len())
                .and_then(|n| n.checked_add(link_bytes))
                .ok_or_else(invalid)?;
            if text > MAX_MIRROR_TEXT {
                return Err(invalid());
            }
        }
        Ok(())
    }
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        self.validate()?;
        let limit = if self.mode.closed_plan() {
            closed_plan_wire_len(
                [
                    self.display.as_bytes(),
                    self.workspace.as_bytes(),
                    self.cwd.as_bytes(),
                ],
                &self.mirrors,
                &self.views,
            )
            .ok_or_else(invalid)?
        } else {
            self.mode.encoded_plan_limit()
        };
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(limit).map_err(|_| invalid())?;
        if bytes.capacity() != limit {
            return Err(invalid());
        }
        bytes.extend_from_slice(PLAN_MAGIC);
        bytes.push(PLAN_VERSION);
        bytes.push(self.mode as u8);
        bytes.extend_from_slice(&self.nonce);
        bytes.extend_from_slice(&self.index.to_le_bytes());
        bytes.extend_from_slice(&self.timeout_millis.to_le_bytes());
        let item = |out: &mut Vec<u8>, value: &[u8]| -> io::Result<()> {
            let end = out
                .len()
                .checked_add(4)
                .and_then(|n| n.checked_add(value.len()))
                .filter(|n| *n <= limit)
                .ok_or_else(invalid)?;
            out.extend_from_slice(
                &u32::try_from(value.len())
                    .map_err(|_| invalid())?
                    .to_le_bytes(),
            );
            out.extend_from_slice(value);
            debug_assert_eq!(out.len(), end);
            Ok(())
        };
        for value in [&self.display, &self.workspace, &self.cwd] {
            item(&mut bytes, value.as_bytes())?;
        }
        for values in [&self.argv, &self.env] {
            if bytes.len() > limit - 4 {
                return Err(invalid());
            }
            bytes.extend_from_slice(&(values.len() as u32).to_le_bytes());
            for value in values {
                item(&mut bytes, value.as_bytes())?;
            }
        }
        if bytes.len() > limit - 4 {
            return Err(invalid());
        }
        bytes.extend_from_slice(&(self.mirrors.len() as u32).to_le_bytes());
        for row in &self.mirrors {
            item(&mut bytes, row.name.as_bytes())?;
            match &row.source {
                MirrorSource::Bind {
                    device,
                    inode,
                    mode,
                    ..
                } => {
                    if bytes.len() > limit - MIRROR_BIND_BYTES {
                        return Err(invalid());
                    }
                    bytes.push(MIRROR_BIND);
                    bytes.extend_from_slice(&device.to_le_bytes());
                    bytes.extend_from_slice(&inode.to_le_bytes());
                    bytes.extend_from_slice(&mode.to_le_bytes());
                }
                MirrorSource::Symlink(target) => {
                    if bytes.len() >= limit {
                        return Err(invalid());
                    }
                    bytes.push(MIRROR_SYMLINK);
                    item(&mut bytes, target.as_bytes())?;
                }
            }
        }
        if bytes.len() > limit - 4 {
            return Err(invalid());
        }
        bytes.extend_from_slice(&(self.views.len() as u32).to_le_bytes());
        for row in &self.views {
            item(&mut bytes, row.display.as_bytes())?;
            if bytes.len() > limit - 32 {
                return Err(invalid());
            }
            for number in [row.instance, row.device, row.inode, row.mount] {
                bytes.extend_from_slice(&number.to_le_bytes());
            }
        }
        if self.mode.selected_workspace() {
            for paths in [&self.selected_overlays, &self.selected_interpreters] {
                if bytes.len() > limit - 4 {
                    return Err(invalid());
                }
                bytes.extend_from_slice(&(paths.len() as u32).to_le_bytes());
                for path in paths {
                    item(&mut bytes, path.as_bytes())?;
                }
            }
        }
        if self.mode.closed_plan() && bytes.len() != limit {
            return Err(invalid());
        }
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() > MAX_PLAN {
            return Err(invalid());
        }
        struct Cursor<'a>(&'a [u8], bool);
        impl<'a> Cursor<'a> {
            fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
                if self.0.len() < n {
                    return Err(invalid());
                }
                let (a, b) = self.0.split_at(n);
                self.0 = b;
                Ok(a)
            }
            fn number(&mut self) -> io::Result<usize> {
                Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()) as usize)
            }
            fn string(&mut self) -> io::Result<CString> {
                let n = self.number()?;
                let bytes = self.take(n)?;
                if self.1 {
                    exact_cstring(bytes)
                } else {
                    CString::new(bytes).map_err(|_| invalid())
                }
            }
            fn array(&mut self, max_items: usize) -> io::Result<Vec<CString>> {
                let n = self.number()?;
                if n > max_items || n > self.0.len() / 4 {
                    return Err(invalid());
                }
                let mut items = Vec::new();
                items.try_reserve_exact(n).map_err(|_| invalid())?;
                for _ in 0..n {
                    items.push(self.string()?);
                }
                Ok(items)
            }
        }
        let mode = plan_mode(bytes)?;
        if bytes.len() > mode.encoded_plan_limit() {
            return Err(invalid());
        }
        let mut c = Cursor(&bytes[PLAN_PREFIX_BYTES..], mode.closed_plan());
        let nonce = c.take(16)?.try_into().unwrap();
        let index = u64::from_le_bytes(c.take(8)?.try_into().unwrap());
        let timeout_millis = u64::from_le_bytes(c.take(8)?.try_into().unwrap());
        let display = c.string()?;
        let workspace = c.string()?;
        let cwd = c.string()?;
        let pack = mode == RunMode::PackArchiveReadGroup;
        let max_items = if mode.has_payload() { MAX_ITEMS } else { 0 };
        let argv = c.array(max_items)?;
        let env = c.array(max_items)?;
        let count = c.number()?;
        if count > MAX_MIRRORS || count > c.0.len() / 9 {
            return Err(invalid());
        }
        let mut mirrors = Vec::new();
        mirrors.try_reserve_exact(count).map_err(|_| invalid())?;
        if mode.closed_plan() && mirrors.capacity() != count {
            return Err(invalid());
        }
        let mut next_fd = FIRST_MIRROR_FD;
        for _ in 0..count {
            let name = c.string()?;
            let source = match c.take(1)?[0] {
                MIRROR_BIND => {
                    let fd = next_fd;
                    next_fd += 1;
                    MirrorSource::Bind {
                        fd,
                        device: u64::from_le_bytes(c.take(8)?.try_into().unwrap()),
                        inode: u64::from_le_bytes(c.take(8)?.try_into().unwrap()),
                        mode: u32::from_le_bytes(c.take(4)?.try_into().unwrap()),
                    }
                }
                MIRROR_SYMLINK => MirrorSource::Symlink(c.string()?),
                _ => return Err(invalid()),
            };
            mirrors.push(MirrorEntry { name, source });
        }
        let count = c.number()?;
        let max_views = if mode.metadata_plan() { 0 } else { MAX_VIEWS };
        if count > max_views
            || count > c.0.len() / 36
            || (pack && !(2..=MAX_ARCHIVE_READ_GROUP_MEMBERS).contains(&count))
        {
            return Err(invalid());
        }
        let mut views = Vec::new();
        views.try_reserve_exact(count).map_err(|_| invalid())?;
        if mode.closed_plan() && views.capacity() != count {
            return Err(invalid());
        }
        for _ in 0..count {
            views.push(ViewEntry {
                display: c.string()?,
                instance: u64::from_le_bytes(c.take(8)?.try_into().unwrap()),
                device: u64::from_le_bytes(c.take(8)?.try_into().unwrap()),
                inode: u64::from_le_bytes(c.take(8)?.try_into().unwrap()),
                mount: u64::from_le_bytes(c.take(8)?.try_into().unwrap()),
            });
        }
        let (selected_overlays, selected_interpreters) = if mode.selected_workspace() {
            (
                c.array(MAX_SELECTED_OVERLAYS)?,
                c.array(MAX_SELECTED_INTERPRETERS)?,
            )
        } else {
            (Vec::new(), Vec::new())
        };
        let plan = Self {
            mode,
            nonce,
            index,
            timeout_millis,
            display,
            workspace,
            cwd,
            argv,
            env,
            mirrors,
            views,
            selected_overlays,
            selected_interpreters,
        };
        if !c.0.is_empty() {
            return Err(invalid());
        }
        plan.validate()?;
        Ok(plan)
    }
    pub fn sealed_file(&self) -> io::Result<File> {
        let bytes = self.encode()?;
        let fd = unsafe {
            libc::memfd_create(
                c"slug-repository-plan".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        file.write_all(&bytes)?;
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, SEALS) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(file)
    }
    pub fn read_sealed(file: &File) -> io::Result<Self> {
        use std::os::unix::fs::FileExt;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || !(PLAN_PREFIX_BYTES as u64..=MAX_PLAN as u64).contains(&metadata.len())
            || unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GET_SEALS) } != SEALS
        {
            return Err(invalid());
        }
        let size = metadata.len() as usize;
        // The memfd is sealed. Read its mode before allocating the wire
        // buffer, including when a malformed plan exceeds a closed mode.
        let mut prefix = [0; PLAN_PREFIX_BYTES];
        file.read_exact_at(&mut prefix, 0)?;
        let mode = plan_mode(&prefix)?;
        if size > mode.encoded_plan_limit() {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_| invalid())?;
        if mode.closed_plan() && bytes.capacity() != size {
            return Err(invalid());
        }
        bytes.resize(size, 0);
        file.read_exact_at(&mut bytes, 0)?;
        let mut extra = [0];
        if file.read_at(&mut extra, size as u64)? != 0 {
            return Err(invalid());
        }
        Self::decode(&bytes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Kind {
    Hello = 1,
    Ready = 2,
    Incoming = 3,
    Quota = 4,
    Successor = 5,
    Ack = 6,
    ExecError = 7,
    Done = 8,
    SetupError = 9,
    HelloAck = 10,
    ViewIncoming = 11,
    ViewSuccessor = 12,
    SelectedScratchIncoming = 13,
    SelectedRead = 14,
    SelectedReadReply = 15,
    SelectedBroker = 16,
    SelectedLowerIncoming = 17,
    SelectedBaseSuccessor = 18,
    ArchiveLower = 19,
    ArchiveUpper = 20,
    ArchiveProcessBudget = 21,
    ArchiveSealQuota = 22,
    ArchiveLowerQuota = 23,
    ArchiveGrowthQuota = 24,
    ProcMountQuote = 25,
    ProcMountGrant = 26,
    SelectedDone = 27,
}
impl TryFrom<u8> for Kind {
    type Error = io::Error;
    fn try_from(v: u8) -> io::Result<Self> {
        match v {
            1 => Ok(Self::Hello),
            2 => Ok(Self::Ready),
            3 => Ok(Self::Incoming),
            4 => Ok(Self::Quota),
            5 => Ok(Self::Successor),
            6 => Ok(Self::Ack),
            7 => Ok(Self::ExecError),
            8 => Ok(Self::Done),
            9 => Ok(Self::SetupError),
            10 => Ok(Self::HelloAck),
            11 => Ok(Self::ViewIncoming),
            12 => Ok(Self::ViewSuccessor),
            13 => Ok(Self::SelectedScratchIncoming),
            14 => Ok(Self::SelectedRead),
            15 => Ok(Self::SelectedReadReply),
            16 => Ok(Self::SelectedBroker),
            17 => Ok(Self::SelectedLowerIncoming),
            18 => Ok(Self::SelectedBaseSuccessor),
            19 => Ok(Self::ArchiveLower),
            20 => Ok(Self::ArchiveUpper),
            21 => Ok(Self::ArchiveProcessBudget),
            22 => Ok(Self::ArchiveSealQuota),
            23 => Ok(Self::ArchiveLowerQuota),
            24 => Ok(Self::ArchiveGrowthQuota),
            25 => Ok(Self::ProcMountQuote),
            26 => Ok(Self::ProcMountGrant),
            27 => Ok(Self::SelectedDone),
            _ => Err(invalid()),
        }
    }
}
/// Selected helper completion from its normal all-child reap. The owner still
/// has to match the observed execs to its authenticated grants and prove EOF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SelectedExecTrace {
    status: u16,
    execs: u32,
    events: u32,
}

impl SelectedExecTrace {
    pub(super) fn new(status: i32, execs: u32, events: u32) -> io::Result<Self> {
        let status = u16::try_from(status).map_err(|_| invalid())?;
        // Each exec has an exit, in addition to the initial stop and all-child reap.
        let minimum_events = execs.checked_mul(2).and_then(|n| n.checked_add(2));
        if status & 0xff != 0 || execs == 0 || minimum_events.is_none_or(|min| events < min) {
            return Err(invalid());
        }
        Ok(Self {
            status,
            execs,
            events,
        })
    }

    pub(super) fn from_words(words: [u64; 8]) -> io::Result<Self> {
        let [status, 1, execs, events, 0, 0, 0, 0] = words else {
            return Err(invalid());
        };
        Self::new(
            i32::try_from(status).map_err(|_| invalid())?,
            u32::try_from(execs).map_err(|_| invalid())?,
            u32::try_from(events).map_err(|_| invalid())?,
        )
    }

    pub(super) fn words(self) -> [u64; 8] {
        [
            self.status.into(),
            1,
            self.execs.into(),
            self.events.into(),
            0,
            0,
            0,
            0,
        ]
    }

    pub(super) fn code(self) -> i32 {
        i32::from(self.status >> 8)
    }

    pub(super) fn descendant_execs(self) -> u32 {
        self.execs - 1
    }
}

/// Exact setup charge for the helper's packed proc alias table. The digest
/// commits the private proc mount and all rows in their encounter order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProcMountQuote {
    words: [u64; 8],
    slab_bytes: usize,
}

impl ProcMountQuote {
    pub(super) fn new(
        rows: usize,
        path_bytes: usize,
        private: u64,
        digest: [u8; 32],
    ) -> io::Result<Self> {
        let mut words = [rows as u64, path_bytes as u64, private, 0, 0, 0, 0, 0];
        for (word, bytes) in words[3..7].iter_mut().zip(digest.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*bytes);
        }
        Self::from_words(words)
    }

    pub(super) fn from_words(words: [u64; 8]) -> io::Result<Self> {
        let rows = usize::try_from(words[0]).map_err(|_| invalid())?;
        let path_bytes = usize::try_from(words[1]).map_err(|_| invalid())?;
        // The full stream also contains the private /proc row.
        if rows >= MOUNTINFO_ROWS
            || words[2] == 0
            || words[7] != 0
            || !(2 * rows..=rows * (MOUNT_PATH_BYTES + 1)).contains(&path_bytes)
        {
            return Err(invalid());
        }
        let slab_bytes = path_bytes
            .checked_add(rows * PROC_MOUNT_ROW_BYTES)
            .filter(|&bytes| bytes <= MOUNTINFO_BYTES)
            .ok_or_else(invalid)?;
        Ok(Self { words, slab_bytes })
    }

    pub(super) fn words(self) -> [u64; 8] {
        self.words
    }

    pub(super) fn slab_bytes(self) -> usize {
        self.slab_bytes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Frame {
    pub kind: Kind,
    pub nonce: [u8; 16],
    pub index: u64,
    pub words: [u64; 8],
}
impl Frame {
    pub fn new(kind: Kind, nonce: [u8; 16], index: u64) -> Self {
        Self {
            kind,
            nonce,
            index,
            words: [0; 8],
        }
    }
    pub fn matches(&self, plan: &RunPlan) -> bool {
        self.nonce == plan.nonce && self.index == plan.index
    }
    fn bytes(&self) -> [u8; FRAME_LEN] {
        let mut b = [0; FRAME_LEN];
        b[..8].copy_from_slice(FRAME_MAGIC);
        b[8] = 1;
        b[9] = self.kind as u8;
        b[10..26].copy_from_slice(&self.nonce);
        b[26..34].copy_from_slice(&self.index.to_le_bytes());
        for (i, v) in self.words.iter().enumerate() {
            b[34 + 8 * i..42 + 8 * i].copy_from_slice(&v.to_le_bytes());
        }
        b
    }
    pub fn decode(b: &[u8]) -> io::Result<Self> {
        if b.len() != FRAME_LEN || &b[..8] != FRAME_MAGIC || b[8] != 1 {
            return Err(invalid());
        }
        let mut f = Self::new(
            Kind::try_from(b[9])?,
            b[10..26].try_into().unwrap(),
            u64::from_le_bytes(b[26..34].try_into().unwrap()),
        );
        for (i, v) in f.words.iter_mut().enumerate() {
            *v = u64::from_le_bytes(b[34 + 8 * i..42 + 8 * i].try_into().unwrap());
        }
        Ok(f)
    }
}
#[repr(C, align(16))]
struct Control([u8; 128]);
pub(super) fn check_socket(fd: BorrowedFd<'_>) -> io::Result<()> {
    let mut domain = 0i32;
    let mut domain_len = std::mem::size_of_val(&domain) as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_DOMAIN,
            (&mut domain as *mut i32).cast(),
            &mut domain_len,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if domain != libc::AF_UNIX || domain_len as usize != std::mem::size_of_val(&domain) {
        return Err(invalid());
    }
    for peer in [false, true] {
        let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        let mut length = std::mem::size_of_val(&address) as libc::socklen_t;
        let result = unsafe {
            if peer {
                libc::getpeername(
                    fd.as_raw_fd(),
                    (&mut address as *mut libc::sockaddr_un).cast(),
                    &mut length,
                )
            } else {
                libc::getsockname(
                    fd.as_raw_fd(),
                    (&mut address as *mut libc::sockaddr_un).cast(),
                    &mut length,
                )
            }
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        if address.sun_family as i32 != libc::AF_UNIX
            || length as usize != std::mem::size_of::<libc::sa_family_t>()
        {
            return Err(invalid());
        }
    }
    let mut kind = 0i32;
    let mut len = std::mem::size_of_val(&kind) as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&mut kind as *mut i32).cast(),
            &mut len,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if kind != libc::SOCK_SEQPACKET || len as usize != std::mem::size_of_val(&kind) {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn send(fd: BorrowedFd<'_>, frame: &Frame, rights: &[BorrowedFd<'_>]) -> io::Result<()> {
    send_body(fd, frame, rights, &[])
}

pub(super) fn send_body(
    fd: BorrowedFd<'_>,
    frame: &Frame,
    rights: &[BorrowedFd<'_>],
    body: &[u8],
) -> io::Result<()> {
    if rights.len() > 3 {
        return Err(invalid());
    }
    let bytes = frame.bytes();
    let mut io = [bytes.as_slice(), body].map(|slice| libc::iovec {
        iov_base: slice.as_ptr().cast_mut().cast(),
        iov_len: slice.len(),
    });
    let mut control = Control([0; 128]);
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = io.as_mut_ptr();
    msg.msg_iovlen = if body.is_empty() { 1 } else { 2 };
    if !rights.is_empty() {
        msg.msg_control = control.0.as_mut_ptr().cast();
        msg.msg_controllen =
            unsafe { libc::CMSG_SPACE((rights.len() * std::mem::size_of::<i32>()) as u32) }
                as usize;
        let c = unsafe { libc::CMSG_FIRSTHDR(&msg) };
        unsafe {
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len =
                libc::CMSG_LEN((rights.len() * std::mem::size_of::<i32>()) as u32) as usize;
            for (i, right) in rights.iter().enumerate() {
                libc::CMSG_DATA(c)
                    .cast::<i32>()
                    .add(i)
                    .write_unaligned(right.as_raw_fd());
            }
        }
    }
    loop {
        let n = unsafe {
            libc::sendmsg(
                fd.as_raw_fd(),
                &msg,
                libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
            )
        };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        return if n as usize == bytes.len() + body.len() {
            Ok(())
        } else {
            Err(invalid())
        };
    }
}
/// Nonblocking receive. Every delivered SCM_RIGHTS descriptor is owned before
/// validation, including an oversized/truncated/malformed/unexpected packet.
pub(super) fn receive(fd: BorrowedFd<'_>) -> io::Result<(Frame, Vec<File>)> {
    let (frame, files, _) = receive_body(fd, &mut [], 3)?;
    Ok((frame, files))
}

pub(super) fn receive_body(
    fd: BorrowedFd<'_>,
    body: &mut [u8],
    max_rights: usize,
) -> io::Result<(Frame, Vec<File>, usize)> {
    if max_rights > 3 {
        return Err(invalid());
    }
    let mut bytes = [0; FRAME_LEN];
    let mut io = [
        libc::iovec {
            iov_base: bytes.as_mut_ptr().cast(),
            iov_len: bytes.len(),
        },
        libc::iovec {
            iov_base: body.as_mut_ptr().cast(),
            iov_len: body.len(),
        },
    ];
    let mut control = Control([0; 128]);
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = io.as_mut_ptr();
    msg.msg_iovlen = if body.is_empty() { 1 } else { 2 };
    if max_rights != 0 {
        msg.msg_control = control.0.as_mut_ptr().cast();
        msg.msg_controllen =
            unsafe { libc::CMSG_LEN((max_rights * std::mem::size_of::<i32>()) as u32) } as usize;
    }
    let n = loop {
        let n = unsafe {
            libc::recvmsg(
                fd.as_raw_fd(),
                &mut msg,
                libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC,
            )
        };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        break n as usize;
    };
    let mut descriptors: [Option<OwnedFd>; 3] = std::array::from_fn(|_| None);
    let mut count = 0;
    let mut bad = false;
    let mut c = unsafe { libc::CMSG_FIRSTHDR(&msg) };
    while !c.is_null() {
        unsafe {
            let header = &*c;
            let base = libc::CMSG_LEN(0) as usize;
            if header.cmsg_level == libc::SOL_SOCKET
                && header.cmsg_type == libc::SCM_RIGHTS
                && header.cmsg_len >= base
            {
                let len = header.cmsg_len - base;
                if len % std::mem::size_of::<i32>() != 0 {
                    bad = true;
                }
                for i in 0..len / std::mem::size_of::<i32>() {
                    let raw = libc::CMSG_DATA(c).cast::<i32>().add(i).read_unaligned();
                    let owner = OwnedFd::from_raw_fd(raw);
                    if count < max_rights {
                        descriptors[count] = Some(owner);
                        count += 1;
                    } else {
                        bad = true;
                        drop(owner);
                    }
                }
            } else {
                bad = true;
            }
            c = libc::CMSG_NXTHDR(&msg, c);
        }
    }
    if n == 0 && count == 0 && !bad && msg.msg_flags & (libc::MSG_CTRUNC | libc::MSG_TRUNC) == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if bad
        || msg.msg_flags & (libc::MSG_CTRUNC | libc::MSG_TRUNC) != 0
        || n < FRAME_LEN
        || n - FRAME_LEN > body.len()
    {
        return Err(invalid());
    }
    let frame = Frame::decode(&bytes)?;
    let mut files = Vec::with_capacity(count);
    for owner in descriptors.iter_mut().take(count) {
        files.push(File::from(owner.take().unwrap()));
    }
    Ok((frame, files, n - FRAME_LEN))
}

#[cfg(test)]
#[path = "repository_process_wire/tests.rs"]
mod tests;
