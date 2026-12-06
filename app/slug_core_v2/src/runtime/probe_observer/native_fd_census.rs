//! Test-only attribution of the live debits in a native descriptor bank.
use std::cmp::Reverse;
use std::panic::Location;

use serde_json::Value;
use serde_json::json;

const TRACKED_SITES: usize = 64;
const REPORTED_SITES: usize = 12;

#[derive(Clone, Copy, Debug)]
struct Site {
    caller: &'static Location<'static>,
    slots: usize,
}

#[derive(Debug)]
pub(crate) struct NativeFdSites {
    sites: [Option<Site>; TRACKED_SITES],
    overflow_slots: usize,
}

impl Default for NativeFdSites {
    fn default() -> Self {
        Self {
            sites: [None; TRACKED_SITES],
            overflow_slots: 0,
        }
    }
}

impl NativeFdSites {
    pub(crate) fn reserve(&mut self, caller: &'static Location<'static>, slots: usize) -> u8 {
        if let Some(index) = self
            .sites
            .iter()
            .position(|site| site.is_some_and(|site| site.caller == caller))
        {
            self.sites[index].as_mut().unwrap().slots += slots;
            return index as u8;
        }
        if let Some(index) = self.sites.iter().position(Option::is_none) {
            self.sites[index] = Some(Site { caller, slots });
            return index as u8;
        }
        self.overflow_slots += slots;
        TRACKED_SITES as u8
    }

    pub(crate) fn release(&mut self, index: u8, slots: usize) {
        let index = usize::from(index);
        if index == TRACKED_SITES {
            self.overflow_slots -= slots;
            return;
        }
        let site = self.sites[index].as_mut().unwrap();
        site.slots -= slots;
        if site.slots == 0 {
            self.sites[index] = None;
        }
    }

    pub(crate) fn refusal(
        &self,
        live: usize,
        requested: usize,
        limit: usize,
        caller: &'static Location<'static>,
    ) -> NativeFdRefusal {
        let mut sites = self.sites;
        sites.sort_unstable_by_key(|site| Reverse(site.map_or(0, |site| site.slots)));
        let other_slots = self.overflow_slots
            + sites[REPORTED_SITES..]
                .iter()
                .flatten()
                .map(|site| site.slots)
                .sum::<usize>();
        let reported = std::array::from_fn(|index| sites[index]);
        debug_assert_eq!(
            live,
            other_slots
                + reported
                    .iter()
                    .flatten()
                    .map(|site| site.slots)
                    .sum::<usize>()
        );
        NativeFdRefusal {
            live,
            requested,
            limit,
            caller,
            sites: reported,
            other_slots,
        }
    }
}

pub(crate) struct NativeFdRefusal {
    live: usize,
    requested: usize,
    limit: usize,
    caller: &'static Location<'static>,
    sites: [Option<Site>; REPORTED_SITES],
    other_slots: usize,
}

impl NativeFdRefusal {
    pub(super) fn report(&self) -> Value {
        let rows: Vec<_> = self
            .sites
            .iter()
            .flatten()
            .map(|site| (file(site.caller), site.caller.line(), site.slots))
            .collect();
        json!({
            "live": self.live,
            "requested": self.requested,
            "limit": self.limit,
            "file": file(self.caller),
            "line": self.caller.line(),
            "owners": {
                "columns": ["file", "line", "slots"],
                "rows": rows,
                "other_slots": self.other_slots,
            },
        })
    }

    pub(super) fn maximum_report_fixture() -> Self {
        let caller = Location::caller();
        Self {
            live: usize::MAX,
            requested: usize::MAX,
            limit: usize::MAX,
            caller,
            sites: [Some(Site {
                caller,
                slots: usize::MAX,
            }); REPORTED_SITES],
            other_slots: usize::MAX,
        }
    }
}

fn file(caller: &'static Location<'static>) -> &'static str {
    let file = caller.file().rsplit(['/', '\\']).next().unwrap_or_default();
    file.get(file.len().saturating_sub(32)..)
        .unwrap_or_default()
}
