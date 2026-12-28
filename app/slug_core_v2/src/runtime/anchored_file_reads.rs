//! Continue an admitted file-source route within one path observation round.

use std::cell::Cell;
use std::path::Path;
use std::sync::Arc;

use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_workspace_v2::FileReadProgress;
use slug_workspace_v2::PathNodeKind;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::ResolvedPathState;

use super::NativeDemandCommand;
use super::NativeDemandSessionError;
use super::input_image_bridge::observe_command_paths;
use super::source_service::SourceServiceError;

const MAX_FACTS: usize = 32;
const MAX_PATH: usize = 4096;
const MAX_RESOLVER_BYTES: usize = 256 * 1024;
const MAX_FILE_BYTES: i64 = 256 * 1024;
// Prepay candidate path/name owners, exact result rows and epoch construction.
const MAX_FACT_BYTES: usize = MAX_FACTS * (4 * MAX_PATH + 1024);

type Fact = (PathObservationDemand, Arc<PathObservationResult>);

enum RouteStop {
    Boundary,
    Refused(NativeDemandSessionError),
}

pub(super) fn extend(
    command: &NativeDemandCommand<'_>,
    needs: &SourcePreparationNeeds,
    mut observed: PathObservationEpoch,
) -> Result<PathObservationEpoch, NativeDemandSessionError> {
    let Some(scope) = command.command_source_scope() else {
        return Ok(observed);
    };
    // Mixed frontiers retain their existing progress barrier. Only one
    // already-requested file route may be extended in this round.
    let Some(paths) = needs
        .only_path_observations()
        .filter(|paths| paths.demands().len() <= MAX_FACTS)
    else {
        return Ok(observed);
    };
    let Some(request) = paths.file_read() else {
        return Ok(observed);
    };
    let PathObservationNamespace::Materialization(instance) = request.namespace() else {
        return Ok(observed);
    };
    let Ok(Some(current)) = command.repository_results.borrowed_instance_for_namespace(
        scope.workspace(),
        instance,
        128,
    ) else {
        return Ok(observed);
    };
    let root = current.generation_root();
    let eligible = match (request.anchor(), &current.request().kind) {
        (Some(anchor), RepositoryMaterializationKind::GeneralWorkspace(_)) => {
            root == anchor.root().as_path()
        }
        (None, RepositoryMaterializationKind::Immutable) => true,
        _ => false,
    };
    if !eligible
        || !request.logical_path().as_path().starts_with(root)
        || !request.first_missing().path().as_path().starts_with(root)
        || observed.get(request.first_missing()).is_none()
    {
        return Ok(observed);
    }

    let Some(resources) = scope.command_resources() else {
        return Ok(observed);
    };
    // Continuation scratch is optional. Avoid evicting an admitted archive or
    // poisoning a valid one-round observation just to reserve work space.
    let Ok(_scratch) = resources.reserve_optional(
        MAX_FACT_BYTES + MAX_RESOLVER_BYTES + MAX_FILE_BYTES as usize,
        0,
        0,
    ) else {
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
    #[cfg(test)]
    if request.anchor().is_none() && !extra.is_empty() {
        use std::sync::atomic::Ordering::Relaxed;
        MATERIALIZED_ROUTES.fetch_add(1, Relaxed);
        MATERIALIZED_FACTS.fetch_add(extra.len(), Relaxed);
        let files = extra.iter().filter(|(demand, _)| demand.operation() == PathObservationOperation::FileBytes).count();
        MATERIALIZED_FILES.fetch_add(files, Relaxed);
        super::repository_workspace_driver::record_pinned_frontier(
            "materialized_file_continued", current.request().id.canonical_repo.as_str(), scope, extra.len(),
        );
    }
    let extra =
        PathObservationEpoch::from_shared(extra).map_err(NativeDemandSessionError::PathEpoch)?;
    observed
        .try_union_assign(&extra)
        .map_err(NativeDemandSessionError::PathEpoch)?;
    command.check_source_scope()?;
    Ok(observed)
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
            if matches!(resolved.state(), ResolvedPathState::Present(stat)
                if stat.kind() == PathNodeKind::RegularFile
                    && (0..=MAX_FILE_BYTES).contains(&stat.size()))
            {
                let demand = PathObservationDemand::new(
                    resolved.content_origin().namespace(),
                    resolved.real_path().clone(),
                    PathObservationOperation::FileBytes,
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

#[cfg(test)]
static MATERIALIZED_ROUTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static MATERIALIZED_FACTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static MATERIALIZED_FILES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
pub(super) fn materialized_read_counts() -> [usize; 3] {
    use std::sync::atomic::Ordering::Relaxed;
    [MATERIALIZED_ROUTES.load(Relaxed), MATERIALIZED_FACTS.load(Relaxed), MATERIALIZED_FILES.load(Relaxed)]
}
