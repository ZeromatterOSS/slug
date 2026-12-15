use std::cell::Cell;

use super::*;

const WARM_SHORTAGE: usize = 926;

type Sample = [usize; 3];

#[derive(Clone, Copy)]
pub(in crate::runtime::repository_physical_root) enum Checkpoint {
    Retained,
    CompletionScratch { prior_room: usize },
}

#[derive(Clone, Copy)]
struct Pressure {
    checkpoint: Checkpoint,
    retired: usize,
    sample: Option<Sample>,
}

thread_local! {
    static PRESSURE: Cell<Option<Pressure>> = const { Cell::new(None) };
}

pub(in crate::runtime::repository_physical_root) fn run<T>(
    checkpoint: Checkpoint,
    body: impl FnOnce() -> T,
) -> (T, Option<Sample>) {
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
                retired: 0,
                sample: None
            }))
            .is_none()
    );
    let _reset = Reset;
    let result = body();
    (result, PRESSURE.take().unwrap().sample)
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
    ))
}

pub(super) fn capture_retired(bytes: usize) {
    if let Some(mut pressure) = PRESSURE.get()
        && matches!(pressure.checkpoint, Checkpoint::CompletionScratch { .. })
    {
        assert_eq!(pressure.retired, 0);
        pressure.retired = bytes;
        PRESSURE.set(Some(pressure));
    }
}

pub(super) fn before_scratch(
    resources: &Arc<RepositoryRootResources>,
    requested: usize,
) -> Option<resources::ResourceCredit> {
    let pressure = PRESSURE.get()?;
    let Checkpoint::CompletionScratch { prior_room } = pressure.checkpoint else {
        return None;
    };
    Some(fill(
        resources,
        requested,
        prior_room + pressure.retired,
        pressure,
    ))
}

fn fill(
    resources: &Arc<RepositoryRootResources>,
    requested: usize,
    room: usize,
    mut pressure: Pressure,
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
    assert!(pressure.sample.replace([used, requested, limit]).is_none());
    PRESSURE.set(Some(pressure));
    assert_eq!(resources.snapshot().retained_bytes, used);
    fill
}
