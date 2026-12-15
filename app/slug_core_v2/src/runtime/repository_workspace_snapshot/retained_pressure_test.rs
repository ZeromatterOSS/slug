use std::cell::Cell;

use super::*;

const WARM_SHORTAGE: usize = 926;

type Sample = [usize; 3];

#[derive(Clone, Copy)]
pub(in crate::runtime::repository_physical_root) enum Checkpoint {
    Retained,
    CompletionScratch { prior_room: usize },
    ProjectedArchive,
}

#[derive(Clone, Copy, Default)]
pub(in crate::runtime::repository_physical_root) struct Samples {
    pub scratch: Option<Sample>,
    pub retained: Option<Sample>,
    pub request_retired: usize,
}

#[derive(Clone, Copy)]
struct Pressure {
    checkpoint: Checkpoint,
    capture_retired: usize,
    samples: Samples,
}

thread_local! {
    static PRESSURE: Cell<Option<Pressure>> = const { Cell::new(None) };
}

pub(in crate::runtime::repository_physical_root) fn run<T>(
    checkpoint: Checkpoint,
    body: impl FnOnce() -> T,
) -> (T, Samples) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            PRESSURE.set(None);
        }
    }

    assert!(
        PRESSURE
            .replace(Some(Pressure {
                checkpoint,
                capture_retired: 0,
                samples: Samples::default(),
            }))
            .is_none()
    );
    let _reset = Reset;
    let result = body();
    (result, PRESSURE.take().unwrap().samples)
}

pub(super) fn before_retained(
    resources: &Arc<RepositoryRootResources>,
    requested: usize,
) -> Option<resources::ResourceCredit> {
    let pressure = PRESSURE.get()?;
    if !matches!(pressure.checkpoint, Checkpoint::Retained) {
        return None;
    }
    Some(fill(
        resources,
        requested,
        requested.checked_sub(WARM_SHORTAGE).unwrap(),
        pressure,
        |samples| &mut samples.retained,
    ))
}

pub(super) fn capture_retired(bytes: usize) {
    if let Some(mut pressure) = PRESSURE.get()
        && !matches!(pressure.checkpoint, Checkpoint::Retained)
    {
        assert_eq!(pressure.capture_retired, 0);
        pressure.capture_retired = bytes;
        PRESSURE.set(Some(pressure));
    }
}

pub(in crate::runtime::repository_physical_root) fn projected_request_retired(bytes: usize) {
    if let Some(mut pressure) = PRESSURE.get()
        && matches!(pressure.checkpoint, Checkpoint::ProjectedArchive)
    {
        assert_eq!(pressure.samples.request_retired, 0);
        pressure.samples.request_retired = bytes;
        PRESSURE.set(Some(pressure));
    }
}

pub(super) fn before_scratch(
    resources: &Arc<RepositoryRootResources>,
    requested: usize,
) -> Option<resources::ResourceCredit> {
    let pressure = PRESSURE.get()?;
    let prior_room = match pressure.checkpoint {
        Checkpoint::CompletionScratch { prior_room } => prior_room,
        Checkpoint::ProjectedArchive => 813,
        Checkpoint::Retained => return None,
    };
    Some(fill(
        resources,
        requested,
        prior_room + pressure.capture_retired,
        pressure,
        |samples| &mut samples.scratch,
    ))
}

pub(super) fn before_projected_retained(
    resources: &Arc<RepositoryRootResources>,
    requested: usize,
) -> Option<resources::ResourceCredit> {
    let pressure = PRESSURE.get()?;
    if !matches!(pressure.checkpoint, Checkpoint::ProjectedArchive) {
        return None;
    }
    assert!(pressure.samples.scratch.is_some());
    let prior_room = requested.checked_sub(178).unwrap();
    Some(fill(
        resources,
        requested,
        prior_room + pressure.samples.request_retired,
        pressure,
        |samples| &mut samples.retained,
    ))
}

fn fill(
    resources: &Arc<RepositoryRootResources>,
    requested: usize,
    room: usize,
    mut pressure: Pressure,
    sample: impl FnOnce(&mut Samples) -> &mut Option<Sample>,
) -> resources::ResourceCredit {
    let limit = resources.retained_descriptor_budget().limit_bytes();
    let used = limit - room;
    let fill = resources
        .reserve(
            used.checked_sub(resources.snapshot().retained_bytes)
                .unwrap(),
            0,
            0,
        )
        .unwrap();
    assert!(
        sample(&mut pressure.samples)
            .replace([used, requested, limit])
            .is_none()
    );
    PRESSURE.set(Some(pressure));
    assert_eq!(resources.snapshot().retained_bytes, used);
    fill
}
