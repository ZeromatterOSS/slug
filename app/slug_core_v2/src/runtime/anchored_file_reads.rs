//! Continue one admitted path reader within a path observation round.

use std::cell::Cell;
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use slug_bzlmod_v2::RepositoryMaterializationInstanceLookupError;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy;
use slug_bzlmod_v2::RepositoryMaterializationResultEpoch;
use slug_workspace_v2::FileReadProgress;
use slug_workspace_v2::ImageDescriptorReservation;
use slug_workspace_v2::NeedPathObservations;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathNodeKind;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;
use slug_workspace_v2::ResolvedPathState;

use super::NativeDemandCommand;
use super::NativeDemandSessionError;
use super::input_image_bridge::observe_command_paths;
use super::source_service::SourceBufferReservation;
use super::source_service::SourceServiceError;

const MAX_FACTS: usize = 32;
const MAX_PATH: usize = 4096;
const MAX_RESOLVER_BYTES: usize = 256 * 1024;
const MAX_FILE_BYTES: i64 = 256 * 1024;
const ORDINARY_PUBLICATION_LIMIT: usize = 128;
// Prepay candidate path/name owners, exact result rows and epoch construction.
const MAX_FACT_BYTES: usize = MAX_FACTS * (4 * MAX_PATH + 1024);

type Fact = (PathObservationDemand, Arc<PathObservationResult>);

#[derive(Clone, Copy)]
enum QueryPathStat {
    Host,
    NoMarker,
    Kind,
    EpochLimit,
    MetadataSkip,
    NoTerminal,
    Terminal,
    Lstat,
    Link,
    Directory,
    Bytes,
}

#[derive(Default)]
pub(super) struct QueryPathCensus([AtomicU64; QueryPathStat::Bytes as usize + 1], AtomicU64);

impl QueryPathCensus {
    fn count(&self, stat: QueryPathStat) {
        self.0[stat as usize].fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn summary(&self) -> String {
        format!(
            " path_resume(host/no_marker/kind/epoch/meta/no_term/term; added stat/link/dir/bytes)={:?} checkout_host_pairs_ready={}",
            self.0.each_ref().map(|n| n.load(Ordering::Relaxed)),
            self.1.load(Ordering::Relaxed),
        )
    }
}

enum RouteStop {
    Boundary,
    Refused(NativeDemandSessionError),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum WorkspacePathPair {
    Eligible,
    NoFreshPaths,
    DemandLimit,
    HostPath,
    UnsupportedOperation,
    UnavailableRoot,
    LegacyRoot,
    OutsideRoot,
}

/// Select a bounded prefix of exact demands after the writer advances. A
/// fresh unsupported row ends the prefix, even if later rows are eligible.
fn published_workspace_prefix(
    command: &NativeDemandCommand<'_>,
    paths: &NeedPathObservations,
    max_publications: usize,
) -> (Vec<PathObservationDemand>, Option<WorkspacePathPair>) {
    let workspace = command.runtime.repository_materializer.workspace();
    let mut selected_root = None;
    let mut prefix = Vec::new();
    let boundary = paths
        .demands()
        .iter()
        .take(MAX_FACTS)
        .try_for_each(|demand| {
            if command.path_observations.get(demand).is_some() {
                return Ok(());
            }
            let PathObservationNamespace::Materialization(instance) = demand.namespace() else {
                if !is_workspace_host_metadata(workspace.as_path(), demand) {
                    return Err(WorkspacePathPair::HostPath);
                }
                prefix.push(demand.clone());
                return Ok(());
            };
            if !matches!(
                demand.operation(),
                PathObservationOperation::Lstat
                    | PathObservationOperation::ReadLink
                    | PathObservationOperation::DirectoryEntries
                    | PathObservationOperation::FileBytes
                    | PathObservationOperation::FileDigest
            ) {
                return Err(WorkspacePathPair::UnsupportedOperation);
            }
            // Demand order groups namespaces, so each selected root needs one lookup.
            if selected_root.is_none_or(|(selected, _)| selected != instance) {
                let Ok(Some(view)) = command.repository_results.borrowed_instance_for_namespace(
                    workspace,
                    instance,
                    max_publications,
                ) else {
                    return Err(WorkspacePathPair::UnavailableRoot);
                };
                if !matches!(
                    view.request().kind,
                    RepositoryMaterializationKind::GeneralWorkspace(_)
                ) {
                    return Err(WorkspacePathPair::LegacyRoot);
                }
                selected_root = Some((instance, view.generation_root()));
            }
            let path = demand.path().as_path();
            if path.as_os_str().len() > MAX_PATH
                || !selected_root.is_some_and(|(_, root)| path.starts_with(root))
            {
                return Err(WorkspacePathPair::OutsideRoot);
            }
            prefix.push(demand.clone());
            Ok(())
        });
    let boundary = boundary
        .err()
        .or((paths.demands().len() > MAX_FACTS).then_some(WorkspacePathPair::DemandLimit));
    (prefix, boundary)
}

pub(super) fn observe_published_workspace_prefix(
    command: &mut NativeDemandCommand<'_>,
    paths: &NeedPathObservations,
    max_publications: usize,
) -> Result<WorkspacePathPair, NativeDemandSessionError> {
    let (mut demands, boundary) = published_workspace_prefix(command, paths, max_publications);
    let pairs_materialization = demands.last().is_some_and(|demand| {
        matches!(
            demand.namespace(),
            PathObservationNamespace::Materialization(_)
        )
    });
    if !pairs_materialization {
        demands = staged_host_metadata(command, paths);
    }
    if demands.is_empty() {
        return Ok(boundary.unwrap_or(WorkspacePathPair::NoFreshPaths));
    }

    #[cfg(all(test, feature = "native-probe-observer"))]
    let host_facts = demands
        .iter()
        .take_while(|demand| demand.namespace() == PathObservationNamespace::Host)
        .count();
    #[cfg(test)]
    if pairs_materialization {
        command
            .runtime
            .native_demand_sessions
            .mark_workspace_stage("path_observation");
    }
    #[cfg(feature = "native-probe-observer")]
    let phase = if pairs_materialization {
        command
            .runtime
            .probe_phase(crate::runtime::probe_observer::Phase::NeedPath)
    } else {
        None
    };
    let observed = observe_command_paths(command, demands)?;
    #[cfg(all(test, feature = "native-probe-observer"))]
    let initial_facts = observed.observations().len();
    // Keep the original leading file route and only extend a complete batch.
    // A partial prefix supplies its exact rows without crossing the barrier.
    let observed = if pairs_materialization && boundary.is_none() {
        extend(command, paths, observed)?
    } else {
        observed
    };
    command.publish_path_observations(&observed)?;
    #[cfg(all(test, feature = "native-probe-observer"))]
    if let Some(observer) = &command.runtime.probe_observer {
        if host_facts != 0 {
            observer.record_staged_host_metadata(host_facts);
        }
        if pairs_materialization {
            observer.record_staged_path_round(observed.observations().len() - initial_facts);
        }
    }
    #[cfg(feature = "native-probe-observer")]
    if let Some(phase) = phase {
        phase.finish();
    }
    Ok(if pairs_materialization {
        WorkspacePathPair::Eligible
    } else {
        boundary.unwrap_or(WorkspacePathPair::HostPath)
    })
}

/// Observe only an already-demanded, bounded prefix of checkout metadata
/// after a successful writer batch. Byte reads stay on the ordinary path turn.
fn staged_host_metadata(
    command: &NativeDemandCommand<'_>,
    paths: &NeedPathObservations,
) -> Vec<PathObservationDemand> {
    let workspace = command
        .runtime
        .repository_materializer
        .workspace()
        .as_path();
    paths
        .demands()
        .iter()
        .take_while(|demand| demand.namespace() == PathObservationNamespace::Host)
        .take(MAX_FACTS)
        .filter(|demand| {
            is_workspace_host_metadata(workspace, demand)
                && command.path_observations.get(demand).is_none()
        })
        .cloned()
        .collect()
}

fn is_workspace_host_metadata(workspace: &Path, demand: &PathObservationDemand) -> bool {
    matches!(
        demand.operation(),
        PathObservationOperation::Lstat | PathObservationOperation::ReadLink
    ) && demand.path().as_path().starts_with(workspace)
        && demand.path().as_path().as_os_str().len() <= MAX_PATH
}

pub(super) struct PreparedCheckoutLeaf {
    pub(super) observations: PathObservationEpoch,
    _rows: ImageDescriptorReservation,
    _body: SourceBufferReservation,
}

pub(super) fn try_checkout_leaf(
    command: &NativeDemandCommand<'_>,
    paths: &NeedPathObservations,
    fresh: &[PathObservationDemand],
) -> Option<PreparedCheckoutLeaf> {
    let census = command.query_path_census.as_deref()?;
    let [leaf] = paths.demands() else {
        return None;
    };
    let scope = command.command_source_scope()?;
    let request = paths.file_read()?;
    let checkout = request.checkout_file_root()?;
    if !command.owns_command_scope
        || fresh != std::slice::from_ref(leaf)
        || request.first_missing() != leaf
        || leaf.namespace() != PathObservationNamespace::Host
        || leaf.operation() != PathObservationOperation::Lstat
        || command.runtime.source_scope().is_some()
        || command.image_request.is_some()
        || checkout != command.runtime.repository_materializer.workspace()
        || checkout != scope.workspace()
    {
        return None;
    }
    let bytes_demand = PathObservationDemand::new(
        PathObservationNamespace::Host,
        leaf.path().clone(),
        PathObservationOperation::FileBytes,
    );
    if command.path_observations.get(&bytes_demand).is_some() {
        return None;
    }
    let demands = [leaf.clone(), bytes_demand];
    let rows = super::input_image_bridge::image_batch_credit(command, &demands).ok()?;
    let (stat, bytes, body) = crate::runtime::path_observation::observe_confined_checkout_file(
        checkout,
        leaf.path(),
        &command.path_observations,
        scope,
        &|| command.check_source_scope().is_ok(),
    )?;
    let [leaf, bytes_demand] = demands;
    let epoch = PathObservationEpoch::new([
        (
            leaf,
            PathObservationResult::Lstat(PathOperationResult::Present(stat)),
        ),
        (
            bytes_demand,
            PathObservationResult::FileBytes(PathOperationResult::Present(bytes)),
        ),
    ])
    .ok()?;
    command.check_source_scope().ok()?;
    census.1.fetch_add(1, Ordering::Relaxed);
    Some(PreparedCheckoutLeaf {
        observations: epoch,
        _rows: rows,
        _body: body,
    })
}

pub(super) fn extend(
    command: &NativeDemandCommand<'_>,
    paths: &NeedPathObservations,
    mut observed: PathObservationEpoch,
) -> Result<PathObservationEpoch, NativeDemandSessionError> {
    let Some(scope) = command.command_source_scope() else {
        return Ok(observed);
    };
    // The driver has already selected this path turn. Extend at most one
    // already-requested route in the exact current generation.
    if paths.demands().len() > MAX_FACTS {
        return Ok(observed);
    }
    let census = command.query_path_census.as_deref();
    let Some(request) = paths
        .file_read()
        .filter(|read| read.checkout_file_root().is_none())
    else {
        if let Some(census) = census {
            census.count(if paths.demands().iter().all(|d| d.namespace() == PathObservationNamespace::Host) {
                QueryPathStat::Host
            } else {
                QueryPathStat::NoMarker
            });
        }
        return Ok(observed);
    };
    if request.terminal_operation().is_none()
        && (paths.demands().len() != 1 || metadata_leaf_is_conclusive(request, &observed))
    {
        if let Some(census) = census {
            census.count(QueryPathStat::MetadataSkip);
        }
        return Ok(observed);
    }
    let Some(root) = file_read_generation_root(
        &command.repository_results,
        scope.workspace(),
        request,
        &observed,
        command.installed_workspace_publication_limit(),
        census,
    ) else {
        return Ok(observed);
    };

    let Some(resources) = scope.command_resources() else {
        return Ok(observed);
    };
    // Continuation scratch is optional. The directory observer prepays its
    // variable name/entry storage separately, before constructing its result.
    let content_bytes = match request.terminal_operation() {
        Some(PathObservationOperation::FileBytes) => MAX_FILE_BYTES as usize,
        _ => 0,
    };
    let Ok(_scratch) =
        resources.reserve_optional(MAX_FACT_BYTES + MAX_RESOLVER_BYTES + content_bytes, 0, 0)
    else {
        return Ok(observed);
    };
    let extra = continue_read(
        request,
        root,
        &command.path_observations,
        &observed,
        |demand| {
            let batch = observe_command_paths(command, vec![demand.clone()])?;
            batch
                .get(demand)
                .cloned()
                .ok_or(NativeDemandSessionError::PathInternalNonProgress)
        },
        || command.check_source_scope(),
    )?;
    let extra =
        PathObservationEpoch::from_shared(extra).map_err(NativeDemandSessionError::PathEpoch)?;
    observed
        .try_union_assign(&extra)
        .map_err(NativeDemandSessionError::PathEpoch)?;
    command.check_source_scope()?;
    if let Some(census) = census {
        let mut terminal = false;
        for (demand, _) in extra.observations() {
            let operation = match demand.operation() {
                PathObservationOperation::Lstat => QueryPathStat::Lstat,
                PathObservationOperation::ReadLink => QueryPathStat::Link,
                PathObservationOperation::DirectoryEntries => QueryPathStat::Directory,
                PathObservationOperation::FileBytes => QueryPathStat::Bytes,
                _ => continue,
            };
            terminal |= matches!(operation, QueryPathStat::Directory | QueryPathStat::Bytes);
            census.count(operation);
        }
        census.count(if terminal {
            QueryPathStat::Terminal
        } else {
            QueryPathStat::NoTerminal
        });
    }
    Ok(observed)
}

fn metadata_leaf_is_conclusive(
    request: &FileReadProgress,
    observed: &PathObservationEpoch,
) -> bool {
    request.first_missing().path() == request.logical_path()
        && matches!(
            observed.get(request.first_missing()).map(Arc::as_ref),
            Some(PathObservationResult::Lstat(result))
                if !matches!(result, PathOperationResult::Present(stat)
                    if stat.kind() == PathNodeKind::Symlink)
        )
}

fn file_read_generation_root<'a>(
    repositories: &'a RepositoryMaterializationResultEpoch,
    workspace: &NormalizedAbsolutePath,
    request: &FileReadProgress,
    observed: &PathObservationEpoch,
    installed_limit: Option<NonZeroUsize>,
    census: Option<&QueryPathCensus>,
) -> Option<&'a Path> {
    let PathObservationNamespace::Materialization(instance) = request.namespace() else {
        return None;
    };
    let anchor = request.anchor();
    // A staged writer already bounds its published General generations. The
    // legacy unanchored route keeps its independent ordinary scan bound.
    let max_entries = if anchor.is_some() {
        installed_limit.map_or(ORDINARY_PUBLICATION_LIMIT, NonZeroUsize::get)
    } else {
        ORDINARY_PUBLICATION_LIMIT
    };
    let current = repositories.borrowed_instance_for_namespace(workspace, instance, max_entries);
    if matches!(current, Err(RepositoryMaterializationInstanceLookupError::TooManyEntries))
        && let Some(census) = census
    {
        census.count(QueryPathStat::EpochLimit);
    }
    let current = current.ok()??;
    let root = current.generation_root();
    let eligible = match (anchor, &current.request().kind) {
        (Some(anchor), RepositoryMaterializationKind::GeneralWorkspace(_)) => {
            root == anchor.root().as_path()
        }
        (Some(anchor), RepositoryMaterializationKind::Immutable)
            if current.path_policy() == RepositoryMaterializationPathPolicy::GenerationRoot
                && anchor.source_anchors().is_empty() =>
        {
            root == anchor.root().as_path()
        }
        (None, RepositoryMaterializationKind::Immutable) => true,
        _ => {
            if let Some(census) = census {
                census.count(QueryPathStat::Kind);
            }
            false
        }
    };
    (eligible
        && request.logical_path().as_path().starts_with(root)
        && request.first_missing().path().as_path().starts_with(root)
        && observed.get(request.first_missing()).is_some())
    .then_some(root)
}

fn continue_read(
    request: &FileReadProgress,
    root: &Path,
    prior: &PathObservationEpoch,
    observed: &PathObservationEpoch,
    mut observe: impl FnMut(
        &PathObservationDemand,
    ) -> Result<Arc<PathObservationResult>, NativeDemandSessionError>,
    check_scope: impl Fn() -> Result<(), NativeDemandSessionError>,
) -> Result<Vec<Fact>, NativeDemandSessionError> {
    let mut extra: Vec<Fact> = Vec::new();
    extra
        .try_reserve_exact(MAX_FACTS)
        .map_err(|_| NativeDemandSessionError::SourceService(SourceServiceError::Allocation))?;
    let reached_missing = Cell::new(false);
    let mut supply = |demand: &PathObservationDemand| {
        if demand == request.first_missing() {
            reached_missing.set(true);
        }
        if let Some(known) = observed.get(demand).or_else(|| prior.get(demand)) {
            return Ok(known.as_ref().clone());
        }
        if let Some((_, known)) = extra.iter().find(|(key, _)| key == demand) {
            return Ok(known.as_ref().clone());
        }
        // Replay must reach the exact live frontier before it can issue any
        // further observations. A local bound yields the facts earned so far.
        if !reached_missing.get()
            || extra.len() == MAX_FACTS
            || demand.path().as_path().as_os_str().len() > MAX_PATH
            || demand.namespace() != request.namespace()
            || !demand.path().as_path().starts_with(root)
            || (request.terminal_operation().is_none()
                && !matches!(
                    demand.operation(),
                    PathObservationOperation::Lstat | PathObservationOperation::ReadLink
                ))
        {
            return Err(RouteStop::Boundary);
        }
        let fact = observe(demand).map_err(RouteStop::Refused)?;
        let result = fact.as_ref().clone();
        extra.push((demand.clone(), fact));
        Ok(result)
    };

    let route = request.resolve_with_work(
        &mut supply,
        |bytes| {
            check_scope().map_err(RouteStop::Refused)?;
            if bytes > MAX_RESOLVER_BYTES {
                return Err(RouteStop::Boundary);
            }
            Ok(())
        },
        || {
            RouteStop::Refused(NativeDemandSessionError::SourceService(
                SourceServiceError::Allocation,
            ))
        },
    );
    match route {
        Ok(Some(resolved)) if reached_missing.get() => {
            let Some(operation) = request.terminal_operation() else {
                return Ok(extra);
            };
            let admitted = match (&operation, resolved.state()) {
                (PathObservationOperation::FileBytes, ResolvedPathState::Present(stat)) => {
                    stat.kind() == PathNodeKind::RegularFile
                        && (0..=MAX_FILE_BYTES).contains(&stat.size())
                }
                (PathObservationOperation::DirectoryEntries, ResolvedPathState::Present(stat)) => {
                    stat.kind() == PathNodeKind::Directory
                }
                _ => false,
            };
            if admitted {
                let demand = PathObservationDemand::new(
                    resolved.content_origin().namespace(),
                    resolved.real_path().clone(),
                    operation,
                );
                if let Err(RouteStop::Refused(error)) = supply(&demand) {
                    return Err(error);
                }
            }
        }
        Err(RouteStop::Refused(error)) => return Err(error),
        _ => {}
    }
    Ok(extra)
}

#[cfg(test)]
#[path = "anchored_file_reads_tests.rs"]
mod tests;
