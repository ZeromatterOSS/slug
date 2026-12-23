//! One dispatch of the authenticated Rust and C++ reservations. Keep the
//! original writer identities through the next configured-root attempt.
use slug_bzlmod_v2::RepositoryWorkspaceEpoch;
use slug_bzlmod_v2::RepositoryWorkspaceMode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
use slug_bzlmod_v2::RepositoryWorkspaceRecord;
use slug_bzlmod_v2::RepositoryWorkspaceRequest;
use slug_bzlmod_v2::RepositoryWorkspaceReservation;
use slug_bzlmod_v2::RepositoryWorkspaceResult;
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

    fn bound<'a>(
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
        rows.iter()
            .find(|tx| Arc::ptr_eq(tx.reservation(), &self.rust.slot))
    }

    fn current<'a>(
        &self,
        epoch: &'a RepositoryWorkspaceEpoch,
    ) -> Option<&'a RepositoryWorkspaceTranscript> {
        self.bound(epoch).filter(|tx| self.rust.matches(tx))
    }

    fn unpublished(&self, command: &NativeDemandCommand<'_>) -> bool {
        [&self.rust, &self.cc].into_iter().all(|pin| {
            command
                .repository_results
                .entry_for_repository(pin.slot.repository())
                .is_none()
        })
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
        if self.current(command.current_workspace_epoch()).is_none() || !self.unpublished(command) {
            return Err(refused("changed_toolchain_transcripts"));
        }
        Ok(())
    }

    // Physical setup may rebuild the empty seed. Bind each request to its own
    // initial state and compare only the index-zero request across that handoff.
    fn completed(
        self,
        epoch: &RepositoryWorkspaceEpoch,
        offered: &RepositoryWorkspaceRequest,
    ) -> Option<Rustc> {
        let tx = self.bound(epoch)?;
        let [record] = tx.records() else { return None };
        let RepositoryWorkspaceOperation::Archive(effect) = offered.operation() else {
            return None;
        };
        let RepositoryWorkspaceResult::Archive(digest) = record.result() else {
            return None;
        };
        let recorded = record.request();
        if offered.index() != 0
            || !Arc::ptr_eq(offered.reservation(), &self.rust.slot)
            || !Arc::ptr_eq(offered.predecessor(), &self.rust.initial)
            || !Arc::ptr_eq(recorded.reservation(), &self.rust.slot)
            || !Arc::ptr_eq(recorded.predecessor(), tx.initial())
            || recorded != offered
            || tx.current().mode() != RepositoryWorkspaceMode::Archive
            || effect.expected_sha256() != Some(*digest)
        {
            return None;
        }
        Some(Rustc {
            pair: Pair {
                rust: Pin::new(tx),
                ..self
            },
            record: record.clone(),
        })
    }

    pub(super) fn after_rustc(
        self,
        command: &NativeDemandCommand<'_>,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> Result<Rustc, NativeDemandSessionError> {
        rust_archive::verify(demand)?;
        let receipt = self
            .completed(command.current_workspace_epoch(), demand.request())
            .ok_or_else(|| refused("wrong_rustc_archive_record"))?;
        receipt.verify(command)?;
        Ok(receipt)
    }
}

// The immutable record owns the rebound predecessor and the exact successor.
// Rechecking it never compares the extracted archive bodies.
pub(super) struct Rustc {
    pair: Pair,
    record: Arc<RepositoryWorkspaceRecord>,
}

impl Rustc {
    fn current<'a>(
        &self,
        epoch: &'a RepositoryWorkspaceEpoch,
    ) -> Option<&'a RepositoryWorkspaceTranscript> {
        let tx = self.pair.bound(epoch)?;
        (matches!(tx.records(), [only] if Arc::ptr_eq(only, &self.record))
            && Arc::ptr_eq(tx.initial(), &self.pair.rust.initial))
        .then_some(tx)
    }

    pub(super) fn verify(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<(), NativeDemandSessionError> {
        if self.current(command.current_workspace_epoch()).is_none()
            || !self.pair.unpublished(command)
        {
            return Err(refused("changed_rustc_archive_record"));
        }
        Ok(())
    }

    pub(super) fn rust_request(
        &self,
        command: &NativeDemandCommand<'_>,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> bool {
        self.current(command.current_workspace_epoch())
            .is_some_and(|rust| rust.is_exact_next_request(demand.request()))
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

    fn epochs() -> impl Fn() -> RepositoryWorkspaceEpoch {
        let slot = slots();
        let rust = slot("rust", "/repo/rust", 1, 5);
        let cc = slot("cc", "/repo/cc", 2, 5);
        move || {
            RepositoryWorkspaceEpoch::fresh(rust.workspace().clone(), rust.lease(), rust.limits())
                .unwrap()
                .reserve(cc.clone(), 0o755)
                .unwrap()
                .reserve(rust.clone(), 0o755)
                .unwrap()
        }
    }

    fn pins(epoch: &RepositoryWorkspaceEpoch) -> Pair {
        let rows = epoch.transcripts().unwrap();
        Pair {
            rust: Pin::new(&rows[1]),
            cc: Pin::new(&rows[0]),
            count: 2,
        }
    }

    #[test]
    fn locked_toolchain_pair_rejects_rebuilt_or_advanced_transcripts() {
        let build = epochs();
        let epoch = build();
        let rows = epoch.transcripts().unwrap();
        let pair = pins(&epoch);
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

    #[test]
    fn locked_rustc_archive_pins_the_rebound_seed_and_only_one_completion() {
        use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
        use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;

        let before = epochs()();
        let rust = &before.transcripts().unwrap()[1];
        let offer = |digest, prefix: &str| {
            rust.request(RepositoryWorkspaceOperation::Archive(
                GeneratedRepositoryArchiveEffect::new(
                    Arc::from(["https://example.test/rust.tar.xz".into()]),
                    digest,
                    prefix.into(),
                    GeneratedRepositoryArchiveFormat::TarXz,
                    "".into(),
                    "".into(),
                )
                .unwrap(),
            ))
            .unwrap()
        };
        let digest = Some([17; 32]);
        let request = offer(digest, "rustc");
        let publish = |request| {
            let seed =
                RepositoryWorkspaceTranscript::new(rust.reservation().clone(), 0o755).unwrap();
            let tx = seed
                .complete(
                    request,
                    RepositoryWorkspaceResult::Archive([17; 32]),
                    RepositoryWorkspaceMode::Archive,
                    seed.current().entries().to_vec(),
                )
                .unwrap();
            before.publish_completed(tx).unwrap()
        };
        let after = publish(request.clone());
        let record = &after.transcripts().unwrap()[1].records()[0];
        assert!(!Arc::ptr_eq(
            record.request().predecessor(),
            request.predecessor()
        ));
        let complete = |epoch: &RepositoryWorkspaceEpoch, request: &RepositoryWorkspaceRequest| {
            pins(&before).completed(epoch, request)
        };
        assert!(complete(&before, &request).is_none());
        assert!(complete(&after, record.request()).is_none());
        assert!(complete(&after, &offer(digest, "cargo")).is_none());
        let unpinned = offer(None, "rustc");
        assert!(complete(&publish(unpinned.clone()), &unpinned).is_none());

        let receipt = complete(&after, &request).unwrap();
        let current = receipt.current(&after).unwrap();
        assert!(!current.is_exact_next_request(&request));
        assert!(receipt.current(&publish(request)).is_none());
        for tx in after.transcripts().unwrap() {
            let next = tx
                .request(RepositoryWorkspaceOperation::Exists("".into()))
                .unwrap();
            assert_eq!(
                current.is_exact_next_request(&next),
                std::ptr::eq(tx, current)
            );
            let advanced = after
                .complete(
                    next,
                    RepositoryWorkspaceResult::Exists(true),
                    RepositoryWorkspaceMode::Archive,
                    tx.current().entries().to_vec(),
                )
                .unwrap();
            assert!(receipt.current(&advanced).is_none());
        }
    }
}
