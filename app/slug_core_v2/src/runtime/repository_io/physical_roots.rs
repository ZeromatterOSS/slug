//! Checked selected-root leases. This extends the materializer's sole registry;
//! no path lookup or native owner is installed into DICE.
use super::*;
use crate::runtime::SourceArtifactInput;
use crate::runtime::native_source_access::NativeReaderCredit;
use crate::runtime::native_source_access::NativeReaderResources;
#[cfg(target_os = "linux")]
use crate::runtime::repository_physical_root::PendingArchiveDigestReceipts;
#[cfg(target_os = "linux")]
use crate::runtime::repository_physical_root::RepositoryPhysicalRoot;

/// Data-only legacy lifetime. Dependencies name already-existing owners, so
/// retaining a generated symlink cannot retain a request/history or form cycles.
#[derive(Debug)]
pub(in crate::runtime) struct LegacyRootOwner {
    directory: tempfile::TempDir,
    _dependencies: LegacyRootDependencies,
}
impl LegacyRootOwner {
    pub(super) fn new(directory: tempfile::TempDir, dependencies: LegacyRootDependencies) -> Self {
        Self {
            directory,
            _dependencies: dependencies,
        }
    }
    pub(in crate::runtime) fn path(&self) -> &Path {
        self.directory.path()
    }
}
#[derive(Debug)]
pub(super) struct LegacyRootDependencies {
    _owners: Vec<RetainedRootOwner>,
    // Owners and their vector retire before this metadata allowance.
    _credit: Option<NativeReaderCredit>,
}

#[derive(Clone, Debug)]
pub(super) enum RetainedRootOwner {
    Legacy(Arc<LegacyRootOwner>),
    #[cfg(target_os = "linux")]
    Physical(Arc<RepositoryPhysicalRoot>),
}
impl RetainedRootOwner {
    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Legacy(root) => root.path(),
            #[cfg(target_os = "linux")]
            Self::Physical(root) => root.reservation().display_root().as_path(),
        }
    }
    pub(super) fn is_physical(&self) -> bool {
        match self {
            Self::Legacy(_) => false,
            #[cfg(target_os = "linux")]
            Self::Physical(_) => true,
        }
    }
    pub(super) fn same_owner(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Legacy(a), Self::Legacy(b)) => Arc::ptr_eq(a, b),
            #[cfg(target_os = "linux")]
            (Self::Physical(a), Self::Physical(b)) => Arc::ptr_eq(a, b),
            #[allow(unreachable_patterns)]
            _ => false,
        }
    }
    pub(super) fn legacy(&self) -> Option<&Arc<LegacyRootOwner>> {
        match self {
            Self::Legacy(root) => Some(root),
            #[cfg(target_os = "linux")]
            Self::Physical(_) => None,
        }
    }
}
#[derive(Debug)]
struct SelectedRootData {
    repository: CanonicalRepoName,
    instance: PathObservationInstanceId,
    root: SelectedSourceOwner,
    // The actual producer established this bound for a legacy data owner.
    // Physical and Source owners retain their own sealed-member validation.
    legacy_generation_bound: bool,
    #[cfg(target_os = "linux")]
    staged_scope: Option<Arc<SourceServiceScope>>,
    // A source lease deliberately keeps no complete terminal request/history.
    _credit: NativeReaderCredit,
}
/// Selected data is distinct from materialization ownership: a captured Source
/// has no invented materialization request, General state or terminal history.
#[derive(Debug)]
enum SelectedSourceOwner {
    Materialized(RetainedRootOwner),
    #[cfg(target_os = "linux")]
    Snapshot(Arc<crate::runtime::repository_physical_root::source::RepositorySourceRoot>),
}
impl SelectedSourceOwner {
    fn path(&self) -> &Path {
        match self {
            Self::Materialized(root) => root.path(),
            #[cfg(target_os = "linux")]
            Self::Snapshot(root) => root.reservation().display_root().as_path(),
        }
    }
}
#[derive(Clone, Debug)]
pub(in crate::runtime) struct SelectedRootLease {
    data: Arc<SelectedRootData>,
}
impl SelectedRootLease {
    #[cfg(target_os = "linux")]
    pub(in crate::runtime) fn staged_workspace_read(&self) -> Option<StagedWorkspaceRead<'_>> {
        Some(StagedWorkspaceRead {
            root: self.physical()?,
            scope: self.data.staged_scope.as_ref()?,
        })
    }
    #[cfg(target_os = "linux")]
    pub(in crate::runtime) fn staged_source_read(
        &self,
    ) -> Option<super::source_snapshots::StagedSourceRead<'_>> {
        Some(super::source_snapshots::StagedSourceRead::new(
            self.source_snapshot()?,
            self.data.staged_scope.as_ref()?,
        ))
    }
    #[cfg(target_os = "linux")]
    pub(in crate::runtime) fn physical(&self) -> Option<&Arc<RepositoryPhysicalRoot>> {
        match &self.data.root {
            SelectedSourceOwner::Materialized(RetainedRootOwner::Physical(root)) => Some(root),
            _ => None,
        }
    }
    #[cfg(target_os = "linux")]
    pub(in crate::runtime) fn source_snapshot(
        &self,
    ) -> Option<&Arc<crate::runtime::repository_physical_root::source::RepositorySourceRoot>> {
        match &self.data.root {
            SelectedSourceOwner::Snapshot(root) => Some(root),
            _ => None,
        }
    }
    pub(in crate::runtime) fn namespace(&self) -> PathObservationNamespace {
        PathObservationNamespace::Materialization(self.data.instance)
    }
    pub(in crate::runtime) fn generation_root(&self) -> &Path {
        self.data.root.path()
    }
    fn validate(&self, source: &SourceArtifactInput) -> Result<(), Arc<str>> {
        if source.label().package().repo() != &self.data.repository
            || source.namespace() != self.namespace()
            || !source
                .requested_path()
                .as_path()
                .starts_with(self.generation_root())
        {
            return Err("source does not belong to the selected native root".into());
        }
        if self.data.legacy_generation_bound {
            if source.content_origin().namespace() != source.namespace()
                || source.content_origin().anchor() != source.anchor()
            {
                return Err("bounded legacy source cannot change content origin".into());
            }
            let Some(anchor) = source.anchor() else {
                return Err("bounded legacy source lost its generation root bound".into());
            };
            if anchor.namespace() != self.namespace()
                || anchor.root().as_path() != self.generation_root()
                || !source
                    .real_path()
                    .as_path()
                    .starts_with(self.generation_root())
            {
                return Err("bounded legacy source differs from its generation root bound".into());
            }
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        if let Some(root) = self.source_snapshot() {
            if source.content_origin().namespace() != source.namespace()
                || source.content_origin().anchor() != source.anchor()
            {
                return Err("captured source cannot change its content origin".into());
            }
            if source.anchor() != Some(root.anchor()) {
                return Err("captured source anchor differs from selected root".into());
            }
            let relative = source
                .real_path()
                .as_path()
                .strip_prefix(self.generation_root())
                .ok()
                .and_then(Path::to_str)
                .ok_or_else(|| {
                    Arc::<str>::from("captured source real path escapes selected root")
                })?;
            let Some(entry) = root.state().entry(relative) else {
                return Err("captured source is absent from sealed digest state".into());
            };
            let slug_bzlmod_v2::RepositorySourceSnapshotNode::File(digest) = entry.node() else {
                return Err("captured source is not a sealed regular file".into());
            };
            if source.digest() != *digest {
                return Err("captured source digest differs from sealed state".into());
            }
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        match self.physical() {
            Some(root) => {
                if source.anchor() != Some(root.anchor()) {
                    return Err("physical source anchor differs from selected root".into());
                }
                if !root.state().source_bindings().is_empty()
                    || source.requested_path() != source.real_path()
                {
                    let relative = source
                        .requested_path()
                        .as_path()
                        .strip_prefix(self.generation_root())
                        .ok()
                        .and_then(Path::to_str)
                        .ok_or_else(|| Arc::<str>::from("routed source is outside logical root"))?;
                    return root
                        .verify_routed_source_metadata(
                            relative,
                            source.content_origin(),
                            source.real_path(),
                            source.digest(),
                            self.staged_workspace_read(),
                        )
                        .map_err(|_| {
                            Arc::<str>::from("routed source differs from sealed logical route")
                        });
                }
                if source.content_origin().namespace() != source.namespace()
                    || source.content_origin().anchor() != source.anchor()
                {
                    return Err("unbound physical source cannot change content origin".into());
                }
                if !source
                    .real_path()
                    .as_path()
                    .starts_with(self.generation_root())
                {
                    return Err("physical real path escapes selected root".into());
                }
                if source.anchor() != Some(root.anchor()) {
                    return Err("physical source anchor differs from selected root".into());
                }
                let relative = source
                    .real_path()
                    .as_path()
                    .strip_prefix(self.generation_root())
                    .map_err(|_| Arc::<str>::from("physical source is outside selected root"))?;
                let relative = relative
                    .to_str()
                    .ok_or_else(|| Arc::<str>::from("physical source path is not Unicode"))?;
                let Some(entry) = root.state().entry(relative) else {
                    return Err("physical source is absent from sealed state".into());
                };
                let slug_bzlmod_v2::RepositoryWorkspaceNode::File(bytes) = entry.node() else {
                    return Err("physical source is not a sealed regular file".into());
                };
                if source.digest().size_bytes() != bytes.len() as u64
                    || root
                        .verify_direct_body_digest(relative, source.digest())
                        .is_err()
                {
                    return Err("physical source digest differs from sealed state".into());
                }
            }
            None => {
                if source.content_origin().namespace() != source.namespace()
                    || source.content_origin().anchor() != source.anchor()
                {
                    return Err("legacy source cannot change content origin".into());
                }
                if source.anchor().is_some() {
                    return Err("legacy root cannot authorize a physical source anchor".into());
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        if source.anchor().is_some() {
            return Err("physical source unsupported on this platform".into());
        }
        Ok(())
    }
}
#[derive(Debug)]
struct SelectionCredits {
    _base: NativeReaderCredit,
    _dynamic: Option<NativeReaderCredit>,
}
#[derive(Clone, Debug, Default)]
pub(in crate::runtime) struct SelectedRepositoryRoots {
    leases: Arc<[SelectedRootLease]>,
    _credit: Option<Arc<SelectionCredits>>,
}
impl SelectedRepositoryRoots {
    pub(in crate::runtime) fn lease_for(
        &self,
        source: &SourceArtifactInput,
    ) -> Result<Option<SelectedRootLease>, Arc<str>> {
        #[cfg(target_os = "linux")]
        if self.leases.iter().any(|lease| {
            lease.source_snapshot().is_some()
                && &lease.data.repository == source.label().package().repo()
                && source.namespace() != lease.namespace()
        }) {
            return Err(
                "captured repository source must use its current snapshot namespace".into(),
            );
        }
        if source.namespace() == PathObservationNamespace::Host {
            if source.content_origin().namespace() != PathObservationNamespace::Host
                || source.content_origin().anchor().is_some()
            {
                return Err("Host source cannot change content origin".into());
            }
            if self
                .leases
                .iter()
                .any(|lease| &lease.data.repository == source.label().package().repo())
            {
                return Err(
                    "selected immutable repository cannot use Host source authority".into(),
                );
            }
            if source.anchor().is_some() {
                return Err("Host source has a physical anchor".into());
            }
            return Ok(None);
        }
        let mut found = self
            .leases
            .iter()
            .filter(|lease| lease.namespace() == source.namespace());
        let lease = found.next().ok_or_else(|| {
            Arc::<str>::from("materialized source has no exact selected native lease")
        })?;
        if found.next().is_some() {
            return Err("ambiguous selected native root instance".into());
        }
        lease.validate(source)?;
        Ok(Some(lease.clone()))
    }
    pub(super) fn retain_sources<'a>(
        &self,
        sources: impl Iterator<Item = &'a SourceArtifactInput>,
        resources: &Arc<NativeReaderResources>,
    ) -> Result<Self, Arc<str>> {
        let bytes = self
            .leases
            .len()
            .checked_mul(2 * std::mem::size_of::<SelectedRootLease>())
            .and_then(|n| n.checked_add(std::mem::size_of::<Self>() + 64))
            .ok_or_else(|| Arc::<str>::from("source lease metadata overflow"))?;
        let credit = resources
            .reserve(bytes, 0, 0)
            .map_err(|_| Arc::<str>::from("source lease metadata refused"))?;
        let mut leases = Vec::with_capacity(self.leases.len());
        for source in sources {
            if let Some(lease) = self.lease_for(source)? {
                if !leases
                    .iter()
                    .any(|prior: &SelectedRootLease| prior.namespace() == lease.namespace())
                {
                    leases.push(lease);
                }
            }
        }
        Ok(Self {
            leases: leases.into(),
            _credit: Some(Arc::new(SelectionCredits {
                _base: credit,
                _dynamic: None,
            })),
        })
    }
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.leases.len()
    }
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.leases.is_empty()
    }
    #[cfg(test)]
    pub(super) fn same_set(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.leases, &other.leases)
    }
}
impl RepositoryMaterializer {
    pub(super) fn legacy_dependencies(
        &self,
        token: RepositorySessionToken,
        request: &RepositoryMaterializationRequest,
    ) -> Result<LegacyRootDependencies, RepositorySessionError> {
        let plan = match &request.kind {
            RepositoryMaterializationKind::GeneratedFileEffects(plan) => Some(plan),
            RepositoryMaterializationKind::GeneratedFilesystemEffects(realization) => {
                Some(realization.terminal_plan())
            }
            _ => None,
        };
        let state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let active = matching_validated_active(&state, token)?;
        let sources = plan.map_or(0, |plan| plan.ordered_effects().filter(|effect| {
            matches!(effect, GeneratedRepositoryOrderedEffectRef::Symlink(link)
                if matches!(link.source().namespace(), PathObservationNamespace::Materialization(_)))
        }).count());
        let capacity = sources.min(
            state
                .accepted_roots
                .len()
                .checked_add(active.provisional_roots.len())
                .ok_or_else(|| {
                    RepositorySessionError::NativeWorkspace(
                        "legacy dependency count overflow".into(),
                    )
                })?,
        );
        // Same finite metadata scale as the admitted native observation batch.
        if capacity > 131_072 {
            return Err(RepositorySessionError::NativeWorkspace(
                "legacy dependency count exceeds native metadata bound".into(),
            ));
        }
        #[cfg(target_os = "linux")]
        let credit = state
            .claim_domain
            .as_ref()
            .map(|domain| {
                let bytes = capacity
                    .checked_mul(2 * std::mem::size_of::<RetainedRootOwner>())
                    .and_then(|n| n.checked_add(std::mem::size_of::<LegacyRootOwner>() + 256))
                    .ok_or_else(|| {
                        RepositorySessionError::NativeWorkspace(
                            "legacy dependency storage overflow".into(),
                        )
                    })?;
                domain.reserve_observation(bytes)
            })
            .transpose()?;
        #[cfg(not(target_os = "linux"))]
        let credit = None;
        let mut owners = Vec::with_capacity(capacity);
        if owners.capacity() > capacity {
            return Err(RepositorySessionError::NativeWorkspace(
                "legacy dependency allocation exceeded allowance".into(),
            ));
        }
        if let Some(plan) = plan {
            for effect in plan.ordered_effects() {
                let GeneratedRepositoryOrderedEffectRef::Symlink(link) = effect else {
                    continue;
                };
                let PathObservationNamespace::Materialization(instance) = link.source().namespace()
                else {
                    continue;
                };
                let mut rows = state
                    .accepted_roots
                    .iter()
                    .chain(&active.provisional_roots)
                    .filter(|row| row.observation_instance == instance);
                let row = rows.next().ok_or_else(|| {
                    RepositorySessionError::NativeWorkspace(
                        "generated symlink lacks current native source owner".into(),
                    )
                })?;
                if rows.next().is_some()
                    || row.root.is_physical()
                    || !link.source().path().as_path().starts_with(row.root.path())
                    || !active.entries.iter().any(|entry| {
                        Arc::ptr_eq(&entry.request, &row.request)
                            && matches!(&entry.result,
                                RepositoryMaterializationResult::Success(
                                    RepositoryMaterializationSuccess::Immutable {
                                        observation_instance, generation_root, source_identity, path_policy,
                                    }
                                ) if *observation_instance == instance
                                    && generation_root == row.root.path()
                                    && source_identity == &row.source_identity
                                    && path_policy == &row.path_policy)
                    })
                {
                    return Err(RepositorySessionError::NativeWorkspace(
                        "generated symlink native source binding refused".into(),
                    ));
                }
                if !owners
                    .iter()
                    .any(|owner: &RetainedRootOwner| owner.same_owner(&row.root))
                {
                    owners.push(row.root.clone());
                }
            }
        }
        Ok(LegacyRootDependencies {
            _owners: owners,
            _credit: credit,
        })
    }
    pub(in crate::runtime) fn pin_selected_roots(
        &self,
        token: RepositorySessionToken,
        selected: &[Arc<RepositoryMaterializationRequest>],
        results: &RepositoryMaterializationResultEpoch,
        source_epoch: &slug_bzlmod_v2::RepositorySourceSnapshotEpoch,
        resources: &Arc<NativeReaderResources>,
    ) -> Result<SelectedRepositoryRoots, Arc<str>> {
        let command_scope = self
            .command_source_scope(token)
            .map_err(|_| Arc::<str>::from("selected session or command scope refused"))?;
        self.check_source_scope(self.source_scope.as_ref())
            .map_err(|_| Arc::<str>::from("selected root scope refused"))?;
        #[cfg(target_os = "linux")]
        let source_selection = super::source_snapshots::SelectedSourceSnapshots::new(
            self,
            token,
            source_epoch,
            resources,
        )
        .map_err(|error| match error {
            RepositorySessionError::NativeStorageLimit {
                stage,
                bank,
                used,
                requested,
                limit,
            } => Arc::<str>::from(format!(
                "selected captured source epoch refused (native_storage stage={stage:?} bank={bank:?} used={used} requested={requested} limit={limit})"
            )),
            RepositorySessionError::SourceService(cause) => Arc::<str>::from(format!(
                "selected captured source epoch refused ({cause})"
            )),
            _ => Arc::<str>::from("selected captured source epoch refused"),
        })?;
        #[cfg(not(target_os = "linux"))]
        if source_epoch.workspace().is_some() || source_epoch.states().is_some() {
            return Err("captured source transport unsupported on this platform".into());
        }
        let bytes = selected
            .len()
            .checked_add(source_epoch.states().map_or(0, |states| states.len()))
            .ok_or_else(|| Arc::<str>::from("selected root storage overflow"))?
            .checked_mul(
                16 * std::mem::size_of::<RepositoryMaterializationEpochEntry>()
                    + std::mem::size_of::<RetainedRepositoryRoot>() * 4
                    + 4096,
            )
            .and_then(|n| n.checked_add(std::mem::size_of::<SelectedRepositoryRoots>() + 128))
            .ok_or_else(|| Arc::<str>::from("selected root storage overflow"))?;
        let control = resources
            .reserve(bytes, 0, 0)
            .map_err(|_| Arc::<str>::from("selected root storage unavailable"))?;
        let dynamic_credit;
        let (rows, entries) = {
            let state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            let active = matching_validated_active(&state, token)
                .map_err(|_| Arc::<str>::from("selected root session refused"))?;
            if !super::command_scope::scope_is_current(active, command_scope.as_ref()) {
                return Err("selected command scope changed".into());
            }
            // Forecast dynamically owned results and canonical map keys from
            // BORROWED current entries before cloning any PathBuf/string/key.
            let mut dynamic_bytes = 0usize;
            for request in selected {
                let entry = active
                    .entries
                    .iter()
                    .find(|entry| entry.request.id == request.id)
                    .ok_or_else(|| Arc::<str>::from("selected repository absent"))?;
                dynamic_bytes = dynamic_bytes
                    .checked_add(
                        cloned_epoch_dynamic_storage(std::iter::once(entry))
                            .map_err(|_| Arc::<str>::from("selected dynamic storage overflow"))?,
                    )
                    .ok_or_else(|| Arc::<str>::from("selected dynamic storage overflow"))?;
            }
            dynamic_credit = resources
                .reserve(dynamic_bytes, 0, 0)
                .map_err(|_| Arc::<str>::from("selected dynamic storage unavailable"))?;
            let mut rows = Vec::with_capacity(selected.len());
            let mut entries = Vec::with_capacity(selected.len());
            for request in selected {
                if entries
                    .iter()
                    .any(|entry: &RepositoryMaterializationEpochEntry| {
                        entry.request.id == request.id
                    })
                {
                    return Err("duplicate selected repository".into());
                }
                let entry = active
                    .entries
                    .iter()
                    .find(|entry| entry.request.id == request.id)
                    .ok_or_else(|| Arc::<str>::from("selected repository absent"))?;
                if let RepositoryMaterializationResult::Success(
                    RepositoryMaterializationSuccess::Immutable {
                        observation_instance,
                        ..
                    },
                ) = &entry.result
                {
                    let mut found = state
                        .accepted_roots
                        .iter()
                        .map(|row| (row, false))
                        .chain(
                            active
                                .provisional_roots
                                .iter()
                                .map(|row| (row, staged_provisional_root(row, active))),
                        )
                        .filter(|(row, _)| row.observation_instance == *observation_instance);
                    let (row, staged) = found
                        .next()
                        .ok_or_else(|| Arc::<str>::from("selected root lacks native owner"))?;
                    if found.next().is_some() {
                        return Err("ambiguous native root instance".into());
                    }
                    #[cfg(target_os = "linux")]
                    if staged
                        && !matches!((&row.root, &active.general),
                            (RetainedRootOwner::Physical(root), Some(general))
                                if root.reservation().request_lease() == general.request_lease()
                                    && command_scope.as_ref().is_some_and(|scope|
                                        Arc::ptr_eq(general.scope(), scope)))
                    {
                        return Err("selected staged root lacks current request authority".into());
                    }
                    rows.push((row.clone(), staged));
                }
                entries.push(entry.clone());
            }
            (rows, entries)
        };
        // Complete foreign semantic comparisons and epoch construction happen
        // outside the actor mutex. Cloned row guards keep their request/history
        // prepaid even if a concurrent discard retires the original row.
        let active = || self.session_is_active(token);
        let mut comparison =
            RepositoryRequestComparison::new(Some(resources), command_scope.as_deref(), &active)
                .map_err(|_| Arc::<str>::from("selected request comparison refused"))?;
        for (entry, request) in entries.iter().zip(selected) {
            if !matches!(entry.result, RepositoryMaterializationResult::Success(_)) {
                return Err("selected repository lacks successful materialization".into());
            }
            if !comparison
                .equal(&entry.request, request)
                .map_err(|_| Arc::<str>::from("selected request comparison refused"))?
            {
                return Err("selected request differs from current request".into());
            }
        }
        if !comparison
            .epoch_equal(
                &complete_epoch(&self.workspace, &entries)
                    .map_err(|_| Arc::<str>::from("selected epoch refused"))?,
                results,
            )
            .map_err(|_| Arc::<str>::from("selected epoch comparison refused"))?
        {
            return Err("selected result epoch differs from current results".into());
        }
        #[cfg(target_os = "linux")]
        let source_count = source_selection.rows.len();
        #[cfg(not(target_os = "linux"))]
        let source_count = 0;
        let mut leases = Vec::with_capacity(
            rows.len()
                .checked_add(source_count)
                .ok_or_else(|| Arc::<str>::from("selected root count overflow"))?,
        );
        for (row, staged) in &rows {
            let entry = entries
                .iter()
                .find(|entry| entry.request.id == row.request.id)
                .ok_or_else(|| Arc::<str>::from("root request absent"))?;
            let RepositoryMaterializationResult::Success(
                RepositoryMaterializationSuccess::Immutable {
                    observation_instance,
                    generation_root,
                    source_identity,
                    path_policy,
                },
            ) = &entry.result
            else {
                return Err("selected native root lacks immutable success".into());
            };
            if !Arc::ptr_eq(&row.request, &entry.request)
                || row.observation_instance != *observation_instance
                || row.root.path() != generation_root
                || &row.source_identity != source_identity
                || &row.path_policy != path_policy
                || matches!(
                    entry.request.kind,
                    RepositoryMaterializationKind::GeneralWorkspace(_)
                ) != row.root.is_physical()
            {
                return Err("selected native root association differs".into());
            }
            #[cfg(target_os = "linux")]
            let staged_scope = if let RetainedRootOwner::Physical(root) = &row.root {
                let scope = command_scope
                    .as_ref()
                    .ok_or_else(|| Arc::<str>::from("physical lease lacks command scope"))?;
                let stage = staged.then_some(StagedWorkspaceRead { root, scope });
                root.check_observation_scope(scope, &active, stage)
                    .map_err(|_| Arc::<str>::from("physical lease origin scope refused"))?;
                staged.then(|| scope.clone())
            } else {
                None
            };
            #[cfg(not(target_os = "linux"))]
            let _ = staged;
            let credit = resources
                .reserve(
                    std::mem::size_of::<SelectedRootData>()
                        + 64
                        + entry.request.id.canonical_repo.retained_capacity_bytes(),
                    0,
                    0,
                )
                .map_err(|_| Arc::<str>::from("selected root lease unavailable"))?;
            leases.push(SelectedRootLease {
                data: Arc::new(SelectedRootData {
                    repository: entry.request.id.canonical_repo.clone(),
                    instance: *observation_instance,
                    root: SelectedSourceOwner::Materialized(row.root.clone()),
                    legacy_generation_bound: !row.root.is_physical()
                        && row.path_policy.has_closed_generation_root(),
                    #[cfg(target_os = "linux")]
                    staged_scope,
                    _credit: credit,
                }),
            });
        }
        #[cfg(target_os = "linux")]
        for row in &source_selection.rows {
            let root = &row.root;
            let scope = command_scope
                .as_ref()
                .ok_or_else(|| Arc::<str>::from("captured source lease lacks command scope"))?;
            let staged_scope = self
                .source_row_current(token, row, scope)
                .map_err(|_| Arc::<str>::from("captured source lease scope refused"))?
                .map(|_| scope.clone());
            if leases
                .iter()
                .any(|lease| lease.namespace() == root.anchor().namespace())
            {
                return Err("captured and materialized root instances alias".into());
            }
            let credit = resources
                .reserve(
                    std::mem::size_of::<SelectedRootData>()
                        + 64
                        + root.reservation().repository().retained_capacity_bytes(),
                    0,
                    0,
                )
                .map_err(|_| Arc::<str>::from("captured source lease storage unavailable"))?;
            leases.push(SelectedRootLease {
                data: Arc::new(SelectedRootData {
                    repository: root.reservation().repository().clone(),
                    instance: root.reservation().instance(),
                    root: SelectedSourceOwner::Snapshot(root.clone()),
                    legacy_generation_bound: false,
                    staged_scope,
                    _credit: credit,
                }),
            });
        }
        self.command_source_scope(token)
            .map_err(|_| Arc::<str>::from("selected command scope expired"))?;
        self.check_source_scope(self.source_scope.as_ref())
            .map_err(|_| Arc::<str>::from("selected root scope changed"))?;
        #[cfg(target_os = "linux")]
        source_selection.recheck(self, token).map_err(|_| {
            Arc::<str>::from("captured source selection changed during lease construction")
        })?;
        let state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let active = matching_validated_active(&state, token)
            .map_err(|_| Arc::<str>::from("selected root session changed"))?;
        if !super::command_scope::scope_is_current(active, command_scope.as_ref()) {
            return Err("selected command scope changed".into());
        }
        for entry in &entries {
            if !active
                .entries
                .iter()
                .any(|now| Arc::ptr_eq(&now.request, &entry.request) && now.result == entry.result)
            {
                return Err("selected result changed during lease construction".into());
            }
        }
        for (row, _) in &rows {
            if !association_current(&state, active, row) {
                return Err("native root changed during lease construction".into());
            }
        }
        #[cfg(target_os = "linux")]
        source_selection.recheck_locked(active).map_err(|_| {
            Arc::<str>::from("captured source association changed before lease publication")
        })?;
        Ok(SelectedRepositoryRoots {
            leases: leases.into(),
            _credit: Some(Arc::new(SelectionCredits {
                _base: control,
                _dynamic: Some(dynamic_credit),
            })),
        })
    }
}
pub(super) fn association_current(
    state: &RepositoryMaterializerState,
    active: &ActiveRepositorySession,
    expected: &RetainedRepositoryRoot,
) -> bool {
    state
        .accepted_roots
        .iter()
        .chain(&active.provisional_roots)
        .any(|row| {
            row.observation_instance == expected.observation_instance
                && row.generation == expected.generation
                && Arc::ptr_eq(&row.request, &expected.request)
                && row.source_identity == expected.source_identity
                && row.path_policy == expected.path_policy
                && row.root.same_owner(&expected.root)
        })
}

/// Only the materializer can borrow the current stage's read permission
/// for an exact sealed owner carried by this same active request.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
pub(in crate::runtime) struct StagedWorkspaceRead<'a> {
    root: &'a RepositoryPhysicalRoot,
    scope: &'a Arc<SourceServiceScope>,
}

#[cfg(target_os = "linux")]
impl<'a> StagedWorkspaceRead<'a> {
    pub(in crate::runtime) fn scope(self) -> &'a Arc<SourceServiceScope> {
        self.scope
    }

    pub(in crate::runtime) fn authorizes(
        self,
        root: &RepositoryPhysicalRoot,
        scope: &Arc<SourceServiceScope>,
    ) -> bool {
        std::ptr::eq(self.root, root) && Arc::ptr_eq(self.scope, scope)
    }
}

/// A materializer-validated image pin keeps its exact root and acquisition scope.
#[cfg(target_os = "linux")]
pub(in crate::runtime) struct PhysicalImageAuthority {
    root: Arc<RepositoryPhysicalRoot>,
    scope: Arc<SourceServiceScope>,
    staged: bool,
}

#[cfg(target_os = "linux")]
impl PhysicalImageAuthority {
    pub(super) fn new(
        root: &Arc<RepositoryPhysicalRoot>,
        scope: &Arc<SourceServiceScope>,
        staged: bool,
    ) -> Self {
        Self {
            root: root.clone(),
            scope: scope.clone(),
            staged,
        }
    }

    #[cfg(test)]
    pub(in crate::runtime) fn original(
        root: &Arc<RepositoryPhysicalRoot>,
        scope: &Arc<SourceServiceScope>,
    ) -> Self {
        Self::new(root, scope, false)
    }

    pub(in crate::runtime) fn root(&self) -> &RepositoryPhysicalRoot {
        &self.root
    }

    pub(in crate::runtime) fn scope(&self) -> &Arc<SourceServiceScope> {
        &self.scope
    }

    pub(in crate::runtime) fn staged_read(&self) -> Option<StagedWorkspaceRead<'_>> {
        self.staged.then_some(StagedWorkspaceRead {
            root: &self.root,
            scope: &self.scope,
        })
    }
}

// Adoption mints a provisional row with the then-current writer lease.
// Only a checked stage rotation can advance that lease in this same command.
pub(super) fn staged_provisional_root(
    row: &RetainedRepositoryRoot,
    active: &ActiveRepositorySession,
) -> bool {
    #[cfg(target_os = "linux")]
    {
        matches!(&row.root, RetainedRootOwner::Physical(root)
            if root.reservation().lease() != active.workspace_lease)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (row, active);
        false
    }
}

#[cfg(target_os = "linux")]
type PhysicalObservationMap =
    starlark_map::small_map::SmallMap<PathObservationDemand, Arc<PathObservationResult>>;

#[cfg(target_os = "linux")]
fn physical_observation_storage_bytes(
    roots: usize,
    matched: usize,
    producer_maps: usize,
) -> Option<usize> {
    // One copied demand slot per matched row. Unmatched rows stay in the
    // already-paid input vector. Each rooted producer's returned map and
    // result owner stay paid through merge, after producer scratch drops.
    let result_arc = std::mem::size_of::<PathObservationResult>()
        + 2 * std::mem::size_of::<usize>()
        + std::mem::align_of::<PathObservationResult>();
    matched
        .checked_mul(std::mem::size_of::<PathObservationDemand>() + result_arc)?
        .checked_add(producer_maps)?
        .checked_add(roots.checked_mul(
            std::mem::size_of::<RetainedRepositoryRoot>() * 4
                + std::mem::size_of::<PendingArchiveDigestReceipts<'_>>()
                + std::mem::size_of::<PhysicalObservationMap>()
                + std::mem::size_of::<PathObservationEpoch>()
                + 128,
        )?)
}

/// A physical batch owns each producer's map backing and result Arc allocations
/// through reduction. This borrow can credit only the exact producer slice.
#[cfg(target_os = "linux")]
#[cfg_attr(not(all(target_arch = "x86_64", target_pointer_width = "64")), allow(dead_code))]
pub(in crate::runtime) struct PhysicalObservationOutput<'a> {
    credit: &'a super::super::repository_physical_root::ResourceCredit,
    scope: &'a Arc<SourceServiceScope>,
    demands: &'a [PathObservationDemand],
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
impl PhysicalObservationOutput<'_> {
    pub(in crate::runtime) fn covered_bytes(
        &self,
        scope: &Arc<SourceServiceScope>,
        demands: &[PathObservationDemand],
    ) -> usize {
        if !Arc::ptr_eq(self.scope, scope) || !std::ptr::eq(self.demands, demands) {
            return 0;
        }
        let Some(bank) = scope.command_resources() else {
            return 0;
        };
        let rows = demands.len();
        let bytes = (|| {
            let map = PhysicalObservationMap::storage_bytes_for_capacity(rows)?;
            let result = super::super::path_observation::observation_arc_bytes::<
                PathObservationResult,
            >()?;
            map.checked_add(result.checked_mul(rows)?)
        })();
        // The batch paid the same map backing, and rounds each result Arc
        // conservatively. The rooted sorted-map Arc wrapper remains local.
        bytes
            .filter(|bytes| self.credit.covers_retained_bytes(bank, *bytes))
            .unwrap_or(0)
    }
}

#[cfg(target_os = "linux")]
struct PhysicalObservationRoot {
    row: RetainedRepositoryRoot,
    demands: Vec<PathObservationDemand>,
    staged: bool,
}

#[cfg(target_os = "linux")]
pub(super) struct PhysicalObservationBatch {
    pub(super) legacy: Vec<PathObservationDemand>,
    physical: Vec<PhysicalObservationRoot>,
    scope: Option<Arc<SourceServiceScope>>,
    _credit: Option<crate::runtime::repository_physical_root::ResourceCredit>,
}
#[cfg(target_os = "linux")]
impl PhysicalObservationBatch {
    pub(super) fn batch_count(&self) -> usize {
        self.physical.len()
    }

    pub(super) fn observe(
        &self,
        actor: &RepositoryMaterializer,
        token: RepositorySessionToken,
        certificate: Option<&PathObservationEpoch>,
    ) -> Result<
        (
            Vec<PathObservationEpoch>,
            Vec<PendingArchiveDigestReceipts<'_>>,
        ),
        RepositorySessionError,
    > {
        self.observe_impl(actor, token, certificate, Ok)
    }
    fn observe_impl<T>(
        &self,
        actor: &RepositoryMaterializer,
        token: RepositorySessionToken,
        certificate: Option<&PathObservationEpoch>,
        finish: impl FnOnce(Vec<PathObservationEpoch>) -> Result<T, RepositorySessionError>,
    ) -> Result<(T, Vec<PendingArchiveDigestReceipts<'_>>), RepositorySessionError> {
        let mut epochs = Vec::with_capacity(self.physical.len());
        let mut pending = Vec::with_capacity(self.physical.len());
        for physical in &self.physical {
            let RetainedRootOwner::Physical(root) = &physical.row.root else {
                unreachable!()
            };
            let scope = self.scope.as_ref().ok_or_else(|| {
                RepositorySessionError::NativeWorkspace(
                    "physical observation requires original scope".into(),
                )
            })?;
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            let output = self._credit.as_ref().map(|credit| PhysicalObservationOutput {
                credit,
                scope,
                demands: &physical.demands,
            });
            #[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64")))]
            let output = None;
            let (epoch, receipts) = root
                .observe_with_archive_digests(
                    &physical.demands,
                    scope,
                    &|| actor.session_is_active(token),
                    certificate,
                    physical
                        .staged
                        .then_some(StagedWorkspaceRead { root, scope }),
                    output,
                )
                .map_err(|error| {
                    #[cfg(any(test, feature = "repository-workspace-test-support"))]
                    report_physical_observation_refusal(&error);
                    native_root_observation_error(error, || {
                        RepositorySessionError::NativeWorkspace(
                            "physical root observation refused".into(),
                        )
                    })
                })?;
            epochs.push(epoch);
            pending.push(receipts);
        }
        if let Some(scope) = &self.scope {
            actor.check_command_scope(token, scope)?;
        }
        actor.check_source_scope(actor.source_scope.as_ref())?;
        let result = finish(epochs)?;
        let state = actor
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let active = matching_active(&state, token)?;
        self.recheck(&state, active)?;
        Ok((result, pending))
    }

    pub(super) fn recheck(
        &self,
        state: &RepositoryMaterializerState,
        active: &ActiveRepositorySession,
    ) -> Result<(), RepositorySessionError> {
        if !super::command_scope::scope_is_current(active, self.scope.as_ref()) {
            return Err(RepositorySessionError::NativeWorkspace(
                "physical command scope changed".into(),
            ));
        }
        for physical in &self.physical {
            let row = &physical.row;
            if !association_current(state, active, row)
                || !active.entries.iter().any(|entry| {
                    Arc::ptr_eq(&entry.request, &row.request)
                        && row_matches_result(row, &entry.result)
                })
            {
                return Err(RepositorySessionError::NativeWorkspace(
                    "physical observation association changed".into(),
                ));
            }
        }
        Ok(())
    }

    pub(super) fn publish_archive_digests(&self, pending: Vec<PendingArchiveDigestReceipts<'_>>) {
        for (physical, receipts) in self.physical.iter().zip(pending) {
            let RetainedRootOwner::Physical(root) = &physical.row.root else {
                unreachable!();
            };
            root.publish_archive_digests(receipts);
        }
    }
}
#[cfg(all(
    any(test, feature = "repository-workspace-test-support"),
    target_os = "linux"
))]
fn report_physical_observation_refusal(
    error: &crate::runtime::repository_physical_root::PhysicalRootError,
) {
    use crate::runtime::path_observation::rooted::RootedObservationError as O;
    use crate::runtime::repository_physical_root::PhysicalRootError as E;
    let (category, errno) = match error {
        E::Io(error) => ("io", error.raw_os_error()),
        E::Reservation => ("reservation", None),
        E::Mode => ("mode", None),
        E::Backing => ("backing", None),
        E::RootIdentity => ("root_identity", None),
        E::Snapshot => ("snapshot", None),
        E::UnsupportedOperation => ("unsupported_operation", None),
        E::Mutation(_) => ("mutation", None),
        E::Protocol(_) => ("protocol", None),
        E::Resource | E::ResourceLimit { .. } | E::ResourceLimitAt { .. } => ("resource", None),
        E::SourceService(_) => ("source_service", None),
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        E::XzArchiveRetained(_) => ("source_service", None),
        E::Inactive => ("inactive", None),
        E::Observation(error) => match error {
            O::UnauthorizedDemand(_) => ("observation_unauthorized", None),
            O::DuplicateDemand => ("observation_duplicate", None),
            O::Bound => ("observation_bound", None),
            O::Unstable => ("observation_unstable", None),
            O::Inactive => ("observation_inactive", None),
            O::RootIo(error) => ("observation_root_io", error.raw_os_error()),
            O::SourceService(_) => ("observation_source_service", None),
            O::Epoch(_) => ("observation_epoch", None),
        },
    };
    let source_service = match error {
        E::SourceService(error) | E::Observation(O::SourceService(error)) => Some(*error),
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        E::XzArchiveRetained(origin) => Some(origin.error),
        _ => None,
    };
    eprintln!(
        "physical observation refused: category={category} errno={errno:?} source_service={source_service:?}"
    );
}
fn row_matches_result(
    row: &RetainedRepositoryRoot,
    result: &RepositoryMaterializationResult,
) -> bool {
    matches!(result,RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable{source_identity,generation_root,observation_instance,path_policy})
        if source_identity==&row.source_identity&&generation_root==row.root.path()&&*observation_instance==row.observation_instance&&path_policy==&row.path_policy)
}
#[cfg(target_os = "linux")]
impl RepositoryMaterializer {
    #[cfg(test)]
    pub(in crate::runtime) fn observe_with_recheck_hook_for_test(
        &self,
        token: RepositorySessionToken,
        demands: Vec<PathObservationDemand>,
        after_io: impl FnOnce(),
    ) -> Result<PathObservationEpoch, RepositorySessionError> {
        let (demands, _credit) = self.collect_native_demands(token, demands)?;
        let rows = demands.len();
        let mut batch = self.split_physical_demands(token, demands)?;
        let _merge_credit = self.reserve_native_batch_merge(
            token,
            rows,
            batch.batch_count() + usize::from(!batch.legacy.is_empty()),
        )?;
        let legacy = self.observe_native(token, std::mem::take(&mut batch.legacy))?;
        batch
            .observe_impl(self, token, None, |epochs| {
                let merged = crate::runtime::path_observation::merge_native_batches(
                    std::iter::once(&legacy).chain(&epochs),
                )
                .map_err(|_| {
                    RepositorySessionError::NativeWorkspace(
                        "mixed native observation epoch refused".into(),
                    )
                })?;
                after_io();
                Ok(merged)
            })
            .map(|(epoch, _)| epoch)
    }
    #[cfg(test)]
    pub(in crate::runtime) fn replace_source_identity_for_test(
        &self,
        token: RepositorySessionToken,
        repo: &CanonicalRepoName,
    ) {
        let mut state = self.state.lock().unwrap();
        let active = matching_validated_active_mut(&mut state, token).unwrap();
        let entry = active
            .entries
            .iter_mut()
            .find(|entry| &entry.request.id.canonical_repo == repo)
            .unwrap();
        let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
            source_identity,
            ..
        }) = &mut entry.result
        else {
            panic!("immutable result expected")
        };
        *source_identity = "changed-after-io".into();
    }
    pub(super) fn collect_native_demands(
        &self,
        token: RepositorySessionToken,
        demands: impl IntoIterator<Item = PathObservationDemand>,
    ) -> Result<
        (
            Vec<PathObservationDemand>,
            Option<crate::runtime::repository_physical_root::ResourceCredit>,
        ),
        RepositorySessionError,
    > {
        const MAX_DEMANDS: usize = 131_072;
        let resources = {
            let state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            matching_active(&state, token)?;
            state
                .claim_domain
                .as_ref()
                .map(|domain| domain.resources().clone())
        };
        let mut credit = None;
        let mut rows = Vec::new();
        let demands = demands.into_iter();
        let (lower, upper) = demands.size_hint();
        if lower > MAX_DEMANDS {
            return Err(RepositorySessionError::NativeWorkspace(
                "native observation demand limit".into(),
            ));
        }
        if let Some(resources) = &resources
            && lower != 0
            && upper == Some(lower)
        {
            super::reservations::reserve_capacity_exact(
                &mut rows,
                &mut credit,
                resources,
                lower,
                RepositoryStorageStage::ObservationDemandTable,
            )?;
        }
        for demand in demands {
            if rows.len() == MAX_DEMANDS {
                return Err(RepositorySessionError::NativeWorkspace(
                    "native observation demand limit".into(),
                ));
            }
            if let Some(resources) = &resources {
                super::reservations::reserve_capacity(
                    &mut rows,
                    &mut credit,
                    resources,
                    MAX_DEMANDS,
                    RepositoryStorageStage::ObservationDemandTable,
                )?;
            }
            rows.push(demand);
        }
        Ok((rows, credit))
    }
    pub(super) fn split_physical_demands(
        &self,
        token: RepositorySessionToken,
        mut demands: Vec<PathObservationDemand>,
    ) -> Result<PhysicalObservationBatch, RepositorySessionError> {
        let scope = self.command_source_scope(token)?;
        // Need frontiers already group rows by namespace. Other callers may
        // supply arbitrary order, which still determines demand validation.
        let grouped = demands.is_sorted_by_key(PathObservationDemand::namespace);
        let requested = |instance| {
            let namespace = PathObservationNamespace::Materialization(instance);
            if grouped {
                let start = demands.partition_point(|demand| demand.namespace() < namespace);
                demands[start..].partition_point(|demand| demand.namespace() == namespace)
            } else {
                demands
                    .iter()
                    .filter(|demand| demand.namespace() == namespace)
                    .count()
            }
        };
        let (credit, rows) = {
            let state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            let active = matching_active(&state, token)?;
            if !super::command_scope::scope_is_current(active, scope.as_ref()) {
                return Err(RepositorySessionError::SourceService(
                    SourceServiceError::ForeignScope,
                ));
            }
            let matching = |row: &RetainedRepositoryRoot| {
                if !row.root.is_physical() {
                    return 0;
                }
                let count = requested(row.observation_instance);
                if count != 0
                    && active.entries.iter().any(|entry| {
                        Arc::ptr_eq(&entry.request, &row.request)
                            && row_matches_result(row, &entry.result)
                    })
                {
                    count
                } else {
                    0
                }
            };
            let (count, matched, producer_maps) = state
                .accepted_roots
                .iter()
                .chain(&active.provisional_roots)
                .map(matching)
                .filter(|count| *count != 0)
                .try_fold(
                    (0usize, 0usize, 0usize),
                    |(roots, matched, bytes), count| {
                        Some((
                            roots.checked_add(1)?,
                            matched.checked_add(count)?,
                            bytes.checked_add(
                                PhysicalObservationMap::storage_bytes_for_capacity(count)?,
                            )?,
                        ))
                    },
                )
                .ok_or_else(|| {
                    RepositorySessionError::NativeWorkspace(
                        "physical observation count overflow".into(),
                    )
                })?;
            if count == 0 {
                return Ok(PhysicalObservationBatch {
                    legacy: demands,
                    physical: Vec::new(),
                    scope,
                    _credit: None,
                });
            }
            let domain = state.claim_domain.as_ref().ok_or_else(|| {
                RepositorySessionError::NativeWorkspace("missing physical selection domain".into())
            })?;
            let passthrough = demands.len().checked_sub(matched).ok_or_else(|| {
                RepositorySessionError::NativeWorkspace(
                    "physical observation count exceeds input".into(),
                )
            })?;
            let bytes = physical_observation_storage_bytes(count, matched, producer_maps)
                .ok_or_else(|| {
                    RepositorySessionError::NativeWorkspace(
                        "physical observation storage overflow".into(),
                    )
                })?;
            let credit = reserve_native_storage(
                domain.resources(),
                bytes,
                RepositoryStorageStage::PhysicalObservation,
                |_| {
                    let live = domain.resources().snapshot().retained_bytes;
                    RepositorySessionError::NativeWorkspace(
                        format!(
                            "physical observation reservation refused (roots={count}, matched={matched}, passthrough={passthrough}, requested_bytes={bytes}, live_bytes={live})"
                        )
                        .into(),
                    )
                },
            )?;
            let mut rows = Vec::with_capacity(count);
            rows.extend(
                state
                    .accepted_roots
                    .iter()
                    .map(|row| (row, false))
                    .chain(
                        active
                            .provisional_roots
                            .iter()
                            .map(|row| (row, staged_provisional_root(row, active))),
                    )
                    .filter_map(|(row, staged)| {
                        let count = matching(row);
                        (count != 0).then(|| (row.clone(), staged, count))
                    }),
            );
            (credit, rows)
        };
        let mut physical = Vec::with_capacity(rows.len());
        for (row, staged, count) in rows {
            let RetainedRootOwner::Physical(root) = &row.root else {
                unreachable!()
            };
            let original = scope.as_ref().ok_or_else(|| {
                RepositorySessionError::NativeWorkspace(
                    "physical observation lacks command scope".into(),
                )
            })?;
            root.check_observation_scope(
                original,
                &|| self.session_is_active(token),
                staged.then_some(StagedWorkspaceRead {
                    root,
                    scope: original,
                }),
            )
            .map_err(native_comparison_error)?;
            if !matches!(&row.request.kind,RepositoryMaterializationKind::GeneralWorkspace(realization)
                if realization.reservation()==root.reservation()&&root.matches_state(realization.final_state()).map_err(native_comparison_error)?)
                || row.observation_instance != root.reservation().instance()
                || !root
                    .source_claim()
                    .is_some_and(|claim| claim.matches_reservation(root.reservation()))
            {
                return Err(RepositorySessionError::NativeWorkspace(
                    "physical observation association differs".into(),
                ));
            }
            physical.push(PhysicalObservationRoot {
                row,
                demands: Vec::with_capacity(count),
                staged,
            });
        }
        let mut paths = 0usize;
        let mut result = Ok(());
        demands.retain(|demand| {
            if result.is_err() {
                return true;
            }
            let Some(owner) = physical.iter_mut().find(|physical| {
                PathObservationNamespace::Materialization(physical.row.observation_instance)
                    == demand.namespace()
            }) else {
                return true;
            };
            result = (|| {
                let row = &owner.row;
                let path = demand.path().as_path();
                paths = paths
                    .checked_add(path.as_os_str().len())
                    .filter(|n| *n <= 4 * 1024 * 1024)
                    .ok_or_else(|| {
                        RepositorySessionError::NativeWorkspace(
                            "physical observation path limit".into(),
                        )
                    })?;
                if path.as_os_str().len() > 4096
                    || !path.starts_with(row.root.path())
                    || !matches!(
                        demand.operation(),
                        PathObservationOperation::Lstat
                            | PathObservationOperation::ReadLink
                            | PathObservationOperation::DirectoryEntries
                            | PathObservationOperation::FileBytes
                            | PathObservationOperation::FileDigest
                    )
                {
                    return Err(RepositorySessionError::NativeWorkspace(
                        "physical demand refused before IO".into(),
                    ));
                }
                owner.demands.push(demand.clone());
                Ok(())
            })();
            false
        });
        result?;
        physical.retain(|physical| !physical.demands.is_empty());
        for physical in &mut physical {
            let batch = &mut physical.demands;
            // A demand's namespace selects its sole producer. Compare exact
            // keys in each already-paid vector before launching any observer.
            // Rooted I/O already uses this order; sorted certificate keys
            // need no sorting or allocation.
            if !batch.is_sorted() {
                batch.sort_unstable();
            }
            if batch.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err(RepositorySessionError::NativeWorkspace(
                    "physical demand refused before IO".into(),
                ));
            }
            let RetainedRootOwner::Physical(root) = &physical.row.root else {
                unreachable!()
            };
            crate::runtime::path_observation::rooted::validate_rooted_demands(root.anchor(), batch)
                .map_err(|_| {
                    RepositorySessionError::NativeWorkspace(
                        "physical batch refused before IO".into(),
                    )
                })?;
            let depth = if root.state().mode() == slug_bzlmod_v2::RepositoryWorkspaceMode::Process {
                64
            } else {
                2048
            };
            for demand in batch {
                let relative = demand
                    .path()
                    .as_path()
                    .strip_prefix(root.anchor().root().as_path())
                    .map_err(|_| {
                        RepositorySessionError::NativeWorkspace(
                            "physical path escapes anchor".into(),
                        )
                    })?;
                if relative.components().count() > depth {
                    return Err(RepositorySessionError::NativeWorkspace(
                        "physical path exceeds root bounds".into(),
                    ));
                }
            }
        }
        Ok(PhysicalObservationBatch {
            legacy: demands,
            physical,
            scope,
            _credit: Some(credit),
        })
    }
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
#[test]
fn physical_observation_storage_fits_live_frontier_without_duplicate_table() {
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
    use crate::runtime::repository_physical_root::RepositoryRootResources;

    const LIMIT: usize = 512 << 20;
    const ROOTS: usize = 432;
    const MATCHED: usize = 28_587;
    const LIVE: usize = 521_847_807;
    const PRIOR_RESERVATION: usize = 18_345_396;
    let duplicate_table = MATCHED * (std::mem::size_of::<PathObservationDemand>() + 64);
    let prior_without_maps =
        physical_observation_storage_bytes(ROOTS, MATCHED, 0).unwrap() + duplicate_table;
    let producer_maps = PRIOR_RESERVATION.checked_sub(prior_without_maps).unwrap();
    let required = physical_observation_storage_bytes(ROOTS, MATCHED, producer_maps).unwrap();
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(LIMIT, 8, 1).unwrap())
            .unwrap();
    let baseline = resources.snapshot().retained_bytes;
    // Hold the same prior retained ownership as the observed frontier, and
    // verify that admission debits no second entire demand table.
    let parked = resources.reserve(LIVE - baseline, 0, 0).unwrap();
    assert!(required <= LIMIT - LIVE);
    assert_eq!(required + duplicate_table, PRIOR_RESERVATION);
    assert!(resources.reserve(PRIOR_RESERVATION, 0, 0).is_err());

    let one_short = resources
        .reserve(LIMIT - LIVE - required + 1, 0, 0)
        .unwrap();
    assert!(resources.reserve(required, 0, 0).is_err());
    drop(one_short);
    let exact = resources.reserve(LIMIT - LIVE - required, 0, 0).unwrap();
    let admitted = resources.reserve(required, 0, 0).unwrap();
    assert_eq!(resources.snapshot().retained_bytes, LIMIT);
    drop((admitted, exact, parked));
    assert_eq!(resources.snapshot().retained_bytes, baseline);
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
#[test]
fn rooted_output_credit_keeps_local_meter_and_refuses_foreign_or_short_bank() {
    use std::time::Duration;
    use std::time::Instant;

    use crate::runtime::dice::source_service::SourceBufferReservation;
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
    use crate::runtime::repository_physical_root::RepositoryRootResources;

    const LIMIT: usize = 2 << 20;
    const LOCAL: usize = 4096;
    let path = NormalizedAbsolutePath::new("/rooted-output").unwrap();
    let demands = [PathObservationDemand::new(
        PathObservationNamespace::Materialization(PathObservationInstanceId::new(7)),
        path.clone(),
        PathObservationOperation::Lstat,
    )];

    for short in [0, 1] {
        let bank = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(LIMIT, 8, 1).unwrap(),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let make_scope = |bank| {
            SourceServiceScope::new_command(
                path.clone(),
                deadline,
                deadline + Duration::from_secs(1),
                Default::default(),
                bank,
            )
            .unwrap()
        };
        let scope = make_scope(bank.clone());
        let other_scope = make_scope(bank.clone());
        let maps = PhysicalObservationMap::storage_bytes_for_capacity(demands.len()).unwrap();
        let outer = bank
            .reserve(physical_observation_storage_bytes(1, demands.len(), maps).unwrap(), 0, 0)
            .unwrap();
        let make_output = |credit| PhysicalObservationOutput {
            credit,
            scope: &scope,
            demands: &demands,
        };
        let paid = make_output(&outer).covered_bytes(&scope, &demands);
        assert!(paid > maps && paid < LOCAL);
        assert_eq!(make_output(&outer).covered_bytes(&scope, &demands.clone()), 0);
        assert_eq!(make_output(&outer).covered_bytes(&other_scope, &demands), 0);
        let foreign = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(LIMIT, 8, 1).unwrap(),
        )
        .unwrap();
        let foreign = foreign.reserve(LOCAL, 0, 0).unwrap();
        assert_eq!(make_output(&foreign).covered_bytes(&scope, &demands), 0);

        let used = bank.snapshot().retained_bytes;
        let net = LOCAL - paid + std::mem::size_of::<SourceBufferReservation>();
        let pressure = bank.reserve(LIMIT - used - net + short, 0, 0).unwrap();
        let credit = scope.reserve_rooted_batch_buffer(
            LOCAL,
            &demands,
            Some(make_output(&outer)),
        );
        if short == 0 {
            let credit = credit.unwrap();
            assert_eq!(scope.snapshot().live_buffer_bytes, LOCAL);
            assert_eq!(bank.snapshot().retained_bytes, LIMIT);
            drop(credit);
        } else {
            assert!(matches!(
                credit,
                Err(SourceServiceError::RetainedBytes { used, requested, limit })
                    if used + requested == limit + 1 && requested == net as u64
            ));
        }
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        drop(pressure);
        assert_eq!(bank.snapshot().retained_bytes, used);
    }
}
