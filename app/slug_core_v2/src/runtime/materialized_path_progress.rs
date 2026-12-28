//! Continue an admitted materialized route within one path observation round.

use std::cell::Cell;
use std::path::Path;
use std::sync::Arc;

use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_workspace_v2::PathNodeKind;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;
use slug_workspace_v2::PathResolutionProgress;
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
    // Mixed frontiers retain their existing progress barrier. Extend only
    // the route that led the current observation frontier.
    let Some(paths) = needs
        .only_path_observations()
        .filter(|paths| paths.demands().len() <= MAX_FACTS)
    else {
        return Ok(observed);
    };
    let Some(request) = paths.resolution_progress() else {
        return Ok(observed);
    };
    #[cfg(test)]
    census::hint(request);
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
    let Some(first) = observed.get(request.first_missing()) else {
        return Ok(observed);
    };
    if !eligible
        || !request.logical_path().as_path().starts_with(root)
        || !request.first_missing().path().as_path().starts_with(root)
    {
        return Ok(observed);
    }
    if !request.read_file_bytes()
        && request.first_missing().path() == request.logical_path()
        && matches!(first.as_ref(), PathObservationResult::Lstat(result) if
            !matches!(result, PathOperationResult::Present(lstat) if lstat.kind() == PathNodeKind::Symlink))
    {
        return Ok(observed);
    }

    let Some(resources) = scope.command_resources() else {
        return Ok(observed);
    };
    // Continuation scratch is optional. Avoid evicting an admitted archive or
    // poisoning a valid one-round observation just to reserve work space.
    let content = if request.read_file_bytes() {
        MAX_FILE_BYTES as usize
    } else {
        0
    };
    let Ok(_scratch) =
        resources.reserve_optional(MAX_FACT_BYTES + MAX_RESOLVER_BYTES + content, 0, 0)
    else {
        return Ok(observed);
    };
    let extra = continue_resolution(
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
    census::resumed(request, extra.len());
    let extra =
        PathObservationEpoch::from_shared(extra).map_err(NativeDemandSessionError::PathEpoch)?;
    observed
        .try_union_assign(&extra)
        .map_err(NativeDemandSessionError::PathEpoch)?;
    command.check_source_scope()?;
    Ok(observed)
}

fn continue_resolution(
    request: &PathResolutionProgress,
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
        Ok(Some(resolved)) if reached_missing.get() && request.read_file_bytes() => {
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
mod census {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    static ROOTS: [[AtomicU64; 2]; 9] = [const { [const { AtomicU64::new(0) }; 2] }; 9];
    static EXTENSIONS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
    static FILES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

    pub(in crate::runtime) fn need(needs: &SourcePreparationNeeds, nanoseconds: u64) {
        let row = if let Some(paths) = needs.only_path_observations() {
            if let [demand] = paths.demands() {
                match (demand.namespace(), demand.operation()) {
                    (PathObservationNamespace::Materialization(_), PathObservationOperation::Lstat) => 0,
                    (PathObservationNamespace::Materialization(_), _) => 1,
                    _ => 2,
                }
            } else {
                3
            }
        } else if !needs.repository_materializations().is_empty() {
            4
        } else if !needs.workspace_operations().is_empty() {
            5
        } else if !needs.workspace_reservations().is_empty() {
            6
        } else if needs.path_observations().is_some() {
            7
        } else {
            8
        };
        ROOTS[row][0].fetch_add(1, Relaxed);
        ROOTS[row][1].fetch_add(nanoseconds, Relaxed);
    }

    pub(super) fn hint(request: &PathResolutionProgress) {
        EXTENSIONS[usize::from(request.read_file_bytes()) * 3].fetch_add(1, Relaxed);
    }

    pub(super) fn resumed(request: &PathResolutionProgress, count: usize) {
        if count == 0 {
            return;
        }
        let i = usize::from(request.read_file_bytes()) * 3;
        EXTENSIONS[i + 1].fetch_add(1, Relaxed);
        EXTENSIONS[i + 2].fetch_add(count as u64, Relaxed);
    }

    pub(in crate::runtime) fn workspace_file(body_bytes: usize, offered: usize, accepted: usize) {
        FILES[0].fetch_add(1, Relaxed);
        FILES[1].fetch_add(u64::from(body_bytes > 65536), Relaxed);
        FILES[2].fetch_add(offered as u64, Relaxed);
        FILES[3].fetch_add(accepted as u64, Relaxed);
    }

    pub(in crate::runtime) fn snapshot() -> ([[u64; 2]; 9], [u64; 6], [u64; 4]) {
        (ROOTS.each_ref().map(|row| row.each_ref().map(|v| v.load(Relaxed))),
         EXTENSIONS.each_ref().map(|v| v.load(Relaxed)),
         FILES.each_ref().map(|v| v.load(Relaxed)))
    }
}

#[cfg(test)]
pub(in crate::runtime) use census::{need, snapshot, workspace_file};

#[cfg(test)]
#[path = "materialized_path_progress_tests.rs"]
mod tests;
