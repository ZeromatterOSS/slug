//! One dispatch of the authenticated Rust and C++ reservations. Keep the
//! original writer identities and each accepted record through every retry.
use slug_bzlmod_v2::RepositoryExecuteResult;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::RepositoryWorkspaceEpoch;
use slug_bzlmod_v2::RepositoryWorkspaceMode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
use slug_bzlmod_v2::RepositoryWorkspaceRealization;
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

    fn unpublished(&self, command: &NativeDemandCommand<'_>) -> bool {
        let repository = self.slot.repository();
        command
            .repository_results
            .entry_for_repository(repository)
            .is_none()
            && !command
                .issued_requests
                .keys()
                .any(|id| &id.canonical_repo == repository)
    }

    fn matches(&self, tx: &RepositoryWorkspaceTranscript) -> bool {
        tx.records().is_empty()
            && Arc::ptr_eq(&self.slot, tx.reservation())
            && Arc::ptr_eq(&self.initial, tx.initial())
    }

    // Physical setup can rebuild only the empty seed. Native symlink
    // binding may rehome an equal source view, never a different operation.
    fn accepted<'a>(
        &mut self,
        tx: &'a RepositoryWorkspaceTranscript,
        pins: &[Arc<RepositoryWorkspaceRecord>],
        offered: &RepositoryWorkspaceRequest,
    ) -> Option<&'a Arc<RepositoryWorkspaceRecord>> {
        let (record, prefix) = tx.records().split_last()?;
        let recorded = record.request();
        if !same_records(pins, prefix)
            || offered.index() != pins.len()
            || recorded.index() != pins.len()
            || !Arc::ptr_eq(offered.reservation(), &self.slot)
            || !Arc::ptr_eq(recorded.reservation(), &self.slot)
            || recorded.operation() != offered.operation()
        {
            return None;
        }
        if let Some(last) = pins.last() {
            if !Arc::ptr_eq(tx.initial(), &self.initial)
                || !Arc::ptr_eq(offered.predecessor(), last.next())
                || !Arc::ptr_eq(recorded.predecessor(), last.next())
            {
                return None;
            }
        } else {
            if !Arc::ptr_eq(offered.predecessor(), &self.initial)
                || !Arc::ptr_eq(recorded.predecessor(), tx.initial())
                || tx.initial() != &self.initial
            {
                return None;
            }
            self.initial = tx.initial().clone();
        }
        Some(record)
    }
}

fn same_records(
    pins: &[Arc<RepositoryWorkspaceRecord>],
    records: &[Arc<RepositoryWorkspaceRecord>],
) -> bool {
    records.len() == pins.len()
        && pins
            .iter()
            .zip(records)
            .all(|(pin, actual)| Arc::ptr_eq(pin, actual))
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

    fn slots<'a>(
        &self,
        epoch: &'a RepositoryWorkspaceEpoch,
    ) -> Option<(
        &'a RepositoryWorkspaceTranscript,
        &'a RepositoryWorkspaceTranscript,
    )> {
        let rows = epoch.transcripts()?;
        if rows.len() != self.count || epoch.lease() != Some(self.rust.slot.lease()) {
            return None;
        }
        let find = |pin: &Pin| {
            rows.iter()
                .find(|tx| Arc::ptr_eq(tx.reservation(), &pin.slot))
        };
        Some((find(&self.rust)?, find(&self.cc)?))
    }

    fn bound<'a>(
        &self,
        epoch: &'a RepositoryWorkspaceEpoch,
    ) -> Option<&'a RepositoryWorkspaceTranscript> {
        let (rust, cc) = self.slots(epoch)?;
        self.cc.matches(cc).then_some(rust)
    }

    fn current<'a>(
        &self,
        epoch: &'a RepositoryWorkspaceEpoch,
    ) -> Option<&'a RepositoryWorkspaceTranscript> {
        self.bound(epoch).filter(|tx| self.rust.matches(tx))
    }

    fn unpublished(&self, command: &NativeDemandCommand<'_>) -> bool {
        self.rust.unpublished(command) && self.cc.unpublished(command)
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
}

// Each record owns its predecessor and successor. Keep the original record
// allocations so a retry never needs to compare extracted archive bodies.
pub(super) struct RustTranscript {
    pair: Pair,
    records: Vec<Arc<RepositoryWorkspaceRecord>>,
    compiler: Vec<Arc<RepositoryWorkspaceRecord>>,
}

impl RustTranscript {
    pub(super) fn start(pair: Pair) -> Self {
        Self {
            pair,
            records: Vec::with_capacity(rust_archive::COUNT + rust_files::COUNT),
            compiler: Vec::new(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.records.len()
    }

    pub(super) fn compiler_len(&self) -> usize {
        self.compiler.len()
    }

    fn completed_archive(
        mut self,
        epoch: &RepositoryWorkspaceEpoch,
        offered: &RepositoryWorkspaceRequest,
    ) -> Option<Self> {
        let tx = self.pair.bound(epoch)?;
        let RepositoryWorkspaceOperation::Archive(effect) = offered.operation() else {
            return None;
        };
        let record = self.pair.rust.accepted(tx, &self.records, offered)?;
        let RepositoryWorkspaceResult::Archive(digest) = record.result() else {
            return None;
        };
        if self.len() >= rust_archive::COUNT
            || tx.current().mode() != RepositoryWorkspaceMode::Archive
            || effect.expected_sha256() != Some(*digest)
        {
            return None;
        }
        self.records.push(record.clone());
        Some(self)
    }

    pub(super) fn after_archive(
        self,
        command: &NativeDemandCommand<'_>,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> Result<Self, NativeDemandSessionError> {
        if self.len() >= rust_archive::COUNT {
            return Err(refused("unexpected_rust_archive_count"));
        }
        rust_archive::verify(demand, self.len())?;
        let receipt = self
            .completed_archive(command.current_workspace_epoch(), demand.request())
            .ok_or_else(|| refused("wrong_rust_archive_record"))?;
        receipt.verify(command)?;
        Ok(receipt)
    }

    // The ordinary driver may make partial progress. Accept this batch
    // only when every File completed on the exact preceding state.
    fn completed_files(
        mut self,
        epoch: &RepositoryWorkspaceEpoch,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> Option<Self> {
        let tx = self.pair.bound(epoch)?;
        let head = demand.request();
        if self.len() != rust_archive::COUNT
            || demand.file_tail().len() + 1 != rust_files::COUNT
            || head.index() != self.len()
            || !Arc::ptr_eq(head.reservation(), tx.reservation())
            || !Arc::ptr_eq(tx.initial(), &self.pair.rust.initial)
            || !Arc::ptr_eq(head.predecessor(), self.records.last()?.next())
        {
            return None;
        }
        let (prefix, writes) = tx.records().split_at_checked(self.len())?;
        if !same_records(&self.records, prefix) || writes.len() != rust_files::COUNT {
            return None;
        }
        let offered = std::iter::once(head.operation()).chain(demand.file_tail());
        for (record, operation) in writes.iter().zip(offered) {
            let request = record.request();
            if request.index() != self.len()
                || !Arc::ptr_eq(request.reservation(), tx.reservation())
                || !Arc::ptr_eq(request.predecessor(), self.records.last()?.next())
                || !matches!(operation, RepositoryWorkspaceOperation::File { .. })
                || request.operation() != operation
                || record.result() != &RepositoryWorkspaceResult::Unit
                || record.next().mode() != RepositoryWorkspaceMode::Archive
            {
                return None;
            }
            self.records.push(record.clone());
        }
        Some(self)
    }

    pub(super) fn after_files(
        self,
        command: &NativeDemandCommand<'_>,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> Result<Self, NativeDemandSessionError> {
        self.completed_files(command.current_workspace_epoch(), demand)
            .ok_or_else(|| refused("wrong_rust_toolchain_files"))
    }

    // The authored WORKSPACE.bazel supplies the repository boundary.
    // Sealing must keep all nine records and their actual final state.
    pub(super) fn pending_realization(
        &self,
        epoch: &RepositoryWorkspaceEpoch,
        request: &RepositoryMaterializationRequest,
    ) -> bool {
        let RepositoryMaterializationKind::GeneralWorkspace(realization) = &request.kind else {
            return false;
        };
        let Some(tx) = self.current(epoch) else {
            return false;
        };
        let issued = realization.transcript();
        self.len() == rust_archive::COUNT + rust_files::COUNT
            && request.validate_general_workspace_binding().is_ok()
            && Arc::ptr_eq(issued.reservation(), tx.reservation())
            && Arc::ptr_eq(issued.initial(), tx.initial())
            && std::ptr::eq(issued.records(), tx.records())
            && realization.created_repo_boundary().is_none()
            && Arc::ptr_eq(realization.final_state(), tx.current())
    }

    fn current_pair<'a>(
        &self,
        epoch: &'a RepositoryWorkspaceEpoch,
    ) -> Option<(
        &'a RepositoryWorkspaceTranscript,
        &'a RepositoryWorkspaceTranscript,
    )> {
        let (rust, cc) = self.pair.slots(epoch)?;
        (Arc::ptr_eq(rust.initial(), &self.pair.rust.initial)
            && same_records(&self.records, rust.records())
            && Arc::ptr_eq(cc.initial(), &self.pair.cc.initial)
            && same_records(&self.compiler, cc.records()))
        .then_some((rust, cc))
    }

    fn current<'a>(
        &self,
        epoch: &'a RepositoryWorkspaceEpoch,
    ) -> Option<&'a RepositoryWorkspaceTranscript> {
        Some(self.current_pair(epoch)?.0)
    }

    // The caller authenticates the operands and the sealed Rust generation.
    // The two gcc -v calls have identical argv but distinct predecessors.
    pub(super) fn compiler_request(
        &self,
        command: &NativeDemandCommand<'_>,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> bool {
        self.len() == rust_archive::COUNT + rust_files::COUNT
            && self.pair.cc.unpublished(command)
            && demand.file_tail().is_empty()
            && self
                .current_pair(command.current_workspace_epoch())
                .is_some_and(|(_, cc)| cc.is_exact_next_request(demand.request()))
    }

    fn accepted_compiler<'a>(
        &mut self,
        epoch: &'a RepositoryWorkspaceEpoch,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> Option<(
        &'a RepositoryWorkspaceTranscript,
        &'a Arc<RepositoryWorkspaceRecord>,
    )> {
        let (rust, cc) = self.pair.slots(epoch)?;
        if self.len() != rust_archive::COUNT + rust_files::COUNT
            || !demand.file_tail().is_empty()
            || !Arc::ptr_eq(rust.initial(), &self.pair.rust.initial)
            || !same_records(&self.records, rust.records())
        {
            return None;
        }
        let record = self
            .pair
            .cc
            .accepted(cc, &self.compiler, demand.request())?;
        Some((cc, record))
    }

    fn completed_compiler(
        mut self,
        epoch: &RepositoryWorkspaceEpoch,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> Option<Self> {
        if !matches!(
            (self.compiler_len(), demand.request().operation()),
            (0 | 1, RepositoryWorkspaceOperation::Symlink { .. })
                | (2, RepositoryWorkspaceOperation::File { .. })
        ) {
            return None;
        }
        let (_, record) = self.accepted_compiler(epoch, demand)?;
        if record.result() != &RepositoryWorkspaceResult::Unit
            || record.next().mode() != RepositoryWorkspaceMode::Archive
        {
            return None;
        }
        self.compiler.push(record.clone());
        Some(self)
    }

    pub(super) fn after_compiler(
        self,
        command: &NativeDemandCommand<'_>,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> Result<Self, NativeDemandSessionError> {
        if !self.pair.cc.unpublished(command) {
            return Err(refused("published_compiler_inputs"));
        }
        self.completed_compiler(command.current_workspace_epoch(), demand)
            .ok_or_else(|| refused("wrong_compiler_input_record"))
    }

    fn completed_probe(
        mut self,
        epoch: &RepositoryWorkspaceEpoch,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> Option<Self> {
        if self.compiler_len() != 3
            || !matches!(
                demand.request().operation(),
                RepositoryWorkspaceOperation::Execute(_)
            )
        {
            return None;
        }
        let (cc, record) = self.accepted_compiler(epoch, demand)?;
        let RepositoryWorkspaceResult::Execute(result) = record.result() else {
            return None;
        };
        // Execute may mutate its workspace. Only the mode may change here.
        let before = record.request().predecessor();
        let after = record.next();
        if cc.retention().executes() != 1
            || before.mode() != RepositoryWorkspaceMode::Archive
            || after.mode() != RepositoryWorkspaceMode::Process
            || before.entries() != after.entries()
            || before.source_bindings() != after.source_bindings()
            || !gcc_result(result)
        {
            return None;
        }
        self.compiler.push(record.clone());
        Some(self)
    }

    pub(super) fn after_probe(
        self,
        command: &NativeDemandCommand<'_>,
        demand: &RepositoryWorkspaceOperationDemand,
    ) -> Result<Self, NativeDemandSessionError> {
        if !self.pair.cc.unpublished(command) {
            return Err(refused("published_compiler_probe"));
        }
        self.completed_probe(command.current_workspace_epoch(), demand)
            .ok_or_else(|| refused("wrong_compiler_probe_record"))
    }

    pub(super) fn verify(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<(), NativeDemandSessionError> {
        if self.current(command.current_workspace_epoch()).is_none()
            || !self.pair.unpublished(command)
        {
            return Err(refused("changed_rust_toolchain_record"));
        }
        Ok(())
    }

    // Finalization retires the physical writer, but leaves its transcript
    // in this command's epoch. Only the Rust reservation may now have a result.
    pub(super) fn generation<'a>(
        &self,
        command: &'a NativeDemandCommand<'_>,
        request: &Arc<RepositoryMaterializationRequest>,
    ) -> Result<&'a RepositoryWorkspaceRealization, NativeDemandSessionError> {
        if !self.pending_realization(command.current_workspace_epoch(), request)
            || !self.pair.cc.unpublished(command)
            || !command
                .issued_requests
                .get(&request.id)
                .is_some_and(|issued| Arc::ptr_eq(issued, request))
            || command.reusable_requests.contains_key(&request.id)
        {
            return Err(refused("changed_rust_toolchain_issuance"));
        }
        let slot = &self.pair.rust.slot;
        file_writer::sealed_generation(command, slot.repository(), |actual| actual == slot.as_ref())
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

// _is_clang tests a case-sensitive substring of Latin-1 stderr. Inspect
// the bounded captured bytes directly and keep the host output private.
fn gcc_result(result: &RepositoryExecuteResult) -> bool {
    result.return_code() == 0
        && result.stdout().is_empty()
        && !result.stderr().windows(5).any(|word| word == b"clang")
        && result.stderr().split(|&b| b == b'\n').any(|line| {
            line.strip_prefix(b"gcc version ")
                .and_then(|suffix| suffix.first())
                .is_some_and(u8::is_ascii_digit)
        })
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

    fn archive(
        rust: &RepositoryWorkspaceTranscript,
        digest: Option<[u8; 32]>,
        prefix: &str,
    ) -> RepositoryWorkspaceRequest {
        use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
        use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;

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
    }

    #[test]
    fn locked_rustc_archive_pins_the_rebound_seed_and_only_one_completion() {
        let before = epochs()();
        let rust = &before.transcripts().unwrap()[1];
        let offer = |digest, prefix: &str| archive(rust, digest, prefix);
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
            RustTranscript::start(pins(&before)).completed_archive(epoch, request)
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

    #[test]
    fn locked_rust_tools_archives_require_the_original_prefix_and_predecessor_through_six() {
        let append = |epoch: &RepositoryWorkspaceEpoch| {
            let rust = &epoch.transcripts().unwrap()[1];
            let digest = [rust.records().len() as u8; 32];
            let request = archive(rust, Some(digest), "tool");
            let next = epoch
                .complete(
                    request.clone(),
                    RepositoryWorkspaceResult::Archive(digest),
                    RepositoryWorkspaceMode::Archive,
                    rust.current().entries().to_vec(),
                )
                .unwrap();
            (next, request)
        };
        let before = epochs()();
        let (first, request) = append(&before);
        let start = || {
            RustTranscript::start(pins(&before))
                .completed_archive(&first, &request)
                .unwrap()
        };
        let (mut epoch, second) = append(&first);

        // Replay from the same slot and seed. The states compare equal, but
        // neither the earlier record nor its successor can substitute.
        let (other_first, _) = append(&before);
        let (other_epoch, foreign) = append(&other_first);
        assert_eq!(second, foreign);
        assert!(start().completed_archive(&epoch, &foreign).is_none());
        assert!(start().completed_archive(&other_epoch, &second).is_none());
        assert!(start().completed_archive(&epoch, &request).is_none());

        let mut receipt = start().completed_archive(&epoch, &second).unwrap();
        assert_eq!(receipt.len(), 2);
        assert!(receipt.current(&other_epoch).is_none());
        for expected in 3..=6 {
            let (next, request) = append(&epoch);
            assert!(
                receipt
                    .current(&epoch)
                    .unwrap()
                    .is_exact_next_request(&request)
            );
            assert!(receipt.current(&next).is_none());
            receipt = receipt.completed_archive(&next, &request).unwrap();
            assert_eq!(receipt.len(), expected);
            epoch = next;
        }
        let (seventh, request) = append(&epoch);
        assert!(receipt.completed_archive(&seventh, &request).is_none());
    }

    fn six_archives(initial: &RepositoryWorkspaceEpoch) -> RepositoryWorkspaceEpoch {
        six_archives_with(initial, Vec::new())
    }

    fn six_archives_with(
        initial: &RepositoryWorkspaceEpoch,
        mut files: Vec<slug_bzlmod_v2::RepositoryWorkspaceEntry>,
    ) -> RepositoryWorkspaceEpoch {
        let mut epoch = initial.clone();
        for index in 0..6 {
            let tx = &epoch.transcripts().unwrap()[1];
            let digest = [index; 32];
            let mut entries = tx.current().entries().to_vec();
            if index == 5 {
                entries.append(&mut files);
            }
            epoch = epoch
                .complete(
                    archive(tx, Some(digest), "tool"),
                    RepositoryWorkspaceResult::Archive(digest),
                    RepositoryWorkspaceMode::Archive,
                    entries,
                )
                .unwrap();
        }
        epoch
    }

    fn pinned(epoch: &RepositoryWorkspaceEpoch) -> RustTranscript {
        RustTranscript {
            pair: pins(epoch),
            records: epoch.transcripts().unwrap()[1].records().to_vec(),
            compiler: Vec::new(),
        }
    }

    fn file(path: &str, bytes: &[u8]) -> RepositoryWorkspaceOperation {
        RepositoryWorkspaceOperation::File {
            path: path.into(),
            body: bytes.to_vec().into(),
            mode: 0o755,
        }
    }

    fn offer(epoch: &RepositoryWorkspaceEpoch) -> RepositoryWorkspaceOperationDemand {
        let tx = &epoch.transcripts().unwrap()[1];
        let head = tx.request(file("WORKSPACE.bazel", b"workspace")).unwrap();
        RepositoryWorkspaceOperationDemand::new(Arc::new(head), Arc::from([]))
            .unwrap()
            .with_file_tail(vec![file("BUILD.bazel", b"build"), file("rust", b"")])
    }

    fn write(
        epoch: &RepositoryWorkspaceEpoch,
        files: &[RepositoryWorkspaceOperation],
    ) -> RepositoryWorkspaceEpoch {
        use slug_bzlmod_v2::RepositoryWorkspaceEntry;
        use slug_bzlmod_v2::RepositoryWorkspaceNode;

        let mut epoch = epoch.clone();
        for op in files {
            let RepositoryWorkspaceOperation::File { path, body, mode } = op else {
                unreachable!()
            };
            let tx = &epoch.transcripts().unwrap()[1];
            let mut entries = tx.current().entries().to_vec();
            entries.push(
                RepositoryWorkspaceEntry::new(
                    path.clone(),
                    *mode,
                    RepositoryWorkspaceNode::File(body.clone()),
                )
                .unwrap(),
            );
            entries.sort_unstable_by(|a, b| a.path().cmp(b.path()));
            epoch = epoch
                .complete(
                    tx.request(op.clone()).unwrap(),
                    RepositoryWorkspaceResult::Unit,
                    RepositoryWorkspaceMode::Archive,
                    entries,
                )
                .unwrap();
        }
        epoch
    }

    fn files() -> [RepositoryWorkspaceOperation; 3] {
        [
            file("WORKSPACE.bazel", b"workspace"),
            file("BUILD.bazel", b"build"),
            file("rust", b""),
        ]
    }

    // Internal link targets isolate transcript identity from the separate
    // verification of the real rules_cc source snapshots.
    fn compiler_step(
        epoch: &RepositoryWorkspaceEpoch,
        path: &str,
    ) -> (RepositoryWorkspaceEpoch, RepositoryWorkspaceOperationDemand) {
        use slug_bzlmod_v2::RepositoryWorkspaceEntry;
        use slug_bzlmod_v2::RepositoryWorkspaceNode as Node;
        let cc = &epoch.transcripts().unwrap()[0];
        let (op, mode, node) = if path.ends_with(".cc") {
            (file(path, b""), 0o755, Node::File(Vec::new().into()))
        } else {
            let target = "/repo/cc/source";
            (
                RepositoryWorkspaceOperation::Symlink {
                    path: path.into(),
                    target: NormalizedAbsolutePath::new(target).unwrap(),
                    source: None,
                },
                0o777,
                Node::Link(target.into()),
            )
        };
        let request = cc.request(op).unwrap();
        let mut entries = cc.current().entries().to_vec();
        entries.push(RepositoryWorkspaceEntry::new(path.into(), mode, node).unwrap());
        entries.sort_unstable_by(|a, b| a.path().cmp(b.path()));
        let seed = if cc.records().is_empty() {
            RepositoryWorkspaceTranscript::new(cc.reservation().clone(), 0o755).unwrap()
        } else {
            cc.clone()
        };
        let next = seed
            .complete(
                request.clone(),
                RepositoryWorkspaceResult::Unit,
                RepositoryWorkspaceMode::Archive,
                entries,
            )
            .unwrap();
        (
            epoch.publish_completed(next).unwrap(),
            RepositoryWorkspaceOperationDemand::new(Arc::new(request), Arc::from([])).unwrap(),
        )
    }

    #[test]
    fn locked_compiler_inputs_pin_both_writers_and_stop_after_three_unit_records() {
        let archives = six_archives(&epochs()());
        let start = write(&archives, &files());
        let (one, first) = compiler_step(&start, "a");
        let (other, _) = compiler_step(&start, "a");
        let (two, second) = compiler_step(&one, "b");
        let (foreign, alias) = compiler_step(&other, "b");
        let first_pin = || pinned(&start).completed_compiler(&one, &first).unwrap();
        assert!(pinned(&start).current(&one).is_none());
        assert!(pinned(&start).completed_compiler(&two, &first).is_none());
        assert!(
            pinned(&write(&archives, &files()))
                .completed_compiler(&one, &first)
                .is_none()
        );
        assert_eq!(second.request(), alias.request());
        assert!(first_pin().completed_compiler(&two, &alias).is_none());
        assert!(first_pin().completed_compiler(&foreign, &second).is_none());
        let second_pin = || first_pin().completed_compiler(&two, &second).unwrap();
        let (three, last) = compiler_step(&two, "empty.cc");
        let extra = last.clone().with_file_tail(vec![file("extra.cc", b"")]);
        assert!(second_pin().completed_compiler(&three, &extra).is_none());
        let receipt = second_pin().completed_compiler(&three, &last).unwrap();
        assert_eq!(receipt.compiler_len(), 3);
        assert!(receipt.current(&three).is_some());
        let (four, next) = compiler_step(&three, "extra.cc");
        assert!(receipt.completed_compiler(&four, &next).is_none());
    }

    #[test]
    fn locked_compiler_probe_requires_successful_gcc_stderr_without_clang() {
        let valid = |code, out: &[u8], err: &[u8]| {
            gcc_result(&RepositoryExecuteResult::new(code, out.into(), err.into()))
        };
        let gcc = b"Using built-in specs.\ngcc version 14.2.0 (test)\n";
        assert!(valid(0, b"", gcc));
        assert!(!valid(1, b"", gcc));
        assert!(!valid(0, b"output", gcc));
        assert!(!valid(0, b"", b""));
        assert!(!valid(0, b"", b"not gcc version 14"));
        assert!(!valid(0, b"", b"gcc version x"));
        assert!(!valid(0, b"", b"gcc version 14\nclang"));
    }

    #[test]
    fn locked_compiler_probe_pins_one_process_transition_without_writes() {
        use slug_bzlmod_v2::HostRepositoryLabelPathValue;
        use slug_bzlmod_v2::RepositoryWorkspaceArgument::String;
        use slug_bzlmod_v2::RepositoryWorkspaceEntry;
        use slug_bzlmod_v2::RepositoryWorkspaceExecute;
        use slug_bzlmod_v2::RepositoryWorkspaceNode;
        use slug_bzlmod_v2::RepositoryWorkspaceReadViewManifest;
        let start = write(&six_archives(&epochs()()), &files());
        let (one, a) = compiler_step(&start, "a");
        let (two, b) = compiler_step(&one, "b");
        let (three, c) = compiler_step(&two, "empty.cc");
        let inputs = || {
            let first = pinned(&start).completed_compiler(&one, &a).unwrap();
            let second = first.completed_compiler(&two, &b).unwrap();
            second.completed_compiler(&three, &c).unwrap()
        };
        let step = |epoch: &RepositoryWorkspaceEpoch, changed: bool| {
            let cc = &epoch.transcripts().unwrap()[0];
            let slot = cc.reservation();
            let call = RepositoryWorkspaceExecute::new(
                Arc::from([String("/usr/bin/gcc".into()), String("-v".into())]),
                slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
                Default::default(),
                600,
                true,
                HostRepositoryLabelPathValue::new(
                    slot.display_root().clone(),
                    PathObservationNamespace::Materialization(slot.instance()),
                )
                .unwrap(),
                RepositoryWorkspaceReadViewManifest::empty(slot),
            )
            .unwrap();
            let request = cc
                .request(RepositoryWorkspaceOperation::Execute(call))
                .unwrap();
            let mut entries = cc.current().entries().to_vec();
            if changed {
                let file = RepositoryWorkspaceNode::File(vec![1].into());
                entries[cc.current().entry_index("empty.cc").unwrap()] =
                    RepositoryWorkspaceEntry::new("empty.cc".into(), 0o755, file).unwrap();
            }
            let stderr = b"gcc version 14\n".as_slice();
            let captured = RepositoryExecuteResult::new(0, Arc::from([]), stderr.into());
            let after = epoch
                .complete(
                    request.clone(),
                    RepositoryWorkspaceResult::Execute(captured),
                    RepositoryWorkspaceMode::Process,
                    entries,
                )
                .unwrap();
            (
                after,
                RepositoryWorkspaceOperationDemand::new(Arc::new(request), Arc::from([])).unwrap(),
            )
        };
        let (four, first) = step(&three, false);
        let (modified, _) = step(&three, true);
        assert!(inputs().completed_compiler(&four, &first).is_none());
        assert!(inputs().completed_probe(&modified, &first).is_none());
        let receipt = inputs().completed_probe(&four, &first).unwrap();
        let (five, second) = step(&four, false);
        assert_eq!(first.request().operation(), second.request().operation());
        let (_, cc) = receipt.current_pair(&four).unwrap();
        assert!(cc.is_exact_next_request(second.request()));
        assert!(receipt.completed_probe(&five, &second).is_none());
    }

    #[test]
    fn locked_rust_tools_files_require_all_three_writes_on_the_exact_archive_prefix() {
        let seed = epochs()();
        let prior = six_archives(&seed);
        let other = six_archives(&seed);
        let demand = offer(&prior);
        let completed =
            |epoch: &RepositoryWorkspaceEpoch| pinned(&prior).completed_files(epoch, &demand);
        let writes = files();
        for count in 0..3 {
            assert!(completed(&write(&prior, &writes[..count])).is_none());
        }
        let next = write(&prior, &writes);
        let accepted = completed(&next).unwrap();
        assert_eq!(accepted.len(), 9);
        assert!(accepted.current(&next).is_some());
        assert!(accepted.current(&write(&prior, &writes)).is_none());
        assert!(completed(&write(&other, &writes)).is_none());
        assert!(
            pinned(&prior)
                .completed_files(&next, &offer(&other))
                .is_none()
        );
        assert!(completed(&write(&next, &[file("extra", b"")])).is_none());
        let mut changed = files();
        changed.swap(1, 2);
        assert!(completed(&write(&prior, &changed)).is_none());
        for i in 0..3 {
            let mut changed = files();
            let RepositoryWorkspaceOperation::File { body, .. } = &mut changed[i] else {
                unreachable!()
            };
            *body = b"changed".to_vec().into();
            assert!(completed(&write(&prior, &changed)).is_none());
        }
    }

    #[test]
    fn locked_rust_tools_files_require_the_pending_realization_of_the_live_writer() {
        use slug_bzlmod_v2::RepositoryMaterializationRequestId;

        let prior = six_archives(&epochs()());
        let next = write(&prior, &files());
        let receipt = pinned(&prior)
            .completed_files(&next, &offer(&prior))
            .unwrap();
        let request = |epoch: &RepositoryWorkspaceEpoch| {
            let tx = &epoch.transcripts().unwrap()[1];
            let slot = tx.reservation();
            RepositoryMaterializationRequest {
                id: RepositoryMaterializationRequestId {
                    workspace: slot.workspace().clone(),
                    canonical_repo: slot.repository().clone(),
                },
                repo_spec: slot.expected_repo_spec().as_ref().clone(),
                kind: RepositoryMaterializationKind::GeneralWorkspace(
                    tx.realize_successful_repository_for_seal(tx.records().len())
                        .unwrap(),
                ),
            }
        };
        let live = request(&next);
        assert!(receipt.pending_realization(&next, &live));
        let rebuilt = request(&write(&prior, &files()));
        assert_eq!(rebuilt, live);
        assert!(!receipt.pending_realization(&next, &rebuilt));
        assert!(!receipt.pending_realization(&next, &request(&prior)));
        let mut changed = live.clone();
        changed.id.canonical_repo = CanonicalRepoName::new("other").unwrap();
        assert!(!receipt.pending_realization(&next, &changed));
        let mut changed = live.clone();
        changed.kind = RepositoryMaterializationKind::Immutable;
        assert!(!receipt.pending_realization(&next, &changed));
        let cc = &next.transcripts().unwrap()[0];
        let advanced = next
            .complete(
                cc.request(RepositoryWorkspaceOperation::Exists("".into()))
                    .unwrap(),
                RepositoryWorkspaceResult::Exists(true),
                RepositoryWorkspaceMode::Archive,
                cc.current().entries().to_vec(),
            )
            .unwrap();
        assert!(!receipt.pending_realization(&advanced, &live));
    }

    fn realization() -> RepositoryWorkspaceRealization {
        let epoch = write(&six_archives(&epochs()()), &files());
        epoch.transcripts().unwrap()[1]
            .realize_successful_repository_for_seal(9)
            .unwrap()
    }

    #[test]
    fn locked_rust_tools_generation_requires_the_root_instance_and_exact_source() {
        use slug_bzlmod_v2::RepositoryMaterializationPathPolicy as Policy;
        use slug_bzlmod_v2::RepositoryMaterializationResult as Result;
        use slug_bzlmod_v2::RepositoryMaterializationSuccess as Success;

        let live = realization();
        let slot = live.reservation();
        let issued = Result::Success(Success::Immutable {
            generation_root: slot.display_root().as_path().to_owned(),
            observation_instance: slot.instance(),
            source_identity: live.source_identity().clone(),
            path_policy: Policy::GenerationRoot,
        });
        assert!(file_writer::generation_matches(&live, &issued));
        for index in 0..4 {
            let mut changed = issued.clone();
            let Result::Success(Success::Immutable {
                generation_root,
                observation_instance,
                source_identity,
                path_policy,
            }) = &mut changed
            else {
                unreachable!()
            };
            match index {
                0 => generation_root.push("."),
                1 => *observation_instance = PathObservationInstanceId::new(2),
                2 => *source_identity = "other".into(),
                _ => *path_policy = Policy::VerifiedSelectedRegistryArchive,
            }
            assert!(!file_writer::generation_matches(&live, &changed));
        }
        assert!(!file_writer::generation_matches(
            &live,
            &Result::Success(Success::Local)
        ));
    }

    #[test]
    fn locked_rust_tools_generation_requires_the_fresh_anchored_repo_read() {
        use slug_bzlmod_v2::NeedRepositoryEnvironmentNames;
        use slug_bzlmod_v2::RepositoryEnvironmentNameFrontier;
        use slug_workspace_v2::AnchoredResolvedPathObservationKey;
        use slug_workspace_v2::NeedPathObservations;

        let live = realization();
        let anchor = live.final_state().resolution_anchor().unwrap();
        let root = anchor.root();
        let key = |path: &str| {
            AnchoredResolvedPathObservationKey::new(anchor.clone(), root.as_path().join(path))
                .unwrap()
        };
        let missing = PathObservationDemand::new(
            anchor.namespace(),
            root.clone(),
            PathObservationOperation::Lstat,
        );
        let paths = NeedPathObservations::singleton(missing.clone());
        let read = key("REPO.bazel").prepare_file_read(paths.clone());
        let env = SourcePreparationNeeds::environment(
            NeedRepositoryEnvironmentNames::new(
                live.reservation().workspace().clone(),
                RepositoryEnvironmentNameFrontier::from_unsorted(["CC".into()]),
            )
            .unwrap(),
        );
        let mixed = |p| env.try_union(&SourcePreparationNeeds::path(p)).unwrap();
        let empty = PathObservationEpoch::empty();
        let check = |need: &SourcePreparationNeeds| {
            toolchain_frontier::verify_package_request(&live, &empty, 0, need).is_ok()
        };
        let need = mixed(read.clone());
        assert!(check(&need));
        assert!(!check(&env));
        assert!(!check(&SourcePreparationNeeds::path(read)));
        assert!(!check(&mixed(paths.clone())));
        assert!(!check(&mixed(
            key("BUILD.bazel").prepare_file_read(paths.clone())
        )));
        assert!(!check(&mixed(
            key("REPO.bazel").prepare_metadata_read(paths)
        )));
        let extra = SourcePreparationNeeds::repository_workspace_operation(Arc::new(offer(
            &six_archives(&epochs()()),
        )));
        assert!(!check(&need.try_union(&extra).unwrap()));
        let prior = PathObservationEpoch::new([(
            missing,
            PathObservationResult::Lstat(PathOperationResult::Missing),
        )])
        .unwrap();
        assert!(toolchain_frontier::verify_package_request(&live, &prior, 0, &need).is_err());
    }

    fn package_facts(
        live: &RepositoryWorkspaceRealization,
    ) -> [(PathObservationDemand, PathObservationResult); 6] {
        use PathObservationOperation::FileBytes;
        use PathObservationOperation::Lstat;
        use PathOperationResult::Missing;
        use PathOperationResult::Present;
        use slug_workspace_v2::PathLstat;
        use slug_workspace_v2::PathNodeKind::Directory;
        use slug_workspace_v2::PathNodeKind::RegularFile;
        let anchor = live.final_state().resolution_anchor().unwrap();
        let key = |name: &str, op| {
            PathObservationDemand::new(
                anchor.namespace(),
                if name.is_empty() {
                    anchor.root().clone()
                } else {
                    NormalizedAbsolutePath::new(anchor.root().as_path().join(name)).unwrap()
                },
                op,
            )
        };
        let stat = |kind, size, mode| {
            PathObservationResult::Lstat(Present(PathLstat::new(kind, size, 1, 2, 3, mode)))
        };
        let mode = i32::from(live.final_state().entry("").unwrap().mode());
        [
            (key("", Lstat), stat(Directory, 4096, mode)),
            (
                key("REPO.bazel", Lstat),
                PathObservationResult::Lstat(Missing),
            ),
            (
                key(".bazelignore", Lstat),
                PathObservationResult::Lstat(Missing),
            ),
            (key("BUILD.bazel", Lstat), stat(RegularFile, 5, 0o755)),
            (
                key("BUILD.bazel", FileBytes),
                PathObservationResult::FileBytes(Present(Arc::from(&b"build"[..]))),
            ),
            (key("bin", Lstat), stat(Directory, 4096, mode)),
        ]
    }

    #[test]
    fn locked_rust_tools_package_requires_each_fresh_anchored_read_then_glob_metadata() {
        use slug_workspace_v2::AnchoredResolvedPathObservationKey;
        use slug_workspace_v2::NeedPathObservations;
        let live = realization();
        let anchor = live.final_state().resolution_anchor().unwrap();
        let facts = package_facts(&live);
        for (index, (key, _)) in facts.iter().enumerate() {
            let epoch = PathObservationEpoch::new(facts[..index].iter().cloned()).unwrap();
            let missing = NeedPathObservations::singleton(key.clone());
            let name = [
                "REPO.bazel",
                "REPO.bazel",
                ".bazelignore",
                "BUILD.bazel",
                "BUILD.bazel",
                "bin",
            ][index];
            let route = AnchoredResolvedPathObservationKey::new(
                anchor.clone(),
                anchor.root().as_path().join(name),
            )
            .unwrap();
            let expected = match index {
                4 => missing,
                5 => route.prepare_metadata_read(missing),
                _ => route.prepare_file_read(missing),
            };
            assert_eq!(
                rust_package::next(&live, &epoch, index).unwrap(),
                Some(expected)
            );
            assert!(rust_package::next(&live, &epoch, index + 1).is_err());
            for future in &facts[index..] {
                let ahead =
                    PathObservationEpoch::new(facts[..index].iter().chain([future]).cloned())
                        .unwrap();
                assert!(rust_package::next(&live, &ahead, index).is_err());
            }
        }
    }

    #[test]
    fn locked_rust_tools_package_rejects_wrong_generation_absence_mode_size_and_body() {
        use PathOperationResult::Present;
        use slug_workspace_v2::PathLstat;
        use slug_workspace_v2::PathNodeKind::Directory;
        use slug_workspace_v2::PathNodeKind::RegularFile;
        use slug_workspace_v2::PathNodeKind::Symlink;
        let live = realization();
        let facts = package_facts(&live);
        let check = |rows: &[(PathObservationDemand, PathObservationResult)]| {
            let epoch = PathObservationEpoch::new(rows.iter().cloned()).unwrap();
            rust_package::next(&live, &epoch, 5).is_ok()
        };
        assert!(check(&facts[..5]));
        let stat = |kind, size, mode| {
            PathObservationResult::Lstat(Present(PathLstat::new(kind, size, 1, 2, 3, mode)))
        };
        for (index, changed) in [
            (0, stat(Symlink, 0, 0o755)),
            (1, stat(RegularFile, 0, 0o755)),
            (2, stat(Directory, 0, 0o755)),
            (3, stat(RegularFile, 5, 0o644)),
            (3, stat(RegularFile, 4, 0o755)),
            (3, stat(Symlink, 5, 0o755)),
            (
                4,
                PathObservationResult::FileBytes(Present(Arc::from(&b"Build"[..]))),
            ),
        ] {
            let mut rows = facts.clone();
            rows[index].1 = changed;
            assert!(!check(&rows[..5]));
        }
        for (index, (key, _)) in facts[..5].iter().enumerate() {
            let mut rows = facts.clone();
            rows[index].0 = PathObservationDemand::new(
                PathObservationNamespace::Materialization(PathObservationInstanceId::new(2)),
                key.path().clone(),
                key.operation(),
            );
            assert!(!check(&rows[..5]));
        }
    }

    fn glob_fixture(
        last: &str,
    ) -> (
        RepositoryWorkspaceRealization,
        slug_workspace_v2::PathDirectoryEntries,
    ) {
        use slug_bzlmod_v2::RepositoryWorkspaceEntry as Entry;
        use slug_bzlmod_v2::RepositoryWorkspaceNode as Node;
        use slug_workspace_v2::PathDirectoryEntries;
        use slug_workspace_v2::PathDirectoryEntry;
        use slug_workspace_v2::PathDirectoryEntryKind;
        use slug_workspace_v2::PathDirectoryName;
        let mut state = vec![Entry::new("bin".into(), 0o755, Node::Directory).unwrap()];
        let listing = PathDirectoryEntries::new(
            ["a", "b", "c", "d", "e", "f", "g", "h", "i", last].map(|name| {
                state.push(
                    Entry::new(
                        format!("bin/{name}").into(),
                        0o755,
                        Node::File(vec![1].into()),
                    )
                    .unwrap(),
                );
                PathDirectoryEntry::new(
                    PathDirectoryName::new(name).unwrap(),
                    PathDirectoryEntryKind::File,
                )
            }),
        );
        let epoch = write(&six_archives_with(&epochs()(), state), &files());
        let live = epoch.transcripts().unwrap()[1]
            .realize_successful_repository_for_seal(9)
            .unwrap();
        (live, listing)
    }

    #[test]
    fn locked_rust_tools_glob_requires_both_metadata_markers_and_a_bare_listing() {
        use PathObservationOperation::DirectoryEntries;
        use PathObservationOperation::Lstat;
        use PathOperationResult::Missing;
        use PathOperationResult::Present;
        use slug_workspace_v2::AnchoredResolvedPathObservationKey;
        use slug_workspace_v2::NeedPathObservations;
        let (live, listing) = glob_fixture("j");
        let anchor = live.final_state().resolution_anchor().unwrap();
        let path = |name: &str| anchor.root().as_path().join(name);
        let key = |name: &str, op| {
            PathObservationDemand::new(
                anchor.namespace(),
                NormalizedAbsolutePath::new(path(name)).unwrap(),
                op,
            )
        };
        let mut rows = package_facts(&live).to_vec();
        let missing = PathObservationResult::Lstat(Missing);
        for marker in ["bin/BUILD.bazel", "bin/BUILD"] {
            rows.push((key(marker, Lstat), missing.clone()));
        }
        rows.push((
            key("bin", DirectoryEntries),
            PathObservationResult::DirectoryEntries(Present(listing)),
        ));
        rows.push((key("lib", Lstat), missing));
        for index in 5..=9 {
            let epoch = |facts: &[(PathObservationDemand, PathObservationResult)]| {
                PathObservationEpoch::new(facts.iter().cloned()).unwrap()
            };
            let (demand, _) = &rows[index];
            let single = NeedPathObservations::singleton(demand.clone());
            let route =
                AnchoredResolvedPathObservationKey::new(anchor.clone(), demand.path().as_path())
                    .unwrap();
            let expected = if index == 8 {
                single
            } else {
                route.prepare_metadata_read(single)
            };
            assert_eq!(
                rust_package::next(&live, &epoch(&rows[..index]), index).unwrap(),
                Some(expected)
            );
            for future in &rows[index..] {
                let mut early = rows[..index].to_vec();
                early.push(future.clone());
                assert!(rust_package::next(&live, &epoch(&early), index).is_err());
            }
            if index < 9 {
                let mut wrong = rows[..=index].to_vec();
                wrong[index].1 = if index == 5 {
                    rows[3].1.clone()
                } else if index == 8 {
                    PathObservationResult::DirectoryEntries(Missing)
                } else {
                    rows[5].1.clone()
                };
                assert!(rust_package::next(&live, &epoch(&wrong), index + 1).is_err());
            }
        }
    }

    #[test]
    fn locked_rust_tools_glob_requires_the_complete_sealed_listing_and_no_matches() {
        use slug_workspace_v2::PathDirectoryEntries;
        use slug_workspace_v2::PathDirectoryEntry;
        use slug_workspace_v2::PathDirectoryEntryKind as Kind;
        use slug_workspace_v2::PathDirectoryName;
        let (live, listing) = glob_fixture("j");
        let state = live.final_state().entries();
        let check = |entries| rust_glob::BIN.matches(state, &PathDirectoryEntries::new(entries));
        let rows = listing.entries();
        assert!(check(rows.to_vec()));
        assert!(!check(rows[1..].to_vec()));
        let mut extra = rows.to_vec();
        extra.push(rows[9].clone());
        assert!(!check(extra));
        for (name, kind) in [
            ("b", Kind::File),
            ("z", Kind::File),
            ("a", Kind::Symlink),
            ("a", Kind::Unknown),
            ("a", Kind::Directory),
        ] {
            let mut altered = rows.to_vec();
            altered[0] = PathDirectoryEntry::new(PathDirectoryName::new(name).unwrap(), kind);
            assert!(!check(altered));
        }
        let (other, listing) = glob_fixture("j.so");
        assert!(!rust_glob::BIN.matches(other.final_state().entries(), &listing));
    }
}
