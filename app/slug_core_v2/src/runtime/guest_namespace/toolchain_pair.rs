//! One dispatch of the authenticated Rust and C++ reservations. Keep the
//! original writer identities through the next configured-root attempt.
use slug_bzlmod_v2::RepositoryWorkspaceEpoch;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
use slug_bzlmod_v2::RepositoryWorkspaceReservation;
use slug_bzlmod_v2::RepositoryWorkspaceState;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;

use super::*;

struct Pin {
    slot: Arc<RepositoryWorkspaceReservation>,
    initial: Arc<RepositoryWorkspaceState>,
}

impl Pin {
    fn new(tx: &RepositoryWorkspaceTranscript) -> Self {
        Self {
            slot: tx.reservation().clone(),
            initial: tx.initial().clone(),
        }
    }

    fn matches(&self, tx: &RepositoryWorkspaceTranscript) -> bool {
        tx.records().is_empty()
            && Arc::ptr_eq(&self.slot, tx.reservation())
            && Arc::ptr_eq(&self.initial, tx.initial())
    }
}

pub(super) struct Pair {
    rust: Pin,
    cc: Pin,
    count: usize,
}

impl Pair {
    pub(super) fn reserve(
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<Self, NativeDemandSessionError> {
        let (rust, cc) = host_reservation::toolchain_pair(need)
            .ok_or_else(|| refused("unexpected_toolchain_pair"))?;
        if !host_reservation::unused(command, rust) || !host_reservation::unused(command, cc) {
            return Err(refused("reused_toolchain_slot"));
        }
        let before = command.current_workspace_epoch();
        let lease = before.lease();
        let count = before
            .transcripts()
            .and_then(|rows| rows.len().checked_add(2))
            .ok_or_else(|| refused("missing_toolchain_epoch"))?;
        if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Workspaces {
            return Err(refused("unexpected_toolchain_progress"));
        }
        let epoch = command.current_workspace_epoch();
        let pin = |demand: &RepositoryWorkspaceReservationDemand| {
            demand
                .find_in(epoch)
                .ok()
                .flatten()
                .map(Pin::new)
                .ok_or_else(|| refused("missing_toolchain_slot"))
        };
        let pair = Self {
            rust: pin(rust)?,
            cc: pin(cc)?,
            count,
        };
        if epoch.lease() != lease || !disjoint(&pair.rust.slot, &pair.cc.slot) {
            return Err(refused("foreign_toolchain_slots"));
        }
        pair.verify(command)?;
        Ok(pair)
    }

    fn current<'a>(
        &self,
        epoch: &'a RepositoryWorkspaceEpoch,
    ) -> Option<&'a RepositoryWorkspaceTranscript> {
        let rows = epoch.transcripts()?;
        if rows.len() != self.count
            || epoch.lease() != Some(self.rust.slot.lease())
            || !rows.iter().any(|tx| self.cc.matches(tx))
        {
            return None;
        }
        rows.iter().find(|tx| self.rust.matches(tx))
    }

    pub(super) fn rust_request(
        &self,
        command: &NativeDemandCommand<'_>,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> bool {
        self.current(command.current_workspace_epoch())
            .is_some_and(|rust| rust.is_exact_next_request(demand.request()))
    }

    pub(super) fn verify(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<(), NativeDemandSessionError> {
        if self.current(command.current_workspace_epoch()).is_none()
            || [&self.rust, &self.cc].into_iter().any(|pin| {
                command
                    .repository_results
                    .entry_for_repository(pin.slot.repository())
                    .is_some()
            })
        {
            return Err(refused("changed_toolchain_transcripts"));
        }
        Ok(())
    }
}

fn disjoint(rust: &RepositoryWorkspaceReservation, cc: &RepositoryWorkspaceReservation) -> bool {
    rust.lease() == cc.lease()
        && rust.request_lease() == cc.request_lease()
        && rust.instance() != cc.instance()
        && !rust
            .display_root()
            .as_path()
            .starts_with(cc.display_root().as_path())
        && !cc
            .display_root()
            .as_path()
            .starts_with(rust.display_root().as_path())
}

#[cfg(test)]
mod tests {
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::RepositoryWorkspaceMode;
    use slug_bzlmod_v2::RepositoryWorkspaceOperation;
    use slug_bzlmod_v2::RepositoryWorkspaceResult;
    use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::PathObservationInstanceId;

    use super::*;

    fn slots() -> impl Fn(&str, &str, u64, u64) -> Arc<RepositoryWorkspaceReservation> {
        let owner = crate::runtime::dice::physical_root_owner_for_test();
        move |name, root, instance, request| {
            Arc::new(
                RepositoryWorkspaceReservation::for_writer(
                    NormalizedAbsolutePath::new("/workspace").unwrap(),
                    owner.clone(),
                    CanonicalRepoName::new(name).unwrap(),
                    0,
                    Arc::new(RepoSpec {
                        rule_id: RepoRuleId {
                            bzl_file: CanonicalLabel::parse(
                                "@@rules_cc+//cc/private/toolchain:cc_configure.bzl",
                            )
                            .unwrap(),
                            rule_name: "cc_autoconf".into(),
                        },
                        attributes: Arc::default(),
                    }),
                    NormalizedAbsolutePath::new(root).unwrap(),
                    PathObservationInstanceId::new(instance),
                    7,
                    request,
                    RepositoryWorkspaceRetentionLimits::new(2, 1 << 20, 4096).unwrap(),
                )
                .unwrap(),
            )
        }
    }

    #[test]
    fn locked_toolchain_pair_requires_disjoint_roots_instances_and_one_request() {
        let slot = slots();
        let rust = slot("rust", "/repo/rust", 1, 5);
        assert!(disjoint(&rust, &slot("cc", "/repo/rust_cc", 2, 5)));
        for other in [
            slot("cc", "/repo", 2, 5),
            slot("cc", "/repo/rust/sub", 2, 5),
            slot("cc", "/repo/rust", 2, 5),
            slot("cc", "/repo/cc", 1, 5),
            slot("cc", "/repo/cc", 2, 6),
        ] {
            assert!(!disjoint(&rust, &other));
        }
    }

    #[test]
    fn locked_toolchain_pair_rejects_rebuilt_or_advanced_transcripts() {
        let slot = slots();
        let rust = slot("rust", "/repo/rust", 1, 5);
        let cc = slot("cc", "/repo/cc", 2, 5);
        let build = || {
            RepositoryWorkspaceEpoch::fresh(rust.workspace().clone(), rust.lease(), rust.limits())
                .unwrap()
                .reserve(cc.clone(), 0o755)
                .unwrap()
                .reserve(rust.clone(), 0o755)
                .unwrap()
        };
        let epoch = build();
        let rows = epoch.transcripts().unwrap();
        let pair = Pair {
            rust: Pin::new(&rows[1]),
            cc: Pin::new(&rows[0]),
            count: 2,
        };
        assert!(pair.current(&epoch).is_some());
        assert!(pair.current(&build()).is_none());
        let request = |tx: &RepositoryWorkspaceTranscript| {
            tx.request(RepositoryWorkspaceOperation::Exists("".into()))
                .unwrap()
        };
        for tx in rows {
            let advanced = epoch
                .complete(
                    request(tx),
                    RepositoryWorkspaceResult::Exists(true),
                    RepositoryWorkspaceMode::Archive,
                    tx.current().entries().to_vec(),
                )
                .unwrap();
            assert!(pair.current(&advanced).is_none());
        }
    }
}
