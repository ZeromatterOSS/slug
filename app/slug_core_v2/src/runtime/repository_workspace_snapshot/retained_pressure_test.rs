use std::cell::Cell;

use super::*;

const WARM_SHORTAGE: usize = 926;

type Sample = [usize; 3];

thread_local! {
    // None while idle, Some(None) before the first checkpoint.
    static SAMPLE: Cell<Option<Option<Sample>>> = const { Cell::new(None) };
}

pub(in crate::runtime::repository_physical_root) fn run<T>(
    body: impl FnOnce() -> T,
) -> (T, Option<Sample>) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            SAMPLE.set(None);
        }
    }

    assert!(SAMPLE.replace(Some(None)).is_none());
    let _reset = Reset;
    let result = body();
    (result, SAMPLE.take().unwrap())
}

pub(super) fn before_retained(
    resources: &Arc<RepositoryRootResources>,
    requested: usize,
) -> Option<resources::ResourceCredit> {
    if SAMPLE.get().is_none() {
        return None;
    }
    let limit = resources.retained_descriptor_budget().limit_bytes();
    let room = requested.checked_sub(WARM_SHORTAGE).unwrap();
    let used = limit - room;
    let fill = resources
        .reserve(
            used.checked_sub(resources.snapshot().retained_bytes)
                .unwrap(),
            0,
            0,
        )
        .unwrap();
    assert_eq!(
        SAMPLE.replace(Some(Some([used, requested, limit]))),
        Some(None)
    );
    assert_eq!(resources.snapshot().retained_bytes, used);
    Some(fill)
}
