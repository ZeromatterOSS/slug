//! Fixed retained-bank samples for an installed Bootstrap graph XZ refusal.

use std::fmt;

use slug_workspace_v2::ImageDescriptorReservation;

use super::PhysicalRootError;
use super::RepositoryRootResources;
use super::XzArchiveRetainedError;

#[derive(Clone, Copy)]
pub(in crate::runtime) struct XzArchiveRetainedOpening {
    before_scope: usize,
    prior_path_bytes: usize,
    accepted_roots: usize,
    accepted_table_bytes: usize,
}

impl XzArchiveRetainedOpening {
    pub(in crate::runtime) fn capture(
        bank: &RepositoryRootResources,
        prior_paths: Option<&ImageDescriptorReservation>,
        accepted_roots: usize,
        accepted_table_bytes: usize,
    ) -> Option<Self> {
        let budget = bank.retained_descriptor_budget();
        let prior_path_bytes = match prior_paths {
            Some(paths) if paths.same_budget(budget) => paths.charged_bytes(),
            Some(_) => return None,
            None => 0,
        };
        Some(Self {
            before_scope: budget.used_bytes(),
            prior_path_bytes,
            accepted_roots,
            accepted_table_bytes,
        })
    }
}

pub(super) struct XzArchiveRetainedPhases {
    before_capture: Option<usize>,
    before_extract: usize,
    command: Option<(XzArchiveRetainedOpening, Option<usize>)>,
}

impl XzArchiveRetainedPhases {
    pub(super) fn new(before_extract: usize) -> Self {
        Self {
            before_capture: None,
            before_extract,
            command: None,
        }
    }

    pub(super) fn write(&self, f: &mut fmt::Formatter<'_>, allocator_used: u64) -> fmt::Result {
        let extract_net = i128::from(allocator_used) - self.before_extract as i128;
        write!(
            f,
            " retained_bank[before_extract={} extract_net={extract_net}",
            self.before_extract,
        )?;
        if let Some(before_capture) = self.before_capture {
            let capture_net = self.before_extract as i128 - before_capture as i128;
            write!(
                f,
                " before_capture={before_capture} capture_net={capture_net}"
            )?;
        }
        if let Some((opening, restored)) = self.command {
            write!(
                f,
                " before_scope={} prior_path_bytes={} accepted_roots={} accepted_table_bytes={}",
                opening.before_scope,
                opening.prior_path_bytes,
                opening.accepted_roots,
                opening.accepted_table_bytes,
            )?;
            if let Some(before_capture) = self.before_capture {
                let command_net = before_capture as i128 - opening.before_scope as i128;
                write!(f, " command_net={command_net}")?;
            }
            if let Some(restored) = restored {
                let restored_net = restored as i128 - opening.before_scope as i128;
                write!(f, " restored_idle={restored} restored_net={restored_net}")?;
            }
        }
        f.write_str("]")
    }
}

impl PhysicalRootError {
    pub(super) fn with_xz_archive_before_capture(mut self, before_capture: Option<usize>) -> Self {
        if let Self::XzArchiveRetained(error) = &mut self
            && let Some(phases) = &mut error.bank_phases
        {
            phases.before_capture = before_capture;
        }
        self
    }
}

impl XzArchiveRetainedError {
    pub(in crate::runtime) fn record_bank_opening(
        &mut self,
        opening: XzArchiveRetainedOpening,
        restored: Option<usize>,
    ) {
        if let Some(phases) = &mut self.bank_phases {
            phases.command = Some((opening, restored));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;

    #[test]
    fn installed_xz_retained_bank_reports_live_holders_and_signed_net() {
        let bank = || {
            RepositoryRootResources::new(RepositoryRootResourceLimits::new(1024, 4, 1).unwrap())
                .unwrap()
        };
        let own = bank();
        let foreign = bank();
        let baseline = own.retained_descriptor_budget().used_bytes();
        let path_credit = own
            .retained_descriptor_budget()
            .try_reserve_reported(80)
            .unwrap();
        let actor_table = own.reserve(16, 0, 0).unwrap();
        let table_bytes = actor_table.retained_bytes_in(&own).unwrap();
        assert_eq!(actor_table.retained_bytes_in(&foreign), None);
        assert!(
            XzArchiveRetainedOpening::capture(&foreign, Some(&path_credit), 1, table_bytes)
                .is_none()
        );
        let opening =
            XzArchiveRetainedOpening::capture(&own, Some(&path_credit), 1, table_bytes).unwrap();
        let staging = own.reserve(32, 0, 0).unwrap();
        let before_capture = own.retained_descriptor_budget().used_bytes();
        drop(staging);
        let before_extract = own.retained_descriptor_budget().used_bytes();
        let decoder = own.reserve(16, 0, 0).unwrap();
        let request = 1025 - (baseline + 112);
        let Err(PhysicalRootError::ResourceLimit {
            used,
            requested,
            limit,
            ..
        }) = own.reserve(request, 0, 0)
        else {
            panic!("expected an exact one-byte retained refusal");
        };
        assert_eq!(
            (used, requested, limit),
            ((baseline + 112) as u64, request as u64, 1024)
        );
        drop(decoder);

        struct DebugPhases(XzArchiveRetainedPhases, u64);
        impl fmt::Debug for DebugPhases {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.write(f, self.1)
            }
        }
        assert_eq!(
            format!("{:?}", DebugPhases(XzArchiveRetainedPhases::new(0), used)),
            format!(" retained_bank[before_extract=0 extract_net={used}]"),
        );
        let mut phases = XzArchiveRetainedPhases::new(before_extract);
        phases.before_capture = Some(before_capture);
        phases.command = Some((opening, Some(before_extract)));
        assert_eq!(
            format!("{:?}", DebugPhases(phases, used)),
            format!(
                concat!(
                    " retained_bank[before_extract={} extract_net=16 before_capture={} capture_net=-32",
                    " before_scope={} prior_path_bytes=80 accepted_roots=1 accepted_table_bytes=16",
                    " command_net=32 restored_idle={} restored_net=0]",
                ),
                before_extract, before_capture, before_extract, before_extract,
            ),
        );
    }
}
