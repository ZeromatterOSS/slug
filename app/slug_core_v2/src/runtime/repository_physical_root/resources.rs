//! Native lifetime admission. Byte credits reuse the existing descriptor bank;
//! descriptor counts and virtual tmpfs allowance are separate finite counters.
use std::sync::Mutex;
use std::sync::Weak;

use slug_bzlmod_v2::RepositorySourceSnapshotKind;
use slug_workspace_v2::ImageDescriptorBudget;
use slug_workspace_v2::ImageDescriptorReservation;

use super::*;
use crate::runtime::repository_process_wire::RunMode;
#[cfg(all(test, feature = "native-probe-observer"))]
use crate::runtime::probe_observer::native_fd_census::NativeFdSites;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum SelectedLayerRole {
    FullRuntime,
    RuntimeDelta,
    ProjectedArchiveLower,
}

#[derive(Clone, Copy)]
pub(super) enum StandaloneArchiveOpening {
    General,
    Source(RepositorySourceSnapshotKind),
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    CompactImmutableSource,
}

impl StandaloneArchiveOpening {
    fn bytes(self) -> u64 {
        match self {
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            Self::CompactImmutableSource => COMPACT_SOURCE_ARCHIVE_BYTES,
            _ => ARCHIVE_BYTES,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::General => "open_general",
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            Self::CompactImmutableSource => "open_source_immutable",
            Self::Source(kind) => match kind {
                RepositorySourceSnapshotKind::Workspace => "open_source_workspace",
                RepositorySourceSnapshotKind::Local => "open_source_local",
                RepositorySourceSnapshotKind::Immutable => "open_source_immutable",
                RepositorySourceSnapshotKind::Builtin => "open_source_builtin",
            },
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum ReplayReserveSite {
    Caller(&'static std::panic::Location<'static>),
    SelectedLayer(SelectedLayerRole),
    ProcessTemporary(RunMode),
    ArchiveOpening(StandaloneArchiveOpening, u64),
}

impl std::fmt::Display for ReplayReserveSite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Caller(site) => {
                let file = site.file().rsplit('/').next().unwrap_or("?");
                let file = file.strip_suffix(".rs").unwrap_or(file);
                let file = if file.len() <= 32 { file } else { "?" };
                write!(f, "{file}:{}", site.line())
            }
            Self::SelectedLayer(role) => f.write_str(match role {
                SelectedLayerRole::FullRuntime => "selected_runtime_full",
                SelectedLayerRole::RuntimeDelta => "selected_runtime_delta",
                SelectedLayerRole::ProjectedArchiveLower => "projected_archive_lower",
            }),
            Self::ProcessTemporary(mode) => write!(f, "process_{mode:?}"),
            Self::ArchiveOpening(owner, backing) => write!(f, "{}/{backing}", owner.name()),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(in crate::runtime) struct RepositoryRootResourceLimits {
    retained_bytes: usize,
    native_fds: usize,
    backing_bytes: u64,
}
impl RepositoryRootResourceLimits {
    pub fn new(
        retained_bytes: usize,
        native_fds: usize,
        backing_bytes: u64,
    ) -> Result<Self, PhysicalRootError> {
        if retained_bytes == 0
            || retained_bytes > isize::MAX as usize
            || native_fds == 0
            || native_fds > 4096
            || backing_bytes == 0
        {
            return Err(PhysicalRootError::Resource);
        }
        Ok(Self {
            retained_bytes,
            native_fds,
            backing_bytes,
        })
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub(in crate::runtime) struct RepositoryRootResourceSnapshot {
    pub retained_bytes: usize,
    pub peak_retained_bytes: usize,
    pub native_fds: usize,
    pub peak_native_fds: usize,
    pub backing_bytes: u64,
    pub peak_backing_bytes: u64,
}

#[derive(Debug, Default)]
struct Usage {
    fds: usize,
    peak_fds: usize,
    backing: u64,
    peak_backing: u64,
    selected_scratch: usize,
    #[cfg(all(test, feature = "native-probe-observer"))]
    fd_sites: Option<Box<NativeFdSites>>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct ReplaySlots {
    pub(super) fds: usize,
    pub(super) backing: u64,
}

impl ReplaySlots {
    pub(super) fn missing(self, available: Self) -> Self {
        Self {
            fds: self.fds.saturating_sub(available.fds),
            backing: self.backing.saturating_sub(available.backing),
        }
    }

    pub(super) fn any(self) -> bool {
        self.fds != 0 || self.backing != 0
    }

    pub(super) fn add(self, other: Self) -> Self {
        Self {
            fds: self.fds.saturating_add(other.fds),
            backing: self.backing.saturating_add(other.backing),
        }
    }

    pub(super) fn helps(self, needed: Self) -> bool {
        // Every parked payload owns an FD. Prefer a backing refund while
        // needed so one eviction can satisfy both shortages.
        if needed.backing != 0 {
            self.backing != 0
        } else {
            self.fds != 0 && needed.fds != 0
        }
    }
}

#[derive(Debug)]
pub(in crate::runtime) struct RepositoryRootResources {
    limits: RepositoryRootResourceLimits,
    bytes: ImageDescriptorBudget,
    usage: Mutex<Usage>,
    archive_replay: Mutex<Option<Weak<ArchiveReplay>>>,
    #[cfg(all(test, feature = "native-probe-observer"))]
    probe: Option<Weak<crate::runtime::probe_observer::Observer>>,
    // The native bank's own allocation is retained before this credit retires.
    _control: ImageDescriptorReservation,
}

impl RepositoryRootResources {
    pub fn new(limits: RepositoryRootResourceLimits) -> Result<Arc<Self>, PhysicalRootError> {
        let bytes = ImageDescriptorBudget::new(limits.retained_bytes);
        // Existing BudgetInner is three usize-sized fields plus its Arc header.
        // 64 bytes conservatively covers that utility's owner and alignment.
        let control = bytes
            .try_reserve_reported(add(arc_bytes::<Self>()?, 64)?)
            .map_err(PhysicalRootError::retained_budget_error)?;
        #[cfg(all(test, feature = "native-probe-observer"))]
        let probe = crate::runtime::probe_observer::capture()
            .as_ref()
            .map(Arc::downgrade);
        Ok(Arc::new(Self {
            limits,
            bytes,
            usage: Mutex::new(Usage {
                #[cfg(all(test, feature = "native-probe-observer"))]
                fd_sites: probe.as_ref().map(|_| Box::default()),
                ..Usage::default()
            }),
            archive_replay: Mutex::new(None),
            #[cfg(all(test, feature = "native-probe-observer"))]
            probe,
            _control: control,
        }))
    }

    pub(in crate::runtime) fn enable_archive_replay(
        self: &Arc<Self>,
        max_entries: usize,
    ) -> Result<Arc<ArchiveReplay>, PhysicalRootError> {
        let mut current = self
            .archive_replay
            .lock()
            .map_err(|_| PhysicalRootError::Resource)?;
        if current.is_some() {
            return Err(PhysicalRootError::Resource);
        }
        let storage = self.reserve_body_bytes(arc_bytes::<ArchiveReplay>()?)?;
        let owner = Arc::new(ArchiveReplay::new(max_entries, self.clone(), storage)?);
        *current = Some(Arc::downgrade(&owner));
        Ok(owner)
    }

    pub(super) fn archive_replay(&self) -> Option<Arc<ArchiveReplay>> {
        self.archive_replay.lock().ok()?.as_ref()?.upgrade()
    }

    pub(super) fn retire_archive_replay(&self, owner: &ArchiveReplay) {
        let mut current = self
            .archive_replay
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if current
            .as_ref()
            .is_some_and(|replay| std::ptr::eq(replay.as_ptr(), owner))
        {
            // The weak registration drops before the owner's allocation credit.
            *current = None;
        }
    }
    /// Retained byte bank identity for admitting shared data projections.
    pub(in crate::runtime) fn retained_descriptor_budget(&self) -> &ImageDescriptorBudget {
        &self.bytes
    }

    /// Byte-only data coverage; carries no descriptor/backing/domain owner.
    pub(super) fn reserve_body_bytes(
        &self,
        bytes: usize,
    ) -> Result<ImageDescriptorReservation, PhysicalRootError> {
        self.bytes
            .try_reserve_reported(bytes)
            .map_err(PhysicalRootError::retained_budget_error)
    }
    pub(super) fn owns_body_block<T>(
        &self,
        block: &slug_workspace_v2::BudgetedImageBlock<T>,
    ) -> bool {
        block.same_budget(&self.bytes)
    }
    pub fn snapshot(&self) -> RepositoryRootResourceSnapshot {
        let usage = self
            .usage
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        RepositoryRootResourceSnapshot {
            retained_bytes: self.bytes.used_bytes(),
            peak_retained_bytes: self.bytes.peak_reserved_bytes(),
            native_fds: usage.fds,
            peak_native_fds: usage.peak_fds,
            backing_bytes: usage.backing,
            peak_backing_bytes: usage.peak_backing,
        }
    }
    #[track_caller]
    pub(in crate::runtime) fn reserve(
        self: &Arc<Self>,
        bytes: usize,
        fds: usize,
        backing: u64,
    ) -> Result<ResourceCredit, PhysicalRootError> {
        self.reserve_with_site(
            bytes,
            fds,
            backing,
            ReplayReserveSite::Caller(std::panic::Location::caller()),
        )
    }

    #[track_caller]
    pub(super) fn reserve_selected_layer(
        self: &Arc<Self>,
        bytes: usize,
        fds: usize,
        backing: u64,
        role: SelectedLayerRole,
    ) -> Result<ResourceCredit, PhysicalRootError> {
        self.reserve_with_site(bytes, fds, backing, ReplayReserveSite::SelectedLayer(role))
    }

    #[track_caller]
    pub(super) fn reserve_process_temporary(
        self: &Arc<Self>,
        bytes: usize,
        fds: usize,
        mode: RunMode,
    ) -> Result<ResourceCredit, PhysicalRootError> {
        self.reserve_with_site(
            bytes,
            fds,
            mode.temporary_backing(),
            ReplayReserveSite::ProcessTemporary(mode),
        )
    }

    #[cfg_attr(all(test, feature = "native-probe-observer"), track_caller)]
    fn reserve_with_site(
        self: &Arc<Self>,
        bytes: usize,
        fds: usize,
        backing: u64,
        site: ReplayReserveSite,
    ) -> Result<ResourceCredit, PhysicalRootError> {
        let mut result = self.reserve_optional(bytes, fds, backing);
        if let Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used,
            requested,
            limit,
        }) = &result
            && requested <= limit
            && let Some(shortage) = used
                .checked_add(*requested)
                .and_then(|need| need.checked_sub(*limit))
            && let Some(archive) = self.archive_replay()
            && archive.reclaim_packed_encoder(shortage)
        {
            // The encoder is optional. Let the same mandatory allocation
            // retry before its caller publishes a sticky Source refusal.
            result = self.reserve_optional(bytes, fds, backing);
        }
        if matches!(
            &result,
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::NativeDescriptors | NativeResourceBank::BackingBytes,
                ..
            })
        ) && fds <= self.limits.native_fds
            && backing <= self.limits.backing_bytes
            && let Some(archive) = self.archive_replay()
            && archive.reclaim_mandatory(ReplaySlots { fds, backing }, site)
        {
            // Reclaim returns owned credits, not a reservation. A concurrent
            // acquirer may win them; the ordinary bank check remains final.
            return self.reserve_optional(bytes, fds, backing);
        }
        result
    }

    pub(super) fn replay_shortage(&self, requested: ReplaySlots) -> Option<ReplaySlots> {
        let usage = self.usage.lock().ok()?;
        Some(requested.missing(ReplaySlots {
            fds: self.limits.native_fds - usage.fds,
            backing: self.limits.backing_bytes - usage.backing,
        }))
    }

    #[cfg_attr(all(test, feature = "native-probe-observer"), track_caller)]
    pub(in crate::runtime) fn reserve_optional(
        self: &Arc<Self>,
        bytes: usize,
        fds: usize,
        backing: u64,
    ) -> Result<ResourceCredit, PhysicalRootError> {
        self.reserve_slots(bytes, fds, backing, false)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    #[cfg_attr(all(test, feature = "native-probe-observer"), track_caller)]
    pub(super) fn reserve_selected_scratch(
        self: &Arc<Self>,
        bytes: usize,
    ) -> Result<ResourceCredit, PhysicalRootError> {
        let quota = crate::runtime::repository_process_wire::SELECTED_SCRATCH_QUOTA;
        self.reserve_slots(bytes, 1, quota.0, true)
    }

    #[cfg_attr(all(test, feature = "native-probe-observer"), track_caller)]
    fn reserve_slots(
        self: &Arc<Self>,
        bytes: usize,
        fds: usize,
        backing: u64,
        selected_scratch: bool,
    ) -> Result<ResourceCredit, PhysicalRootError> {
        let bytes = self.bytes.try_reserve_reported(bytes).map_err(|error| {
            #[cfg(all(test, feature = "native-probe-observer"))]
            if let slug_workspace_v2::ImageDescriptorBudgetRefusal::Limit {
                used,
                requested,
                limit,
            } = error
                && let Some(observer) = crate::runtime::probe_observer::capture()
            {
                observer.record_retained_refusal(used, requested, limit);
            }
            PhysicalRootError::retained_budget_error(error)
        })?;
        #[cfg(all(test, feature = "native-probe-observer"))]
        let caller = std::panic::Location::caller();
        #[cfg(all(test, feature = "native-probe-observer"))]
        let fd_site;
        {
            let mut usage = self.usage.lock().map_err(|_| PhysicalRootError::Resource)?;
            const SELECTED_SCRATCH_LIMIT: usize = 2;
            if selected_scratch && usage.selected_scratch >= SELECTED_SCRATCH_LIMIT {
                return Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::SelectedScratchSlots,
                    used: usage.selected_scratch as u64,
                    requested: 1,
                    limit: SELECTED_SCRATCH_LIMIT as u64,
                });
            }
            let Some(next_fds) = usage
                .fds
                .checked_add(fds)
                .filter(|v| *v <= self.limits.native_fds)
            else {
                let error = PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::NativeDescriptors,
                    used: usage.fds as u64,
                    requested: fds as u64,
                    limit: self.limits.native_fds as u64,
                };
                #[cfg(all(test, feature = "native-probe-observer"))]
                if let (Some(sites), Some(observer)) = (
                    usage.fd_sites.as_ref(),
                    self.probe.as_ref().and_then(Weak::upgrade),
                ) {
                    let refusal = sites.refusal(usage.fds, fds, self.limits.native_fds, caller);
                    drop(usage);
                    observer.record_native_fd_refusal(refusal);
                }
                return Err(error);
            };
            let Some(next_backing) = usage
                .backing
                .checked_add(backing)
                .filter(|v| *v <= self.limits.backing_bytes)
            else {
                let used = usage.backing;
                drop(usage);
                #[cfg(all(test, feature = "native-probe-observer"))]
                if let Some(observer) = crate::runtime::probe_observer::capture() {
                    observer.record_backing_refusal(used, backing, self.limits.backing_bytes);
                }
                return Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::BackingBytes,
                    used,
                    requested: backing,
                    limit: self.limits.backing_bytes,
                });
            };
            usage.fds = next_fds;
            usage.backing = next_backing;
            usage.peak_fds = usage.peak_fds.max(next_fds);
            usage.peak_backing = usage.peak_backing.max(next_backing);
            usage.selected_scratch += usize::from(selected_scratch);
            #[cfg(all(test, feature = "native-probe-observer"))]
            {
                fd_site = usage
                    .fd_sites
                    .as_mut()
                    .filter(|_| fds != 0)
                    .map(|sites| sites.reserve(caller, fds));
            }
        }
        Ok(ResourceCredit {
            bytes,
            slots: SlotCredit {
                resources: self.clone(),
                fds,
                backing,
                selected_scratch,
                #[cfg(all(test, feature = "native-probe-observer"))]
                fd_site,
            },
        })
    }
}

#[cfg(all(test, feature = "native-probe-observer"))]
#[test]
fn native_fd_refusal_reports_the_worker_reservation() {
    let probe = crate::runtime::probe_observer::ProbeGuard::install_for_test().unwrap();
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(1 << 20, 4, 4096).unwrap())
            .unwrap();
    let primary_line = line!() + 1;
    let mut primary = resources.reserve(0, 4, 0).unwrap();
    primary.retain_descriptor_slots(3).unwrap();
    let moved = primary.split_descriptor_credit(2).unwrap();
    let secondary_line = line!() + 1;
    let secondary = resources.reserve(0, 1, 0).unwrap();
    drop(primary);
    let worker_bank = resources.clone();
    let caller_line = std::thread::spawn(move || {
        let line = line!() + 1;
        let refused = worker_bank.reserve(0, 2, 0);
        assert!(matches!(
            refused,
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::NativeDescriptors,
                ..
            })
        ));
        line
    })
    .join()
    .unwrap();
    let report = probe.observer().workspace_setup_report();
    assert_eq!(
        report["last_native_fd_refusal"],
        serde_json::json!({
            "live": 3, "requested": 2, "limit": 4, "file": "resources.rs", "line": caller_line,
            "owners": {
                "columns": ["file", "line", "slots"],
                "rows": [["resources.rs", primary_line, 2], ["resources.rs", secondary_line, 1]],
                "other_slots": 0,
            },
        })
    );
    drop(moved);
    assert!(matches!(
        resources.reserve(0, 4, 0),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::NativeDescriptors,
            ..
        })
    ));
    let report = probe.observer().workspace_setup_report();
    assert_eq!(
        report["last_native_fd_refusal"]["owners"]["rows"],
        serde_json::json!([["resources.rs", secondary_line, 1]])
    );
    drop(secondary);
}

#[derive(Debug)]
struct SlotCredit {
    resources: Arc<RepositoryRootResources>,
    fds: usize,
    backing: u64,
    selected_scratch: bool,
    #[cfg(all(test, feature = "native-probe-observer"))]
    fd_site: Option<u8>,
}
impl SlotCredit {
    fn release_descriptors(&self, usage: &mut Usage, count: usize) {
        usage.fds -= count;
        #[cfg(all(test, feature = "native-probe-observer"))]
        if count != 0
            && let Some(site) = self.fd_site
        {
            usage.fd_sites.as_mut().unwrap().release(site, count);
        }
    }
}
impl Drop for SlotCredit {
    fn drop(&mut self) {
        let mut usage = self
            .resources
            .usage
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        self.release_descriptors(&mut usage, self.fds);
        usage.backing -= self.backing;
        usage.selected_scratch -= usize::from(self.selected_scratch);
    }
}

#[derive(Debug)]
pub(in crate::runtime) struct ResourceCredit {
    pub(super) bytes: ImageDescriptorReservation,
    slots: SlotCredit,
}

impl ResourceCredit {
    #[cfg(all(
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(in crate::runtime) fn retained_bytes_in(
        &self,
        resources: &RepositoryRootResources,
    ) -> Option<usize> {
        self.uses_retained_bank(resources)
            .then(|| self.bytes.charged_bytes())
    }

    pub(super) fn uses_retained_bank(&self, resources: &RepositoryRootResources) -> bool {
        self.bytes.same_budget(&resources.bytes)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn covers_retained_bytes(
        &self,
        resources: &RepositoryRootResources,
        bytes: usize,
    ) -> bool {
        self.uses_retained_bank(resources) && self.bytes.charged_bytes() >= bytes
    }

    /// Admit reuse of allocation storage without borrowing other resource axes.
    pub(in crate::runtime) fn covers_retained_only(
        &self,
        resources: &RepositoryRootResources,
        bytes: usize,
    ) -> bool {
        self.uses_retained_bank(resources)
            && self.slots.fds == 0
            && self.slots.backing == 0
            && !self.slots.selected_scratch
            && self.bytes.charged_bytes() >= bytes
    }

    pub(super) fn replay_slots(&self) -> ReplaySlots {
        ReplaySlots {
            fds: self.slots.fds,
            backing: self.slots.backing,
        }
    }

    pub(in crate::runtime) fn split_retained_bytes(
        &mut self,
        bytes: usize,
    ) -> Result<ImageDescriptorReservation, PhysicalRootError> {
        self.bytes
            .try_split_off(bytes)
            .map_err(|_| PhysicalRootError::Resource)
    }

    pub(in crate::runtime) fn shrink_retained_to(
        &mut self,
        retained: usize,
    ) -> Result<(), PhysicalRootError> {
        self.bytes
            .shrink_to(retained)
            .map_err(|_| PhysicalRootError::Resource)
    }

    pub(super) fn grow_bytes(&mut self, additional: usize) -> Result<(), PhysicalRootError> {
        self.bytes
            .try_grow_reported(additional)
            .map_err(PhysicalRootError::retained_budget_error)
    }

    /// Separate descriptor lifetime from a backing that will have data-only
    /// owners. This moves the existing debit without reserving another FD.
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn take_descriptor_credit(&mut self) -> Result<Self, PhysicalRootError> {
        self.split_descriptor_credit(self.slots.fds)
    }

    pub(super) fn split_descriptor_credit(
        &mut self,
        count: usize,
    ) -> Result<Self, PhysicalRootError> {
        let remaining = self
            .slots
            .fds
            .checked_sub(count)
            .ok_or(PhysicalRootError::Resource)?;
        let mut descriptors = self.slots.resources.reserve_optional(0, 0, 0)?;
        descriptors.slots.fds = count;
        #[cfg(all(test, feature = "native-probe-observer"))]
        {
            descriptors.slots.fd_site = self.slots.fd_site;
        }
        self.slots.fds = remaining;
        Ok(descriptors)
    }

    /// Assign one captured file its prepaid descriptor and backing. Keep the
    /// backing separate so an unconfirmed unlink can retain only that credit.
    pub(super) fn take_capture_credits(
        &mut self,
        retained: usize,
        backing: u64,
    ) -> Result<(Self, Self), PhysicalRootError> {
        if self.slots.selected_scratch {
            return Err(PhysicalRootError::Resource);
        }
        let remaining_fds = self
            .slots
            .fds
            .checked_sub(1)
            .ok_or(PhysicalRootError::Resource)?;
        let remaining_backing = self
            .slots
            .backing
            .checked_sub(backing)
            .ok_or(PhysicalRootError::Resource)?;
        let mut control = self.slots.resources.reserve(retained, 0, 0)?;
        let storage = Self {
            bytes: self.split_retained_bytes(0)?,
            slots: SlotCredit {
                resources: self.slots.resources.clone(),
                fds: 0,
                backing,
                selected_scratch: false,
                #[cfg(all(test, feature = "native-probe-observer"))]
                fd_site: None,
            },
        };
        control.slots.fds = 1;
        #[cfg(all(test, feature = "native-probe-observer"))]
        {
            control.slots.fd_site = self.slots.fd_site;
        }
        self.slots.fds = remaining_fds;
        self.slots.backing = remaining_backing;
        Ok((control, storage))
    }

    /// Return surplus slots after the transient descriptors have closed.
    pub(super) fn retain_descriptor_slots(
        &mut self,
        retained: usize,
    ) -> Result<(), PhysicalRootError> {
        let released = self
            .slots
            .fds
            .checked_sub(retained)
            .ok_or(PhysicalRootError::Resource)?;
        if released == 0 {
            return Ok(());
        }
        let mut usage = self
            .slots
            .resources
            .usage
            .lock()
            .map_err(|_| PhysicalRootError::Resource)?;
        self.slots.release_descriptors(&mut usage, released);
        self.slots.fds = retained;
        Ok(())
    }

    pub(super) fn refund_backing_above(&mut self, occupied: u64) -> Result<(), PhysicalRootError> {
        if occupied >= self.slots.backing {
            return Ok(());
        }
        let unused = self.slots.backing - occupied;
        let mut usage = self
            .slots
            .resources
            .usage
            .lock()
            .map_err(|_| PhysicalRootError::Resource)?;
        usage.backing = usage
            .backing
            .checked_sub(unused)
            .ok_or(PhysicalRootError::Resource)?;
        self.slots.backing = occupied;
        Ok(())
    }

    pub(super) fn grow_optional_backing(&mut self, extra: u64) -> Result<(), PhysicalRootError> {
        let resources = &self.slots.resources;
        let mut usage = resources
            .usage
            .lock()
            .map_err(|_| PhysicalRootError::Resource)?;
        let backing = usage
            .backing
            .checked_add(extra)
            .filter(|bytes| *bytes <= resources.limits.backing_bytes)
            .ok_or(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::BackingBytes,
                used: usage.backing,
                requested: extra,
                limit: resources.limits.backing_bytes,
            })?;
        self.slots.backing += extra;
        usage.backing = backing;
        usage.peak_backing = usage.peak_backing.max(backing);
        Ok(())
    }
}

#[cfg(test)]
impl ResourceCredit {
    pub(in crate::runtime) fn retained_bytes_for_test(&self) -> usize {
        self.bytes.charged_bytes()
    }
}

#[cfg(all(test, feature = "native-probe-observer"))]
impl ResourceCredit {
    pub(super) fn backing_bytes_for_probe(&self) -> u64 {
        self.slots.backing
    }
}

/// Shared lifetime credit for ONE selected backing. Contains no descriptor,
/// reader, mutation or namespace authority and never enters DICE.
#[derive(Debug)]
pub(super) struct RepositoryRootBacking {
    resources: Arc<RepositoryRootResources>,
    // Layered views hold the immutable lower charge through every backing pin.
    _archive_lower: Option<Arc<ResourceCredit>>,
    state: Mutex<BackingState>,
}
#[derive(Debug)]
struct BackingState {
    mode: RepositoryWorkspaceMode,
    writable_bytes: u64,
    frozen_archive_quota: Option<FrozenArchiveQuota>,
    binding: Option<(RootIdentity, Arc<RepositoryWorkspaceReservation>)>,
    // Stable spelling/domain claims follow every builder/root/token pin. They
    // contain no IO authority and keep collision control alive for old readers.
    claim: Option<Arc<crate::runtime::repository_io::reservations::SourceRootClaim>>,
    source_binding: Option<(
        RootIdentity,
        Arc<slug_bzlmod_v2::RepositorySourceSnapshotReservation>,
    )>,
    source_snapshot_claim:
        Option<Arc<crate::runtime::repository_io::source_snapshots::SourceSnapshotClaim>>,
    // Binding payload precedes the sole quota/control credit on destruction.
    credit: ResourceCredit,
}
impl RepositoryRootBacking {
    pub(super) fn new(
        resources: &Arc<RepositoryRootResources>,
        mode: RepositoryWorkspaceMode,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        Self::new_inner(resources, mode, None, None)
    }

    pub(super) fn new_standalone_archive(
        resources: &Arc<RepositoryRootResources>,
        opening: StandaloneArchiveOpening,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        Self::new_inner(
            resources,
            RepositoryWorkspaceMode::Archive,
            None,
            Some(opening),
        )
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn new_layered_archive(
        resources: &Arc<RepositoryRootResources>,
        lower: Arc<ResourceCredit>,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        if !Arc::ptr_eq(resources, &lower.slots.resources) || lower.slots.fds != 0 {
            return Err(PhysicalRootError::Backing);
        }
        Self::new_inner(resources, RepositoryWorkspaceMode::Archive, Some(lower), None)
    }

    fn new_inner(
        resources: &Arc<RepositoryRootResources>,
        mode: RepositoryWorkspaceMode,
        archive_lower: Option<Arc<ResourceCredit>>,
        opening: Option<StandaloneArchiveOpening>,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        let bytes = if archive_lower.is_some() {
            PROJECTED_ARCHIVE_UPPER_QUOTA.0
        } else {
            opening.map_or_else(|| quota(mode).0, StandaloneArchiveOpening::bytes)
        };
        let retained = arc_bytes::<Self>()?;
        let credit = match opening {
            Some(owner) => resources.reserve_with_site(
                retained,
                0,
                bytes,
                ReplayReserveSite::ArchiveOpening(owner, bytes),
            )?,
            None => resources.reserve(retained, 0, bytes)?,
        };
        Ok(Arc::new(Self {
            resources: resources.clone(),
            _archive_lower: archive_lower,
            state: Mutex::new(BackingState {
                mode,
                writable_bytes: bytes,
                frozen_archive_quota: None,
                binding: None,
                claim: None,
                source_binding: None,
                source_snapshot_claim: None,
                credit,
            }),
        }))
    }
    pub(super) fn bind_claim(
        &self,
        reservation: &RepositoryWorkspaceReservation,
        claim: Arc<crate::runtime::repository_io::reservations::SourceRootClaim>,
    ) -> Result<(), PhysicalRootError> {
        if !claim.matches_reservation(reservation) || !claim.belongs_to(&self.resources) {
            return Err(PhysicalRootError::Reservation);
        }
        let mut state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        if state.source_binding.is_some()
            || state.source_snapshot_claim.is_some()
            || state
                .binding
                .as_ref()
                .is_some_and(|(_, prior)| prior.as_ref() != reservation)
        {
            return Err(PhysicalRootError::Reservation);
        }
        if let Some(prior) = &state.claim {
            if !Arc::ptr_eq(prior, &claim) {
                return Err(PhysicalRootError::Reservation);
            }
        } else {
            state.claim = Some(claim);
        }
        Ok(())
    }
    pub(super) fn source_claim(
        &self,
    ) -> Option<Arc<crate::runtime::repository_io::reservations::SourceRootClaim>> {
        self.state.lock().ok()?.claim.clone()
    }
    pub(super) fn belongs_to(&self, resources: &Arc<RepositoryRootResources>) -> bool {
        Arc::ptr_eq(&self.resources, resources)
    }
    pub(super) fn matches(
        &self,
        resources: &Arc<RepositoryRootResources>,
        mode: RepositoryWorkspaceMode,
    ) -> Result<(), PhysicalRootError> {
        let state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        if !Arc::ptr_eq(&self.resources, resources)
            || state.mode != mode
            || state.frozen_archive_quota.is_some()
            || state.credit.slots.backing != state.writable_bytes
        {
            return Err(PhysicalRootError::Backing);
        }
        Ok(())
    }
    pub(super) fn matches_data(
        &self,
        resources: &Arc<RepositoryRootResources>,
        mode: RepositoryWorkspaceMode,
        frozen: Option<FrozenArchiveQuota>,
    ) -> Result<(), PhysicalRootError> {
        let state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        if !Arc::ptr_eq(&self.resources, resources)
            || state.mode != mode
            || state.frozen_archive_quota != frozen
            || frozen.is_some() && mode != RepositoryWorkspaceMode::Archive
            || state.credit.slots.backing
                != frozen.map_or(state.writable_bytes, |class| class.bytes())
        {
            return Err(PhysicalRootError::Backing);
        }
        Ok(())
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn freeze_archive(
        &self,
        proof: &super::mount_lease::readonly_quota::VerifiedReadOnlyCompaction<'_>,
    ) -> Result<(), PhysicalRootError> {
        self.freeze_bound_archive(proof.class(), false, |identity, reservation| {
            proof.matches_binding(self, identity, reservation)
        })
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn freeze_layered_archive(
        &self,
        proof: &super::mount_lease::selected_runtime_volume::archive_overlay::VerifiedLayeredArchiveFreeze<'_>,
    ) -> Result<(), PhysicalRootError> {
        self.freeze_bound_archive(proof.class(), true, |identity, reservation| {
            proof.matches_binding(self, identity, reservation)
        })
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn freeze_bound_archive(
        &self,
        class: FrozenArchiveQuota,
        layered: bool,
        matches: impl FnOnce(RootIdentity, &Arc<RepositoryWorkspaceReservation>) -> bool,
    ) -> Result<(), PhysicalRootError> {
        let mut state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        let (identity, reservation) = state.binding.as_ref().ok_or(PhysicalRootError::Backing)?;
        if state.mode != RepositoryWorkspaceMode::Archive
            || state.frozen_archive_quota.is_some()
            || state.source_binding.is_some()
            || state.credit.slots.backing != state.writable_bytes
            || self._archive_lower.is_some() != layered
            || !matches(*identity, reservation)
        {
            return Err(PhysicalRootError::Backing);
        }
        let delta = state
            .writable_bytes
            .checked_sub(class.bytes())
            .ok_or(PhysicalRootError::Resource)?;
        let mut usage = self
            .resources
            .usage
            .lock()
            .map_err(|_| PhysicalRootError::Resource)?;
        if usage.backing < state.credit.slots.backing {
            return Err(PhysicalRootError::Resource);
        }
        usage.backing = usage
            .backing
            .checked_sub(delta)
            .ok_or(PhysicalRootError::Resource)?;
        state.credit.slots.backing = class.bytes();
        state.frozen_archive_quota = Some(class);
        Ok(())
    }
    pub(super) fn bind(
        &self,
        identity: RootIdentity,
        reservation: &Arc<RepositoryWorkspaceReservation>,
    ) -> Result<(), PhysicalRootError> {
        let mut state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        if state.source_binding.is_some() || state.source_snapshot_claim.is_some() {
            return Err(PhysicalRootError::Reservation);
        }
        if let Some((selected, owner)) = &state.binding {
            if *selected != identity || owner != reservation {
                return Err(PhysicalRootError::Backing);
            }
            return Ok(());
        }
        let retained = reservation
            .retained_storage_bytes()
            .map_err(|_| PhysicalRootError::Resource)?;
        state.credit.grow_bytes(retained)?;
        state.binding = Some((identity, reservation.clone()));
        Ok(())
    }
}

impl RepositoryRootBacking {
    /// Source-only irreversible accounting transition. The proof is minted
    /// after actual reap, complete Source seal and exact readonly acceptance.
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn freeze_source_archive(
        &self,
        proof: &super::mount_lease::source::readonly_quota::VerifiedSourceReadOnlyCompaction<'_>,
    ) -> Result<(), PhysicalRootError> {
        let mut state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        let (identity, reservation) = state
            .source_binding
            .as_ref()
            .ok_or(PhysicalRootError::Backing)?;
        let claim = state
            .source_snapshot_claim
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        if state.mode != RepositoryWorkspaceMode::Archive
            || state.frozen_archive_quota.is_some()
            || state.binding.is_some()
            || state.claim.is_some()
            || state.writable_bytes != proof.opening_bytes()
            || state.credit.slots.backing != state.writable_bytes
            || !proof.matches_binding(self, *identity, reservation, claim)
        {
            return Err(PhysicalRootError::Backing);
        }
        let class = proof.class();
        let delta = state
            .writable_bytes
            .checked_sub(class.bytes())
            .ok_or(PhysicalRootError::Resource)?;
        let mut usage = self
            .resources
            .usage
            .lock()
            .map_err(|_| PhysicalRootError::Resource)?;
        if usage.backing < state.credit.slots.backing {
            return Err(PhysicalRootError::Resource);
        }
        usage.backing = usage
            .backing
            .checked_sub(delta)
            .ok_or(PhysicalRootError::Resource)?;
        state.credit.slots.backing = class.bytes();
        state.frozen_archive_quota = Some(class);
        Ok(())
    }
    pub(super) fn bind_source_claim(
        &self,
        reservation: &slug_bzlmod_v2::RepositorySourceSnapshotReservation,
        claim: Arc<crate::runtime::repository_io::source_snapshots::SourceSnapshotClaim>,
    ) -> Result<(), PhysicalRootError> {
        if !claim.matches_reservation(reservation) || !claim.belongs_to(&self.resources) {
            return Err(PhysicalRootError::Reservation);
        }
        let mut state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        if state.frozen_archive_quota.is_some()
            || state.claim.is_some()
            || state.binding.is_some()
            || state
                .source_binding
                .as_ref()
                .is_some_and(|(_, r)| r.as_ref() != reservation)
        {
            return Err(PhysicalRootError::Reservation);
        }
        if let Some(old) = &state.source_snapshot_claim {
            if !Arc::ptr_eq(old, &claim) {
                return Err(PhysicalRootError::Reservation);
            }
        } else {
            state.source_snapshot_claim = Some(claim)
        }
        Ok(())
    }
    pub(super) fn bind_source(
        &self,
        identity: RootIdentity,
        reservation: &Arc<slug_bzlmod_v2::RepositorySourceSnapshotReservation>,
    ) -> Result<(), PhysicalRootError> {
        let mut state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        if state.frozen_archive_quota.is_some() || state.claim.is_some() || state.binding.is_some()
        {
            return Err(PhysicalRootError::Reservation);
        }
        if let Some((old, r)) = &state.source_binding {
            if *old != identity || r != reservation {
                return Err(PhysicalRootError::Backing);
            }
            return Ok(());
        }
        state.credit.grow_bytes(
            reservation
                .retained_storage_bytes()
                .map_err(PhysicalRootError::Protocol)?,
        )?;
        state.source_binding = Some((identity, reservation.clone()));
        Ok(())
    }
    pub(in crate::runtime::repository_physical_root) fn source_snapshot_claim(
        &self,
    ) -> Option<Arc<crate::runtime::repository_io::source_snapshots::SourceSnapshotClaim>> {
        self.state.lock().ok()?.source_snapshot_claim.clone()
    }
    /// Debit growth before the helper can remount. The shared backing retains
    /// it through cancellation and reap, including a failure after remount.
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn prepay_archive_growth(
        &self,
        identity: RootIdentity,
        reservation: &Arc<RepositoryWorkspaceReservation>,
        before: u64,
        target: u64,
    ) -> Result<(), PhysicalRootError> {
        let state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        let (current, owner) = state.binding.as_ref().ok_or(PhysicalRootError::Backing)?;
        if self._archive_lower.is_none()
            || state.mode != RepositoryWorkspaceMode::Archive
            || state.frozen_archive_quota.is_some()
            || state.writable_bytes != before
            || state.credit.slots.backing != before
            || identity != *current
            || !Arc::ptr_eq(reservation, owner)
            || target <= before
            || target > ARCHIVE_BYTES
        {
            return Err(PhysicalRootError::Backing);
        }
        drop(state);
        // Required capacity may reclaim the command's optional decoded replay.
        let mut growth = self.resources.reserve(0, 0, target - before)?;
        let mut state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        let (current, owner) = state.binding.as_ref().ok_or(PhysicalRootError::Backing)?;
        if state.mode != RepositoryWorkspaceMode::Archive
            || state.frozen_archive_quota.is_some()
            || state.writable_bytes != before
            || state.credit.slots.backing != before
            || identity != *current
            || !Arc::ptr_eq(reservation, owner)
        {
            return Err(PhysicalRootError::Backing);
        }
        state.credit.slots.backing += std::mem::take(&mut growth.slots.backing);
        Ok(())
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn commit_archive_growth(
        &self,
        identity: RootIdentity,
        reservation: &Arc<RepositoryWorkspaceReservation>,
        before: u64,
        target: u64,
    ) -> Result<(), PhysicalRootError> {
        let mut state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        let (current, owner) = state.binding.as_ref().ok_or(PhysicalRootError::Backing)?;
        if self._archive_lower.is_none()
            || state.mode != RepositoryWorkspaceMode::Archive
            || state.frozen_archive_quota.is_some()
            || state.writable_bytes != before
            || state.credit.slots.backing != target
            || identity != *current
            || !Arc::ptr_eq(reservation, owner)
        {
            return Err(PhysicalRootError::Backing);
        }
        state.writable_bytes = target;
        Ok(())
    }

    /// Commit a verified quota on the same backing. Growth must already be
    /// charged. No IO or DICE compute occurs under locks.
    pub(super) fn commit_process_quota(
        &self,
        proof: &super::mount_lease::quota::VerifiedProcessQuota,
    ) -> Result<(), PhysicalRootError> {
        let mut state = self.state.lock().map_err(|_| PhysicalRootError::Resource)?;
        let (identity, reservation) = state.binding.as_ref().ok_or(PhysicalRootError::Backing)?;
        if state.mode != RepositoryWorkspaceMode::Archive
            || state.frozen_archive_quota.is_some()
            || !proof.matches_binding(self, *identity, reservation)
        {
            return Err(PhysicalRootError::Backing);
        }
        let bytes = proof.capacity();
        if bytes == 0
            || bytes > PROCESS_BYTES
            || (self._archive_lower.is_none() && bytes != PROCESS_BYTES)
        {
            return Err(PhysicalRootError::Backing);
        }
        if state.credit.slots.backing != state.writable_bytes.max(bytes) {
            return Err(PhysicalRootError::Backing);
        }
        state.credit.refund_backing_above(bytes)?;
        state.writable_bytes = bytes;
        state.mode = RepositoryWorkspaceMode::Process;
        Ok(())
    }
}
