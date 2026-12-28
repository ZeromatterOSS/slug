//! Bounded attribution of retries that keep a staged writer live.
use serde_json::Value;
use serde_json::json;

pub(crate) enum WriterRetry<'a> {
    BelowTarget,
    Quiescent {
        fresh_path_only: bool,
        reservations: bool,
    },
    PendingReservations,
    ReadyBoundRoot,
    Waiting {
        lease: u64,
        instance: u64,
        repository: &'a str,
        records: usize,
        reservations: bool,
        other_operations: bool,
        fresh_paths: bool,
        fresh_bound_paths: bool,
        fresh_environment: bool,
    },
}

#[derive(Clone, Copy)]
struct Wait {
    key: (u64, u64, usize),
    retries: u32,
    reservations: u32,
    other_operations: u32,
    fresh_paths: u32,
    fresh_bound_paths: u32,
    fresh_environment: u32,
}

#[derive(Default)]
pub(super) struct WriterWait {
    quiescent_paths: u32,
    quiescent_reservations: u32,
    quiescent_other: u32,
    pending: u32,
    ready: u32,
    waiting: u32,
    current: Option<Wait>,
    longest: Option<(Wait, [u8; 96])>,
}

impl WriterWait {
    pub(super) fn observe(&mut self, retry: WriterRetry<'_>) {
        let WriterRetry::Waiting {
            lease,
            instance,
            repository,
            records,
            reservations,
            other_operations,
            fresh_paths,
            fresh_bound_paths,
            fresh_environment,
        } = retry
        else {
            self.current = None;
            match retry {
                WriterRetry::Quiescent {
                    fresh_path_only,
                    reservations,
                } => {
                    let count = if fresh_path_only {
                        &mut self.quiescent_paths
                    } else if reservations {
                        &mut self.quiescent_reservations
                    } else {
                        &mut self.quiescent_other
                    };
                    *count = count.saturating_add(1);
                }
                WriterRetry::PendingReservations => self.pending = self.pending.saturating_add(1),
                WriterRetry::ReadyBoundRoot => self.ready = self.ready.saturating_add(1),
                _ => {}
            }
            return;
        };

        self.waiting = self.waiting.saturating_add(1);
        let key = (lease, instance, records);
        let mut wait = self.current.filter(|wait| wait.key == key).unwrap_or(Wait {
            key,
            retries: 0,
            reservations: 0,
            other_operations: 0,
            fresh_paths: 0,
            fresh_bound_paths: 0,
            fresh_environment: 0,
        });
        wait.retries = wait.retries.saturating_add(1);
        wait.reservations = wait.reservations.saturating_add(u32::from(reservations));
        wait.other_operations = wait
            .other_operations
            .saturating_add(u32::from(other_operations));
        wait.fresh_paths = wait.fresh_paths.saturating_add(u32::from(fresh_paths));
        wait.fresh_bound_paths = wait
            .fresh_bound_paths
            .saturating_add(u32::from(fresh_bound_paths));
        wait.fresh_environment = wait
            .fresh_environment
            .saturating_add(u32::from(fresh_environment));
        self.current = Some(wait);
        if self
            .longest
            .is_none_or(|(prior, _)| wait.retries > prior.retries)
        {
            let mut name = [0; 96];
            if let Some(destination) = name.get_mut(..repository.len()) {
                destination.copy_from_slice(repository.as_bytes());
            }
            self.longest = Some((wait, name));
        }
    }

    pub(super) fn report(&self) -> Value {
        json!({
            "quiescent_fresh_path_only": self.quiescent_paths,
            "quiescent_with_reservations": self.quiescent_reservations,
            "quiescent_other": self.quiescent_other,
            "pending_only_retries": self.pending,
            "ready_bound_retries": self.ready,
            "waiting_bound_retries": self.waiting,
            "longest_bound_wait": self.longest.as_ref().map(|(wait, name)| {
                let repository = std::str::from_utf8(name).unwrap().trim_end_matches('\0');
                json!({
                    "repository": (!repository.is_empty()).then_some(repository),
                    "completed_records": wait.key.2,
                    "retries": wait.retries,
                    "with_reservations": wait.reservations,
                    "with_other_operations": wait.other_operations,
                    "with_fresh_paths": wait.fresh_paths,
                    "with_fresh_bound_paths": wait.fresh_bound_paths,
                    "with_fresh_environment": wait.fresh_environment,
                })
            }),
        })
    }
}

#[test]
fn writer_wait_distinguishes_retries_from_a_changed_transcript_or_scope() {
    let mut waits = WriterWait::default();
    let sample = |lease, records, reservations, fresh_bound_paths| WriterRetry::Waiting {
        lease,
        instance: 3,
        repository: "first",
        records,
        reservations,
        other_operations: false,
        fresh_paths: true,
        fresh_bound_paths,
        fresh_environment: false,
    };
    waits.observe(sample(1, 1, true, false));
    waits.observe(sample(1, 1, true, true));
    waits.observe(sample(1, 2, false, true));
    waits.observe(sample(2, 2, false, true));
    waits.observe(WriterRetry::ReadyBoundRoot);
    waits.observe(sample(2, 2, false, true));
    let report = waits.report();
    assert_eq!(report["waiting_bound_retries"], 5);
    assert_eq!(report["longest_bound_wait"]["retries"], 2);
    assert_eq!(report["longest_bound_wait"]["with_reservations"], 2);
    assert_eq!(report["longest_bound_wait"]["with_fresh_paths"], 2);
    assert_eq!(report["longest_bound_wait"]["with_fresh_bound_paths"], 1);
}
