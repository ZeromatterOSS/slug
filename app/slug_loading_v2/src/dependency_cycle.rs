//! Immediate mixed Loading dependencies, scoped to one actual live DICE context.
//! Graph locks cover only synchronous bookkeeping; waits use cloned watch receivers.

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::sync::Mutex;

use allocative::Allocative;
use dice::DiceComputations;
use dice::DynKey;
use dice::Key;
use dice::UserCycleDetectorGuard;
use slug_bzlmod_v2::SourcePreparationOutcome;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;
use starlark_map::unordered_map::UnorderedMap;
use tokio::sync::watch;

use crate::module_extension::selected_scratch::HostSelectedExtensionScratchPrefixKey;
use crate::module_extension::selected_scratch::ObservedSelectedExtensionScratchPrefix;
use crate::module_extension::selected_scratch::SelectedScratchPrefixError;
use crate::module_extension::selected_scratch::ordinary_checkpoint_authority;

/// Every variant stores the complete concrete key, including mode and source route.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
enum Node {
    SelectedPreparationOwner(Arc<crate::module_extension::selected_source_preparation::SelectedPreparationOwnerKey>),
    ObservedRootMapping(Arc<slug_bzlmod_v2::HostRootRepositoryMappingObservationKey>),
    ObservedSelectedDemand(Arc<slug_bzlmod_v2::HostSelectedExtensionDemandObservationKey>),
    DataLabelRequests(Arc<crate::module_extension::selected_label_data::SelectedDataLabelRequestsKey>),
    DataLabelSources(Arc<crate::module_extension::selected_label_data::SelectedDataLabelSourcesKey>),
    RuntimeSourceRequests(Arc<crate::module_extension::runtime_sources::RuntimeSourceRequestsKey>),
    RuntimeSourceProfile(Arc<crate::module_extension::runtime_sources::RuntimeSourceProfileKey>),
    GuestNamespace(Arc<crate::module_extension::guest_namespace::SelectedGuestNamespaceFactsKey>),
    SelectedToolRequests(Arc<crate::module_extension::selected_tools::SelectedExtensionToolSourceRequestsKey>),
    SelectedToolSources(Arc<crate::module_extension::selected_tools::SelectedExtensionToolSourcesKey>),
    SelectedScratchPrefix(Arc<crate::module_extension::selected_scratch::HostSelectedExtensionScratchPrefixKey>),
    ExtensionDiscovery(Arc<crate::module_extension::selected_scratch::ExtensionDiscoveryKey>),
    SelectedLabelSource(Arc<slug_bzlmod_v2::SelectedLabelSourceKey>),
    LegacyBzl(Arc<crate::keys::BzlModuleEvalKey>),
    HostBzl(Arc<crate::bzl_module::HostBzlModuleEvalKey>),
    ObservedHostBzl(Arc<crate::bzl_module::HostBzlModuleObservationKey>),
    ExternalBzl(Arc<crate::bzl_module::ExternalBzlModuleEvalKey>),
    ObservedExternalBzl(Arc<crate::bzl_module::ExternalBzlModuleObservationKey>),
    PureOwner(Arc<crate::module_extension::HostSelectedExtensionOwnerPureKey>),
    ObservedPureOwner(Arc<crate::module_extension::HostSelectedExtensionOwnerPureObservationKey>),
    InnateOwner(Arc<crate::module_extension_innate_repository::HostPureInnateRepositoryOwnerKey>),
    ObservedInnateOwner(Arc<crate::module_extension_innate_repository::HostPureInnateRepositoryOwnerObservationKey>),
    Certificate(Arc<crate::module_extension_repository_validation::HostSelectedExtensionOwnerCertificateKey>),
    ObservedCertificate(Arc<crate::module_extension_repository_validation::HostSelectedExtensionOwnerCertificateObservationKey>),
    Definition(Arc<crate::generated_repository_definition::HostGeneratedRepositoryDefinitionKey>),
    ObservedDefinition(Arc<crate::generated_repository_definition::HostGeneratedRepositoryDefinitionObservationKey>),
    Route(Arc<crate::canonical_repository_route::HostCanonicalRepositoryRouteKey>),
    ObservedRoute(Arc<crate::canonical_repository_route::HostCanonicalRepositoryRouteObservationKey>),
    LoadRoute(Arc<crate::canonical_repository_load_route::HostCanonicalRepositoryLoadRouteKey>),
    ObservedLoadRoute(Arc<crate::canonical_repository_load_route::HostCanonicalRepositoryLoadRouteObservationKey>),
    FileEffect(Arc<crate::module_extension_repository_file_effect::HostSelectedRepositoryFileEffectKey>),
    ObservedFileEffect(Arc<crate::module_extension_repository_file_effect::HostSelectedRepositoryFileEffectObservationKey>),
}

impl Node {
    fn from_dyn(key: &DynKey) -> Option<Self> {
        if let Some(key) = key.downcast_ref::<crate::module_extension::selected_source_preparation::SelectedPreparationOwnerKey>() { return Some(Self::SelectedPreparationOwner(Arc::new(key.clone()))) }
        if let Some(key) =
            key.downcast_ref::<slug_bzlmod_v2::HostRootRepositoryMappingObservationKey>()
        {
            return Some(Self::ObservedRootMapping(Arc::new(key.clone())));
        }
        if let Some(key) =
            key.downcast_ref::<slug_bzlmod_v2::HostSelectedExtensionDemandObservationKey>()
        {
            return Some(Self::ObservedSelectedDemand(Arc::new(key.clone())));
        }
        if let Some(key)=key.downcast_ref::<crate::module_extension::selected_label_data::SelectedDataLabelRequestsKey>() {return Some(Self::DataLabelRequests(Arc::new(key.clone())))}
        if let Some(key)=key.downcast_ref::<crate::module_extension::selected_label_data::SelectedDataLabelSourcesKey>() {return Some(Self::DataLabelSources(Arc::new(key.clone())))}
        if let Some(key) =
            key.downcast_ref::<crate::module_extension::runtime_sources::RuntimeSourceRequestsKey>()
        {
            return Some(Self::RuntimeSourceRequests(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::module_extension::guest_namespace::SelectedGuestNamespaceFactsKey>() {
            return Some(Self::GuestNamespace(Arc::new(key.clone())));
        }
        if let Some(key) =
            key.downcast_ref::<crate::module_extension::runtime_sources::RuntimeSourceProfileKey>()
        {
            return Some(Self::RuntimeSourceProfile(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::module_extension::selected_tools::SelectedExtensionToolSourceRequestsKey>() {
            return Some(Self::SelectedToolRequests(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::module_extension::selected_tools::SelectedExtensionToolSourcesKey>() {
            return Some(Self::SelectedToolSources(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::module_extension::selected_scratch::HostSelectedExtensionScratchPrefixKey>() {
            return Some(Self::SelectedScratchPrefix(Arc::new(key.clone())));
        }
        if let Some(key) =
            key.downcast_ref::<crate::module_extension::selected_scratch::ExtensionDiscoveryKey>()
        {
            return Some(Self::ExtensionDiscovery(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<slug_bzlmod_v2::SelectedLabelSourceKey>() {
            return Some(Self::SelectedLabelSource(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::keys::BzlModuleEvalKey>() {
            return Some(Self::LegacyBzl(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::bzl_module::HostBzlModuleEvalKey>() {
            return Some(Self::HostBzl(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::bzl_module::HostBzlModuleObservationKey>() {
            return Some(Self::ObservedHostBzl(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::bzl_module::ExternalBzlModuleEvalKey>() {
            return Some(Self::ExternalBzl(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::bzl_module::ExternalBzlModuleObservationKey>()
        {
            return Some(Self::ObservedExternalBzl(Arc::new(key.clone())));
        }
        if let Some(key) =
            key.downcast_ref::<crate::module_extension::HostSelectedExtensionOwnerPureKey>()
        {
            return Some(Self::PureOwner(Arc::new(key.clone())));
        }
        if let Some(key) = key
            .downcast_ref::<crate::module_extension::HostSelectedExtensionOwnerPureObservationKey>()
        {
            return Some(Self::ObservedPureOwner(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::module_extension_innate_repository::HostPureInnateRepositoryOwnerKey>() {
            return Some(Self::InnateOwner(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::module_extension_innate_repository::HostPureInnateRepositoryOwnerObservationKey>() {
            return Some(Self::ObservedInnateOwner(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::module_extension_repository_validation::HostSelectedExtensionOwnerCertificateKey>() {
            return Some(Self::Certificate(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::module_extension_repository_validation::HostSelectedExtensionOwnerCertificateObservationKey>() {
            return Some(Self::ObservedCertificate(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::generated_repository_definition::HostGeneratedRepositoryDefinitionKey>() {
            return Some(Self::Definition(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::generated_repository_definition::HostGeneratedRepositoryDefinitionObservationKey>() {
            return Some(Self::ObservedDefinition(Arc::new(key.clone())));
        }
        if let Some(key) =
            key.downcast_ref::<crate::canonical_repository_route::HostCanonicalRepositoryRouteKey>()
        {
            return Some(Self::Route(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::canonical_repository_route::HostCanonicalRepositoryRouteObservationKey>() {
            return Some(Self::ObservedRoute(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::canonical_repository_load_route::HostCanonicalRepositoryLoadRouteKey>() {
            return Some(Self::LoadRoute(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::canonical_repository_load_route::HostCanonicalRepositoryLoadRouteObservationKey>() {
            return Some(Self::ObservedLoadRoute(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::module_extension_repository_file_effect::HostSelectedRepositoryFileEffectKey>() {
            return Some(Self::FileEffect(Arc::new(key.clone())));
        }
        if let Some(key) = key.downcast_ref::<crate::module_extension_repository_file_effect::HostSelectedRepositoryFileEffectObservationKey>() {
            return Some(Self::ObservedFileEffect(Arc::new(key.clone())));
        }
        None
    }

    fn pure_bzl_family(&self) -> Option<u8> {
        match self {
            Self::LegacyBzl(_) => Some(0),
            Self::HostBzl(_) => Some(1),
            Self::ObservedHostBzl(_) => Some(2),
            Self::ExternalBzl(_) => Some(3),
            Self::ObservedExternalBzl(_) => Some(4),
            _ => None,
        }
    }
}

impl fmt::Display for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SelectedPreparationOwner(key) => write!(f, "SelectedPreparationOwner({key})"),
            Self::ObservedRootMapping(key) => write!(f, "ObservedRootMapping({key})"),
            Self::ObservedSelectedDemand(key) => write!(f, "ObservedSelectedDemand({key})"),
            Self::DataLabelRequests(key) => write!(f, "DataLabelRequests({key})"),
            Self::DataLabelSources(key) => write!(f, "DataLabelSources({key})"),
            Self::RuntimeSourceRequests(key) => write!(f, "RuntimeSourceRequests({key})"),
            Self::RuntimeSourceProfile(key) => write!(f, "RuntimeSourceProfile({key})"),
            Self::GuestNamespace(key) => write!(f, "GuestNamespace({key})"),
            Self::SelectedToolRequests(key) => write!(f, "SelectedToolRequests({key})"),
            Self::SelectedToolSources(key) => write!(f, "SelectedToolSources({key})"),
            Self::SelectedLabelSource(key) => write!(f, "SelectedLabelSource({key})"),
            Self::SelectedScratchPrefix(key) => write!(f, "SelectedScratchPrefix({key})"),
            Self::ExtensionDiscovery(key) => write!(f, "ExtensionDiscovery({key})"),
            Self::LegacyBzl(key) => write!(f, "LegacyBzl({key})"),
            Self::HostBzl(key) => write!(f, "HostBzl({key})"),
            Self::ObservedHostBzl(key) => write!(f, "ObservedHostBzl({key})"),
            Self::ExternalBzl(key) => write!(f, "ExternalBzl({key})"),
            Self::ObservedExternalBzl(key) => write!(f, "ObservedExternalBzl({key})"),
            Self::PureOwner(key) => write!(f, "PureOwner({key})"),
            Self::ObservedPureOwner(key) => write!(f, "ObservedPureOwner({key})"),
            Self::InnateOwner(key) => write!(f, "InnateOwner({key})"),
            Self::ObservedInnateOwner(key) => write!(f, "ObservedInnateOwner({key})"),
            Self::Certificate(key) => write!(f, "Certificate({key})"),
            Self::ObservedCertificate(key) => write!(f, "ObservedCertificate({key})"),
            Self::Definition(key) => write!(f, "Definition({key})"),
            Self::ObservedDefinition(key) => write!(f, "ObservedDefinition({key})"),
            Self::Route(key) => write!(f, "Route({key})"),
            Self::ObservedRoute(key) => write!(f, "ObservedRoute({key})"),
            Self::LoadRoute(key) => write!(f, "LoadRoute({key})"),
            Self::ObservedLoadRoute(key) => write!(f, "ObservedLoadRoute({key})"),
            Self::FileEffect(key) => write!(f, "FileEffect({key})"),
            Self::ObservedFileEffect(key) => write!(f, "ObservedFileEffect({key})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) struct DependencyCycle {
    nodes: Arc<[Arc<Node>]>,
}

struct BoundedWriter<'a, W> {
    writer: &'a mut W,
    remaining: usize,
    overflow: bool,
}

impl<W: fmt::Write> fmt::Write for BoundedWriter<'_, W> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if let Some((end, _)) = text.char_indices().nth(self.remaining) {
            self.writer.write_str(&text[..end])?;
            self.remaining = 0;
            self.overflow = true;
            // Stop the source formatter before it visits the rest of the key.
            Err(fmt::Error)
        } else {
            self.writer.write_str(text)?;
            self.remaining -= text.chars().count();
            Ok(())
        }
    }
}

fn write_bounded(
    writer: &mut impl fmt::Write,
    value: &impl fmt::Display,
    limit: usize,
) -> fmt::Result {
    let mut bounded = BoundedWriter {
        writer,
        remaining: limit,
        overflow: false,
    };
    let result = fmt::write(&mut bounded, format_args!("{value}"));
    if bounded.overflow {
        bounded.writer.write_str("...")
    } else {
        result
    }
}

impl fmt::Display for DependencyCycle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("cycle detected in generated repository dependencies: ")?;
        for (index, node) in self.nodes.iter().take(12).enumerate() {
            if index != 0 {
                f.write_str(" -> ")?;
            }
            // Diagnostic presentation is bounded; node equality retains the complete key.
            write_bounded(f, node, 256)?;
        }
        if self.nodes.len() > 12 {
            f.write_str(" -> ...")?;
        }
        Ok(())
    }
}

impl std::error::Error for DependencyCycle {}

#[derive(Debug)]
pub(crate) enum DependencyComputeError {
    // Preserve the concrete DiceError as a source, without a new dependency.
    Dice(anyhow::Error),
    Cycle(DependencyCycle),
}

impl fmt::Display for DependencyComputeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dice(error) => error.fmt(f),
            Self::Cycle(cycle) => cycle.fmt(f),
        }
    }
}

impl std::error::Error for DependencyComputeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Dice(error) => Some(error.as_ref()),
            Self::Cycle(cycle) => Some(cycle),
        }
    }
}

struct Attempt {
    id: u64,
    edges: SmallSet<Arc<Node>>,
    notification: watch::Sender<Option<DependencyCycle>>,
}

#[derive(Default)]
struct State {
    next_id: u64,
    active: UnorderedMap<Arc<Node>, Attempt>,
}

impl State {
    fn retire(&mut self, node: &Arc<Node>, id: u64) {
        if self
            .active
            .get(node)
            .is_some_and(|attempt| attempt.id == id)
        {
            self.active.remove(node);
            // Incoming edges belong to their live source attempts. A child finish
            // may be a cancelled predecessor handoff, after its parent has already
            // registered the replacement wait. Keep those logical targets until
            // the source retires; path traversal still requires an active child.
        }
    }

    fn path(&self, start: &Arc<Node>, goal: &Arc<Node>) -> Option<Vec<Arc<Node>>> {
        let mut visited = SmallSet::new();
        let mut parents: SmallMap<Arc<Node>, Arc<Node>> = SmallMap::new();
        let mut pending = vec![start.clone()];
        visited.insert(start.clone());
        while let Some(node) = pending.pop() {
            let Some(attempt) = self.active.get(&node) else {
                continue;
            };
            if &node == goal {
                let mut path = vec![node.clone()];
                let mut current = node;
                while &current != start {
                    current = parents
                        .get(&current)
                        .expect("visited node has a parent")
                        .clone();
                    path.push(current.clone());
                }
                path.reverse();
                return Some(path);
            }
            for child in &attempt.edges {
                if visited.insert(child.clone()) {
                    parents.insert(child.clone(), node.clone());
                    pending.push(child.clone());
                }
            }
        }
        None
    }

    fn notifications(
        &self,
        source: &Arc<Node>,
    ) -> Vec<(watch::Sender<Option<DependencyCycle>>, DependencyCycle)> {
        let mut notifications = Vec::new();
        let Some(attempt) = self.active.get(source) else {
            return notifications;
        };
        for child in &attempt.edges {
            if !self.active.contains_key(child) {
                continue;
            }
            let Some(mut nodes) = self.path(child, source) else {
                continue;
            };
            let family = source.pure_bzl_family();
            if family.is_some() && nodes.iter().all(|node| node.pure_bzl_family() == family) {
                continue; // Existing isolated .bzl detector owns these projections.
            }
            nodes.insert(0, source.clone());
            let cycle = DependencyCycle {
                nodes: nodes.into(),
            };
            let mut sent = SmallSet::new();
            for node in cycle.nodes.iter() {
                if sent.insert(node.clone()) {
                    notifications.push((
                        self.active.get(node).unwrap().notification.clone(),
                        cycle.clone(),
                    ));
                }
            }
        }
        notifications
    }
}

#[derive(Default)]
pub(crate) struct DependencyCycleGraph {
    state: Mutex<State>,
}

impl DependencyCycleGraph {
    pub(crate) fn start(self: &Arc<Self>, key: &DynKey) -> Option<DependencyCycleGuard> {
        let node = Arc::new(Node::from_dyn(key)?);
        let (notification, receiver) = watch::channel(None);
        let id = {
            let mut state = self.state.lock().expect("dependency graph lock poisoned");
            // DICE serializes same-key/version workers (worker awaits any cancelled predecessor).
            // Exact IDs also make a retained old guard harmless after callback/replacement.
            if let Some(old_id) = state.active.get(&node).map(|attempt| attempt.id) {
                state.retire(&node, old_id);
            }
            let id = state.next_id;
            state.next_id = id.checked_add(1).expect("dependency attempt ID exhausted");
            state.active.insert(
                node.clone(),
                Attempt {
                    id,
                    edges: SmallSet::new(),
                    notification,
                },
            );
            // Incoming pending edges now resolve to this attempt. Its empty outgoing set
            // cannot close a cycle until its first immediate add_edge call.
            id
        };
        Some(DependencyCycleGuard {
            graph: self.clone(),
            node,
            id,
            receiver,
        })
    }

    pub(crate) fn finish(&self, key: &DynKey) {
        let Some(node) = Node::from_dyn(key).map(Arc::new) else {
            return;
        };
        let mut state = self.state.lock().expect("dependency graph lock poisoned");
        if let Some(id) = state.active.get(&node).map(|attempt| attempt.id) {
            state.retire(&node, id);
        }
    }

    fn notify(notifications: Vec<(watch::Sender<Option<DependencyCycle>>, DependencyCycle)>) {
        for (sender, cycle) in notifications {
            sender.send_replace(Some(cycle));
        }
    }
}

pub(crate) struct DependencyCycleGuard {
    graph: Arc<DependencyCycleGraph>,
    node: Arc<Node>,
    id: u64,
    receiver: watch::Receiver<Option<DependencyCycle>>,
}

impl DependencyCycleGuard {
    pub(crate) async fn guard_this<R>(
        &self,
        future: impl Future<Output = R>,
    ) -> Result<R, DependencyCycle> {
        let mut receiver = self.receiver.clone();
        let notification = async {
            loop {
                if let Some(cycle) = receiver.borrow().clone() {
                    return cycle;
                }
                if receiver.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        };
        tokio::pin!(notification);
        tokio::select! { biased; cycle = &mut notification => Err(cycle), value = future => Ok(value) }
    }
}

impl UserCycleDetectorGuard for DependencyCycleGuard {
    fn add_edge(&self, key: &DynKey) {
        let Some(child) = Node::from_dyn(key).map(Arc::new) else {
            return;
        };
        let notifications = {
            let mut state = self
                .graph
                .state
                .lock()
                .expect("dependency graph lock poisoned");
            let Some(attempt) = state.active.get_mut(&self.node) else {
                return;
            };
            if attempt.id != self.id {
                return;
            }
            attempt.edges.insert(child);
            state.notifications(&self.node)
        };
        DependencyCycleGraph::notify(notifications);
    }

    fn type_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
}

impl Drop for DependencyCycleGuard {
    fn drop(&mut self) {
        self.graph
            .state
            .lock()
            .expect("dependency graph lock poisoned")
            .retire(&self.node, self.id);
    }
}

pub(crate) async fn compute_guarded<K: Key>(
    ctx: &mut DiceComputations<'_>,
    key: &K,
) -> Result<K::Value, DependencyComputeError> {
    let guard = ctx
        .cycle_guard::<DependencyCycleGuard>()
        .map_err(|error| DependencyComputeError::Dice(anyhow::Error::new(error)))?;
    compute_with_guard(ctx, key, guard.as_deref()).await
}

pub(crate) async fn compute_with_guard<K: Key>(
    ctx: &mut DiceComputations<'_>,
    key: &K,
    guard: Option<&DependencyCycleGuard>,
) -> Result<K::Value, DependencyComputeError> {
    let result = match guard {
        Some(guard) => guard.guard_this(ctx.compute(key)).await,
        None => Ok(ctx.compute(key).await),
    };
    match result {
        Ok(result) => {
            result.map_err(|error| DependencyComputeError::Dice(anyhow::Error::new(error)))
        }
        Err(cycle) => {
            let _unused = ctx.compute(&crate::bzl_module::BzlLoadCyclePoisonKey).await;
            Err(DependencyComputeError::Cycle(cycle))
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod handoff_tests;

#[cfg(test)]
mod warm_tests;

/// Private source preparation uses the same mixed graph guard as Loading waits.
#[doc(hidden)]
pub async fn compute_selected_label_source(
    ctx: &mut DiceComputations<'_>,
    key: &slug_bzlmod_v2::SelectedLabelSourceKey,
) -> Result<
    slug_bzlmod_v2::SourcePreparationOutcome<
        Result<
            slug_bzlmod_v2::ObservedSelectedLabelSource,
            slug_bzlmod_v2::SelectedLabelSourceError,
        >,
    >,
    slug_bzlmod_v2::SelectedLabelSourceError,
> {
    compute_guarded(ctx, key)
        .await
        .map_err(|_| slug_bzlmod_v2::SelectedLabelSourceError::Compute)
}

/// Guard the normal first-process producer and authenticate live resources on warm reuse.
#[doc(hidden)]
pub async fn compute_selected_scratch_prefix(
    ctx: &mut DiceComputations<'_>,
    key: &crate::module_extension::selected_scratch::HostSelectedExtensionScratchPrefixKey,
) -> Result<<crate::module_extension::selected_scratch::HostSelectedExtensionScratchPrefixKey as Key>::Value, crate::module_extension::selected_scratch::SelectedScratchPrefixError>{
    use crate::module_extension::selected_scratch::SelectedScratchPrefixError;
    use crate::module_extension::selected_scratch::reobserve_ordinary_checkpoint;
    if key.is_ordinary() {
        return reobserve_ordinary_checkpoint(ctx, key, None).await;
    }
    // Per-attempt authority must be present even when DICE can reuse a value.
    if key.process_index() != 0 {
        crate::module_extension::selected_scratch::require_replay(ctx, key).await?;
    }
    let outcome = compute_guarded(ctx, key)
        .await
        .map_err(|_| SelectedScratchPrefixError::operational())?;
    if let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) = &outcome {
        let resources = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::SelectedScratchResources>()
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        if !value.matches_key(key) || !value.same_resources(resources) {
            return Err(SelectedScratchPrefixError::operational());
        }
    }
    Ok(outcome)
}

async fn compute_with_checkpoint<K, T, E>(
    ctx: &mut DiceComputations<'_>,
    key: &K,
    checkpoint: &HostSelectedExtensionScratchPrefixKey,
    prefix: impl FnOnce(&T) -> &ObservedSelectedExtensionScratchPrefix,
) -> Result<K::Value, SelectedScratchPrefixError>
where
    K: Key<Value = SourcePreparationOutcome<Result<T, E>>>,
{
    let authority = ordinary_checkpoint_authority(ctx, checkpoint).await?;
    let value = compute_guarded(ctx, key)
        .await
        .map_err(|_| SelectedScratchPrefixError::operational())?;
    if let Some((authority, deadline)) = authority {
        if std::time::Instant::now() >= deadline
            || matches!(&value, SourcePreparationOutcome::Complete(Ok(value))
                if !prefix(value).matches_ordinary_checkpoint(checkpoint, &authority))
        {
            return Err(SelectedScratchPrefixError::operational());
        }
    }
    Ok(value)
}

/// Guarded lower requests stay independently computable during native fulfillment.
pub async fn compute_selected_tool_source_requests(
    ctx: &mut DiceComputations<'_>,
    key: &crate::module_extension::selected_tools::SelectedExtensionToolSourceRequestsKey,
) -> Result<
    <crate::module_extension::selected_tools::SelectedExtensionToolSourceRequestsKey as Key>::Value,
    crate::module_extension::selected_tools::SelectedToolSourcesError,
> {
    use crate::module_extension::selected_tools::SelectedToolSourcesError;
    let outcome = compute_with_checkpoint(ctx, key, key.checkpoint(), |value| value.prefix())
        .await
        .map_err(|_| SelectedToolSourcesError::operational())?;
    if let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) = &outcome {
        let resources = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::SelectedScratchResources>()
            .map_err(|_| SelectedToolSourcesError::operational())?;
        if !value.matches_key(key) || !value.same_resources(resources) {
            return Err(SelectedToolSourcesError::operational());
        }
    }
    Ok(outcome)
}
/// Current userdata is checked even if DICE returns a warm completed certificate.
pub async fn compute_selected_tool_sources(
    ctx: &mut DiceComputations<'_>,
    key: &crate::module_extension::selected_tools::SelectedExtensionToolSourcesKey,
) -> Result<
    <crate::module_extension::selected_tools::SelectedExtensionToolSourcesKey as Key>::Value,
    crate::module_extension::selected_tools::SelectedToolSourcesError,
> {
    use crate::module_extension::selected_tools::SelectedToolSourcesError;
    let outcome = compute_with_checkpoint(ctx, key, key.checkpoint(), |value| value.prefix())
        .await
        .map_err(|_| SelectedToolSourcesError::operational())?;
    if let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) = &outcome {
        let resources = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::SelectedScratchResources>()
            .map_err(|_| SelectedToolSourcesError::operational())?;
        let transaction = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::SelectedScratchElfMetadataTransaction>()
            .map_err(|_| SelectedToolSourcesError::operational())?;
        if !value.matches_key(key)
            || !value.same_resources(resources)
            || !value.authorized_by(transaction, resources)
        {
            return Err(SelectedToolSourcesError::operational());
        }
    }
    Ok(outcome)
}

/// Guard both normal computation and warm reuse against current declaration authority.
pub async fn compute_runtime_source_requests(
    ctx: &mut DiceComputations<'_>,
    key: &crate::module_extension::runtime_sources::RuntimeSourceRequestsKey,
) -> Result<
    <crate::module_extension::runtime_sources::RuntimeSourceRequestsKey as Key>::Value,
    crate::module_extension::runtime_sources::RuntimeSourcesError,
> {
    use crate::module_extension::runtime_sources::RuntimeSourcesError;
    let checkpoint = key.tool_requests_key().checkpoint();
    let outcome =
        compute_with_checkpoint(ctx, key, checkpoint, |value| value.tool_requests().prefix())
            .await
            .map_err(|_| RuntimeSourcesError::operational())?;
    if let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) = &outcome {
        let resources = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::SelectedScratchResources>()
            .map_err(|_| RuntimeSourcesError::operational())?;
        let transaction = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::RuntimeSourceDeclarationTransaction>()
            .map_err(|_| RuntimeSourcesError::operational())?;
        if !value.matches_key(key)
            || !value.same_resources(resources)
            || !transaction.same_budget(resources.descriptor_budget())
            || !value.authorized_by(transaction)
        {
            return Err(RuntimeSourcesError::operational());
        }
    }
    Ok(outcome)
}

/// A completed profile additionally requires current full tool scratch authorization.
pub async fn compute_runtime_source_profile(
    ctx: &mut DiceComputations<'_>,
    key: &crate::module_extension::runtime_sources::RuntimeSourceProfileKey,
) -> Result<
    <crate::module_extension::runtime_sources::RuntimeSourceProfileKey as Key>::Value,
    crate::module_extension::runtime_sources::RuntimeSourcesError,
> {
    use crate::module_extension::runtime_sources::RuntimeSourcesError;
    let checkpoint = key.requests_key().tool_requests_key().checkpoint();
    let outcome =
        compute_with_checkpoint(ctx, key, checkpoint, |value| value.tool_sources().prefix())
            .await
            .map_err(|_| RuntimeSourcesError::operational())?;
    if let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) = &outcome {
        let resources = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::SelectedScratchResources>()
            .map_err(|_| RuntimeSourcesError::operational())?;
        let transaction = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::RuntimeSourceDeclarationTransaction>()
            .map_err(|_| RuntimeSourcesError::operational())?;
        let scratch = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::SelectedScratchElfMetadataTransaction>()
            .map_err(|_| RuntimeSourcesError::operational())?;
        if !value.matches_key(key)
            || !value.same_resources(resources)
            || !transaction.same_budget(resources.descriptor_budget())
            || !value.authorized_by(transaction, scratch, resources)
        {
            return Err(RuntimeSourcesError::operational());
        }
    }
    Ok(outcome)
}

/// Warm userdata authority is checked separately from DICE structural equality.
pub async fn compute_selected_guest_namespace_facts(
    ctx: &mut DiceComputations<'_>,
    key: &crate::module_extension::guest_namespace::SelectedGuestNamespaceFactsKey,
) -> Result<
    <crate::module_extension::guest_namespace::SelectedGuestNamespaceFactsKey as Key>::Value,
    crate::module_extension::guest_namespace::GuestNamespaceFactsError,
> {
    use crate::module_extension::guest_namespace::GuestNamespaceFactsError;
    let checkpoint = key
        .profile_key()
        .requests_key()
        .tool_requests_key()
        .checkpoint();
    let outcome = compute_with_checkpoint(ctx, key, checkpoint, |value| {
        value.profile().tool_sources().prefix()
    })
    .await
    .map_err(|_| GuestNamespaceFactsError::operational())?;
    if let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) = &outcome {
        let r = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::SelectedScratchResources>()
            .map_err(|_| GuestNamespaceFactsError::operational())?;
        let guest = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::GuestNamespaceTransaction>()
            .map_err(|_| GuestNamespaceFactsError::operational())?;
        let runtime = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::RuntimeSourceDeclarationTransaction>()
            .map_err(|_| GuestNamespaceFactsError::operational())?;
        let scratch = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::SelectedScratchElfMetadataTransaction>()
            .map_err(|_| GuestNamespaceFactsError::operational())?;
        if !value.matches_key(key)
            || !value.same_resources(r)
            || !value.authorized_by(guest, runtime, scratch, r)
        {
            return Err(GuestNamespaceFactsError::operational());
        }
    }
    Ok(outcome)
}

/// Normal issued-Label requests retain no payload-bearing key and recheck live authority.
pub async fn compute_selected_data_label_requests(
    ctx: &mut DiceComputations<'_>,
    key: &crate::module_extension::selected_label_data::SelectedDataLabelRequestsKey,
) -> Result<
    crate::module_extension::selected_label_data::RequestsValue,
    crate::module_extension::selected_label_data::SelectedDataLabelError,
> {
    use crate::module_extension::selected_label_data as data;
    let checkpoint = key.runtime_requests_key().tool_requests_key().checkpoint();
    let v = compute_with_checkpoint(ctx, key, checkpoint, |value| {
        value.runtime_requests().tool_requests().prefix()
    })
    .await
    .map_err(|_| data::SelectedDataLabelError::operational())?;
    if let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) = &v {
        if !value.matches_key(key) {
            return Err(data::SelectedDataLabelError::operational());
        }
        data::authorize_requests(ctx, value)?;
    }
    Ok(v)
}
/// Full profile/member bindings and live authority are checked even on cached Complete.
pub async fn compute_selected_data_label_sources(
    ctx: &mut DiceComputations<'_>,
    key: &crate::module_extension::selected_label_data::SelectedDataLabelSourcesKey,
) -> Result<
    crate::module_extension::selected_label_data::SourcesValue,
    crate::module_extension::selected_label_data::SelectedDataLabelError,
> {
    use crate::module_extension::selected_label_data as data;
    let checkpoint = key
        .profile_key()
        .requests_key()
        .tool_requests_key()
        .checkpoint();
    let v = compute_with_checkpoint(ctx, key, checkpoint, |value| {
        value.profile().tool_sources().prefix()
    })
    .await
    .map_err(|_| data::SelectedDataLabelError::operational())?;
    if let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) = &v {
        if !value.matches_key(key) {
            return Err(data::SelectedDataLabelError::operational());
        }
        data::authorize_sources(ctx, value)?;
    }
    Ok(v)
}

/// The compact owner selector waits only on the observed, downward Bzlmod source DAG.
#[doc(hidden)]
pub async fn compute_selected_preparation_owner(
    ctx: &mut DiceComputations<'_>,
    key: &crate::module_extension::selected_source_preparation::SelectedPreparationOwnerKey,
) -> Result<
    <crate::module_extension::selected_source_preparation::SelectedPreparationOwnerKey as Key>::Value,
    crate::module_extension::selected_source_preparation::SelectedPreparationOwnerError,
>{
    use crate::module_extension::selected_source_preparation::SelectedPreparationOwnerError;
    use crate::module_extension::selected_source_preparation::{self};
    if std::time::Instant::now() >= selected_source_preparation::deadline(ctx) {
        return Err(SelectedPreparationOwnerError::operational());
    }
    let resources = ctx
        .per_transaction_data()
        .data
        .get::<slug_bzlmod_v2::SelectedScratchResources>()
        .map_err(|_| SelectedPreparationOwnerError::operational())?;
    if !key.same_resources(resources) {
        return Err(SelectedPreparationOwnerError::operational());
    }
    let outcome = compute_guarded(ctx, key)
        .await
        .map_err(|_| SelectedPreparationOwnerError::operational())?;
    if let slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) = &outcome {
        let resources = ctx
            .per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::SelectedScratchResources>()
            .map_err(|_| SelectedPreparationOwnerError::operational())?;
        if !value.matches_key(key)
            || !value.same_resources(resources)
            || std::time::Instant::now() >= selected_source_preparation::deadline(ctx)
        {
            return Err(SelectedPreparationOwnerError::operational());
        }
    }
    Ok(outcome)
}
