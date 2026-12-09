//! Share successful closed file-store proofs during one publication draft.
use super::row_backing_accounting::ArtifactBackingBits;
use super::row_backing_accounting::BackingWord;
use super::row_backing_accounting::RowBacking;
use super::row_backing_accounting::RowBackingKind;
use super::row_backing_accounting::source_artifact_visits;
use super::*;
use crate::AnalysisDepset;
use crate::AnalysisValueKind;
use crate::DepsetStorageCharge;
use crate::RunfilesSymlinkDepset;
use crate::depset::AccountedStorageEvent;
use crate::depset::FileStoreBacking;
use crate::providers::FileDepset;

#[derive(Clone, Copy)]
pub(in crate::published_value) enum FileStore<'a> {
    Files(&'a AnalysisDepset),
    Symlinks(&'a RunfilesSymlinkDepset),
    Names(&'a FileDepset),
}

pub(super) enum FileStoreBackingProof {
    LeafReads(usize),
    Row(RowBacking),
    Word(BackingWord),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum StoreKey {
    Files(usize),
    Symlinks(usize),
    Names(usize),
}

#[derive(Debug, allocative::Allocative)]
enum StoreGuard {
    Files(AnalysisDepset),
    Symlinks(RunfilesSymlinkDepset),
    Names(FileDepset),
}

impl FileStore<'_> {
    pub(in crate::published_value) fn identity(self) -> usize {
        match self {
            Self::Files(files) => files.storage_identity(),
            Self::Symlinks(symlinks) => symlinks.node_key().0,
            Self::Names(names) => names.node_key().0,
        }
    }

    pub(in crate::published_value) fn body_visits(self) -> u32 {
        match self {
            Self::Files(files) => files.file_body_visits(),
            Self::Symlinks(symlinks) => symlinks.file_body_visits(),
            Self::Names(names) => names.file_body_visits(),
        }
    }

    pub(super) fn visit_backings(
        self,
        visits: u32,
        include_source_names: bool,
        mut visit: impl FnMut(FileStoreBackingProof) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        // The full audit covers physical stores regardless of the logical
        // root. Partition only leaves held by this backing allocation.
        let leaves = match self {
            Self::Files(files) => files.local_leaves(),
            _ => &[],
        };
        let (artifacts, bits) = match leaves {
            [file] => RowBacking::artifact(file)?,
            _ => ([None, None, None], ArtifactBackingBits::default()),
        };
        let mut leaf_visits = artifacts
            .iter()
            .flatten()
            .map(|row| row.body.visits)
            .sum::<u32>()
            + bits.visits();
        if leaves.len() > 1 {
            visit(FileStoreBackingProof::LeafReads(leaves.len()))?;
            for value in leaves {
                if let Some(word) = RowBacking::derived_value_word(value) {
                    // Each audited position pays for the native header and
                    // artifact. The union checks each exact allocation.
                    leaf_visits = leaf_visits
                        .checked_add(word.0.visits())
                        .ok_or(PublishedValueError::Limit("file store leaf backing"))?;
                    visit(FileStoreBackingProof::Word(word))?;
                }
            }
        }
        let body = visits
            .checked_sub(leaf_visits)
            .ok_or(PublishedValueError::Invalid("file store leaf backing"))?;
        let backing = match self {
            Self::Files(files) => files.file_store_backing(body),
            Self::Symlinks(symlinks) => symlinks.file_store_backing(body),
            Self::Names(names) => names.file_store_backing(body),
        };
        let (store, word) = match backing {
            FileStoreBacking::Address => (
                Some(RowBacking::new(
                    self.identity(),
                    RowBackingKind::FileStore,
                    body,
                )),
                None,
            ),
            FileStoreBacking::Packed { ordinal, visits } => {
                (None, Some(RowBacking::file_store_word(ordinal, visits)))
            }
            FileStoreBacking::ConflictingVisits => {
                return Err(PublishedValueError::Invalid(
                    "native file store backing visits",
                ));
            }
        };
        for row in store.into_iter().chain(artifacts.into_iter().flatten()) {
            visit(FileStoreBackingProof::Row(row))?;
        }
        for word in bits
            .words(include_source_names)
            .into_iter()
            .chain([word])
            .flatten()
        {
            visit(FileStoreBackingProof::Word(word))?;
        }
        Ok(())
    }

    fn certify_body_visits(self, visits: u32) -> bool {
        match self {
            Self::Files(files) => files.certify_file_body_visits(visits),
            Self::Symlinks(symlinks) => symlinks.certify_file_body_visits(visits),
            Self::Names(names) => names.certify_file_body_visits(visits),
        }
    }

    fn key(self) -> StoreKey {
        match self {
            Self::Files(files) => StoreKey::Files(files.storage_identity()),
            Self::Symlinks(symlinks) => StoreKey::Symlinks(symlinks.node_key().0),
            Self::Names(names) => StoreKey::Names(names.node_key().0),
        }
    }

    fn guard(self) -> StoreGuard {
        match self {
            Self::Files(files) => StoreGuard::Files(files.clone()),
            Self::Symlinks(symlinks) => StoreGuard::Symlinks(symlinks.clone()),
            Self::Names(names) => StoreGuard::Names(names.clone()),
        }
    }
}

impl StoreGuard {
    fn shares_store_with(&self, store: FileStore<'_>) -> bool {
        match (self, store) {
            (Self::Files(prior), FileStore::Files(files)) => prior.shares_store_with(files),
            (Self::Symlinks(prior), FileStore::Symlinks(symlinks)) => {
                prior.shares_store_with(symlinks)
            }
            (Self::Names(prior), FileStore::Names(names)) => prior.shares_store_with(names),
            _ => false,
        }
    }

    fn store(&self) -> FileStore<'_> {
        match self {
            Self::Files(files) => FileStore::Files(files),
            Self::Symlinks(symlinks) => FileStore::Symlinks(symlinks),
            Self::Names(names) => FileStore::Names(names),
        }
    }
}

#[derive(Debug)]
struct StoreProof {
    guard: StoreGuard,
    shape: DepsetStorageCharge,
    relative_depth: usize,
    owner_admitted: bool,
    projected_leaf_arcs_admitted: bool,
}

#[derive(Debug, Default)]
pub(super) struct OwnerFileStores {
    proofs: fxhash::FxHashMap<StoreKey, StoreProof>,
    retained_count: usize,
    retained_visits: usize,
    pub(super) scratch_bytes: usize,
}

#[derive(Debug, allocative::Allocative)]
pub(super) struct AuditedFileStore {
    guard: StoreGuard,
    visits: u32,
}

impl AuditedFileStore {
    pub(super) fn visit_backings(
        &self,
        visit: impl FnMut(FileStoreBackingProof) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        // Owner certificates keep source name facts in their raw audit.
        self.guard.store().visit_backings(self.visits, false, visit)
    }
}

impl OwnerFileStores {
    fn admit_owner_body(&mut self, visits: usize) {
        if visits > 1 {
            self.retained_count += 1;
            self.retained_visits += visits - 1;
        }
    }
}

impl PublishedValueArenaBuilder {
    pub(super) fn charge_file_store_leaf_reads(
        &mut self,
        reads: usize,
    ) -> Result<(), PublishedValueError> {
        for _ in 0..reads {
            self.charge_visit()?;
        }
        Ok(())
    }

    pub(in crate::published_value) fn audit_inline_source_file_store(
        &mut self,
        files: &AnalysisDepset,
        depth: usize,
    ) -> Result<bool, PublishedValueError> {
        if self.strict_replayed_visits.is_none() {
            return Ok(false);
        }
        let Some((leaf, storage)) = files.inline_leaf_storage() else {
            return Ok(false);
        };
        let Some((_, label)) = leaf.source_artifact_backing() else {
            return Ok(false);
        };
        self.audit_file_store(FileStore::Files(files), depth, |builder| {
            // The inline layout has one checked leaf and an implicit successor.
            // Its full retained facts still contribute to the strict certificate.
            builder.charge_closure_visit()?;
            builder.observe_depth(depth.saturating_add(1))?;
            builder.charge_storage(DepsetStorageCharge {
                visits: 0,
                ..storage
            })?;
            builder.charge_bytes(std::mem::size_of::<crate::AnalysisValue>())?;
            super::super::native::charge_label_storage(builder, label)?;
            builder.record_strict_native_visits(
                storage.visits + source_artifact_visits(label) as usize,
            )?;
            Ok(true)
        })?;
        Ok(true)
    }

    pub(super) fn finish_audited_file_stores(
        &mut self,
    ) -> Result<(Box<[AuditedFileStore]>, usize), PublishedValueError> {
        let count = self.owner_file_stores.retained_count;
        let visits = self.owner_file_stores.retained_visits;
        if count == 0 {
            return Ok((Box::default(), 0));
        }
        // Pay the full hash-table scan, the exact retained guard array and
        // its transfer while the original proofs still own the stores.
        let work = 2 * self.owner_file_stores.proofs.capacity() + 1;
        for _ in 0..work {
            self.charge_closure_visit()?;
        }
        self.charge_bytes(count * std::mem::size_of::<AuditedFileStore>())?;
        let mut stores = Vec::with_capacity(count);
        for proof in std::mem::take(&mut self.owner_file_stores.proofs).into_values() {
            if proof.owner_admitted && proof.shape.visits > 1 {
                stores.push(AuditedFileStore {
                    guard: proof.guard,
                    visits: (proof.shape.visits - 1) as u32,
                });
            }
        }
        debug_assert_eq!(stores.len(), count);
        Ok((stores.into_boxed_slice(), visits))
    }

    pub(in crate::published_value) fn audit_file_store(
        &mut self,
        store: FileStore<'_>,
        depth: usize,
        audit: impl FnOnce(&mut Self) -> Result<bool, PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        if !self.owner_audit && self.strict_replayed_visits.is_none() {
            let before = self.direct_visits();
            if audit(self)? {
                self.certify_file_body(store, self.direct_visits() - before)?;
            }
            return Ok(());
        }
        let result = self.audit_shared_file_store(store, depth, audit);
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }

    pub(super) fn checked_file_store_depth(
        &mut self,
        files: &crate::AnalysisDepset,
    ) -> Result<Option<usize>, PublishedValueError> {
        self.charge_closure_visit()?;
        let store = FileStore::Files(files);
        let Some(proof) = self.owner_file_stores.proofs.get(&store.key()) else {
            return Ok(None);
        };
        if !proof.guard.shares_store_with(store) {
            return Err(PublishedValueError::Invalid("native file store guard"));
        }
        Ok(Some(proof.relative_depth))
    }

    pub(in crate::published_value) fn audit_projected_file_arc(
        &mut self,
        leaf: &AnalysisValue,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        if !self.source_artifact_rows.is_empty()
            && let Some((key, _)) = leaf.source_artifact_backing()
        {
            self.charge_closure_visit()?;
            // The exact address is guarded by the installed source row,
            // which paid the allocation before publishing this anchor.
            if self.source_artifact_rows.contains_key(&key) {
                return self.observe_depth(depth);
            }
        }
        self.audit_owner_projection_storage(leaf, depth, |_| Ok(()))
    }

    fn audit_file_store_leaf_arcs(
        &mut self,
        files: &AnalysisDepset,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        let audit_leaf = |builder: &mut Self, value: &AnalysisValue| {
            if value.original_origin().is_some()
                || !matches!(value.kind(), AnalysisValueKind::Artifact(_))
            {
                return Err(PublishedValueError::Invalid(
                    "projected file store leaf proof",
                ));
            }
            // The closed store already paid each inline handle and full
            // artifact body. Only the owning AnalysisValue Arc is missing.
            builder.audit_projected_file_arc(value, depth.saturating_add(1))
        };
        self.charge_closure_visit()?;
        if let Some(leaf) = files.inline_leaf() {
            return audit_leaf(self, leaf);
        }
        files.visit_storage_accounted(|event| match event {
            AccountedStorageEvent::Charge {
                retained,
                extra_work,
            } => {
                for _ in 0..retained.visits.saturating_add(extra_work) {
                    self.charge_closure_visit()?;
                }
                if retained.bytes != 0 {
                    // Each first discovery can grow the owning memo and pending
                    // stack. Cover their buckets, controls and overlapping growth.
                    let scratch = 40 * std::mem::size_of::<usize>();
                    self.producer_scratch().charge_bytes(scratch)?;
                    self.owner_file_stores.scratch_bytes += scratch;
                }
                Ok(())
            }
            AccountedStorageEvent::Node { .. } => Ok(()),
            AccountedStorageEvent::Value { value, .. } => audit_leaf(self, value),
        })
    }

    /// Audit the whole physical store first, including hidden rows. The audit
    /// returns false when a leaf requires an occurrence-sensitive audit.
    fn audit_shared_file_store(
        &mut self,
        store: FileStore<'_>,
        depth: usize,
        audit: impl FnOnce(&mut Self) -> Result<bool, PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        self.charge_closure_visit()?;
        let key = store.key();
        let projected = self.owner_projection_active();
        if let Some(proof) = self.owner_file_stores.proofs.get(&key) {
            if !proof.guard.shares_store_with(store) {
                return Err(PublishedValueError::Invalid("native file store guard"));
            }
            let shape = proof.shape;
            let owner_admitted = proof.owner_admitted;
            let projected_files = match store {
                FileStore::Files(files) if projected && !proof.projected_leaf_arcs_admitted => {
                    Some(files)
                }
                _ => None,
            };
            self.observe_depth(depth.saturating_add(proof.relative_depth))?;
            if let Some(files) = projected_files {
                self.audit_file_store_leaf_arcs(files, depth)?;
            }
            if self.owner_audit && owner_admitted {
                self.charge_visit()?;
            } else if self.owner_audit {
                // Replay the owner body facts on its first admission, even
                // when a preceding strict factory already paid for storage.
                self.charge_storage(shape)?;
                self.charge_closure_visit()?;
                self.owner_file_stores
                    .proofs
                    .get_mut(&key)
                    .unwrap()
                    .owner_admitted = true;
                self.owner_file_stores.admit_owner_body(shape.visits);
            } else {
                self.charge_storage(DepsetStorageCharge { visits: 0, ..shape })?;
                self.record_strict_native_visits(shape.visits)?;
                if store.body_visits() as usize != shape.visits - 1 {
                    self.certify_file_body(store, shape.visits)?;
                }
            }
            if projected_files.is_some() {
                self.charge_closure_visit()?;
                self.owner_file_stores
                    .proofs
                    .get_mut(&key)
                    .unwrap()
                    .projected_leaf_arcs_admitted = true;
            }
            return Ok(());
        }

        let before = (
            self.owner_nodes,
            self.owner_edges,
            self.native_audit_facts(),
        );
        let outer_depth = std::mem::replace(&mut self.maximum_depth, 0);
        let audited = audit(self);
        let observed = self.maximum_depth;
        self.maximum_depth = outer_depth.max(observed);
        if !audited? {
            return Ok(());
        }
        let shape = DepsetStorageCharge {
            nodes: self.owner_nodes - before.0,
            edges: self.owner_edges - before.1,
            visits: self.native_audit_facts() - before.2,
            // The first audit has paid for the immutable store and its leaves.
            // The guard keeps that allocation live in this draft. Callers
            // account for their enclosing wrappers separately.
            bytes: 0,
        };
        if !self.owner_audit {
            self.certify_file_body(store, shape.visits)?;
        }

        self.charge_closure_visit()?;
        let proofs = &self.owner_file_stores.proofs;
        if proofs.len() == proofs.capacity() {
            // Pay the new table while the old allocation and its guards live.
            let buckets = ((proofs.len() + 1) * 4).next_power_of_two().max(4);
            let bytes = buckets * (std::mem::size_of::<(StoreKey, StoreProof)>() + 1) + 32;
            self.producer_scratch().charge_bytes(bytes)?;
            self.owner_file_stores.scratch_bytes += bytes;
            self.owner_file_stores.proofs.reserve(1);
        }
        let prior = self.owner_file_stores.proofs.insert(
            key,
            StoreProof {
                guard: store.guard(),
                shape,
                relative_depth: observed - depth,
                owner_admitted: self.owner_audit,
                projected_leaf_arcs_admitted: matches!(store, FileStore::Files(_)) && projected,
            },
        );
        debug_assert!(prior.is_none());
        if self.owner_audit {
            self.owner_file_stores.admit_owner_body(shape.visits);
        }
        Ok(())
    }

    fn certify_file_body(
        &mut self,
        store: FileStore<'_>,
        visits: usize,
    ) -> Result<(), PublishedValueError> {
        // Each certificate includes its own store reference. The sealed table
        // may reuse only the remaining body visits.
        self.charge_closure_visit()?;
        let body = (visits - 1) as u32;
        if store.body_visits() != body && !store.certify_body_visits(body) {
            self.failed_budget = true;
            return Err(PublishedValueError::Invalid(
                "native file store certificate",
            ));
        }
        if let FileStore::Files(files) = store
            && let Some(leaf) = files.inline_leaf()
            && let Some((_, label)) = leaf.source_artifact_backing()
            && body == source_artifact_visits(label) + 1
        {
            // Certify the single store record along with the guarded File's
            // facts. A compact source row can retain this ordinal.
            let _ = files.file_store_backing(1);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AnalysisArtifact;
    use crate::DefaultInfo;
    use crate::DepsetOrder;
    use crate::ProviderValue;

    fn files() -> AnalysisDepset {
        AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(AnalysisArtifact::Source(
                slug_identity_v2::CanonicalLabel::parse("@@//pkg:source").unwrap(),
            ))],
            Vec::new(),
        )
        .unwrap()
    }

    #[test]
    fn packed_file_store_weight_is_fixed_by_the_guarded_allocation() {
        let shared = files();
        let separate = files();
        let FileStoreBacking::Packed { ordinal, visits: 3 } = shared.file_store_backing(3) else {
            panic!("the first File-store proof should pack");
        };
        assert!(matches!(
            shared.clone().file_store_backing(3),
            FileStoreBacking::Packed { ordinal: repeated, visits: 3 } if repeated == ordinal
        ));
        assert!(matches!(
            shared.file_store_backing(1),
            FileStoreBacking::ConflictingVisits
        ));
        assert!(matches!(
            separate.file_store_backing(256),
            FileStoreBacking::Address
        ));
        assert!(matches!(
            separate.file_store_backing(3),
            FileStoreBacking::Address
        ));
    }

    #[test]
    fn inline_source_proof_preserves_general_store_audit_shape() {
        for label in ["@@//:source", "@@//pkg:source", "@@dep//deep/pkg:source"] {
            let label = slug_identity_v2::CanonicalLabel::parse(label).unwrap();
            let file = AnalysisValue::artifact(AnalysisArtifact::Source(label));
            let files = AnalysisDepset::new(DepsetOrder::Default, vec![file], vec![]).unwrap();
            let mut general = PublishedValueArenaBuilder::new();
            let audited = general
                .strict_pure_certificate(|builder| {
                    super::super::super::native::files(builder, &files, 1)
                })
                .unwrap();
            let mut inline = PublishedValueArenaBuilder::new();
            let certified = inline
                .strict_pure_certificate(|builder| {
                    assert!(builder.audit_inline_source_file_store(&files, 1)?);
                    Ok(())
                })
                .unwrap();
            assert_eq!(audited.visits(), certified.visits());
            assert_eq!(audited.ordinary_depth(), certified.ordinary_depth());
            let expected = general.local_shape();
            let actual = inline.local_shape();
            assert!(actual.visits < expected.visits);
            assert_eq!(actual.nodes, expected.nodes);
            assert_eq!(actual.edges, expected.edges);
            assert_eq!(actual.bytes, expected.bytes);
            assert_eq!(actual.depth, expected.depth);
            assert_eq!(
                inline.checked_file_store_depth(&files).unwrap(),
                general.checked_file_store_depth(&files).unwrap(),
            );
        }
    }

    #[test]
    fn strict_file_store_reuses_only_a_local_exact_source_anchor() {
        let label = slug_identity_v2::CanonicalLabel::parse("@@//pkg:source").unwrap();
        let source = AnalysisValue::artifact(AnalysisArtifact::Source(label.clone()));
        let make = |file| AnalysisDepset::new(DepsetOrder::Default, vec![file], vec![]).unwrap();
        let shared = make(source.clone());
        let distinct = make(AnalysisValue::artifact(AnalysisArtifact::Source(label)));

        let audit = |anchor: bool, files: &AnalysisDepset| {
            let mut b = PublishedValueArenaBuilder::new();
            if anchor {
                let row = b.reserve().unwrap();
                b.set_source_artifact(row, &source).unwrap();
            }
            let before = b.local_shape();
            let atom = b.depset_atom_borrowed(files).unwrap();
            let after = b.local_shape();
            (
                atom.retained_visits(),
                atom.ordinary_depth(),
                after.edges - before.edges,
                after.visits - before.visits,
            )
        };
        let (facts, depth, edges, work) = audit(false, &shared);
        assert_eq!(audit(true, &shared), (facts, depth, edges, work - 4));
        assert_eq!(audit(true, &distinct), (facts, depth, edges, work + 1));
        assert_eq!(shared.file_body_visits(), distinct.file_body_visits());
    }

    #[test]
    fn owner_provider_references_pay_the_shared_file_body_once() {
        let files = files();
        let default = DefaultInfo::from_files(files.clone()).unwrap();
        let provider = ProviderValue::DefaultInfo(default.clone());
        let mut b = PublishedValueArenaBuilder::new();
        b.audit_owner_provider_value(&provider).unwrap();
        let first = b.owner_draft_shape();
        let paid = b.charged_visits();
        b.audit_owner_files_to_run(default.files_to_run()).unwrap();
        let repeated = b.owner_draft_shape();
        assert_eq!(repeated.visits, first.visits + 2);
        assert_eq!(repeated.nodes, first.nodes);
        assert_eq!(b.charged_visits(), paid + 3);
        assert!(b.owner_file_stores.scratch_bytes > 0);

        let separate = DefaultInfo::from_files(self::files()).unwrap();
        assert_eq!(files.to_list(), separate.files().to_list());
        assert!(!files.shares_store_with(separate.files()));
        b.audit_owner_files_to_run(separate.files_to_run()).unwrap();
        let distinct = b.owner_draft_shape();
        assert!(distinct.nodes > repeated.nodes);
        assert!(distinct.visits > repeated.visits + 2);

        let strict = b.provider_value_atom_borrowed(&provider).unwrap();
        let fresh = PublishedValueArenaBuilder::new()
            .provider_value_atom_borrowed(&provider)
            .unwrap();
        assert_eq!(strict.retained_visits(), fresh.retained_visits());
    }

    #[test]
    fn projected_store_promotes_exact_leaf_arcs_without_replaying_body_facts() {
        let raw = files();
        let source = files().to_list().pop().unwrap();
        assert!(!source.shares_storage_with(raw.inline_leaf().unwrap()));
        let mut producer = PublishedValueArenaBuilder::new();
        let leaf = producer.reserve().unwrap();
        producer.set_source_artifact(leaf, &source).unwrap();
        producer
            .set_original_slot(leaf, PublishedRootSlot(0))
            .unwrap();
        let root = producer.reserve().unwrap();
        producer
            .set_depset(
                root,
                raw.order(),
                raw.element_type(),
                raw.depth(),
                raw.occurrence(),
                &[PublishedDepsetInput::direct(PublishedEdge::Local(leaf))],
            )
            .unwrap();
        producer
            .set_original_slot(root, PublishedRootSlot(1))
            .unwrap();
        let arena = super::super::import_accounting::tests::finish(producer).unwrap();
        let projected = AnalysisValue::with_original_origin(
            AnalysisValue::depset(raw.clone()),
            arena.value(root).unwrap(),
        )
        .unwrap();

        let store = FileStore::Files(&raw).key();
        let promote = |b: &mut PublishedValueArenaBuilder| {
            b.with_owner_projection_origin(projected.original_origin().unwrap(), |b| {
                native::files(b, &raw, 1)
            })
            .unwrap();
        };
        for strict in [false, true] {
            let mut b = PublishedValueArenaBuilder::new();
            b.import(arena.clone()).unwrap();
            if strict {
                b.strict_pure_certificate(|b| native::files(b, &raw, 1))
                    .unwrap();
            } else {
                b.owner_audit = true;
                native::files(&mut b, &raw, 1).unwrap();
            }
            b.owner_audit = true;
            let proof = &b.owner_file_stores.proofs[&store];
            let visits = if strict { proof.shape.visits } else { 1 };
            assert!(!proof.projected_leaf_arcs_admitted);
            let before = b.owner_draft_shape();
            promote(&mut b);
            let after = b.owner_draft_shape();
            assert!(b.owner_file_stores.proofs[&store].projected_leaf_arcs_admitted);
            assert_eq!(
                after.bytes - before.bytes,
                AnalysisValue::storage_allocation_bytes()
            );
            assert_eq!(after.visits - before.visits, visits);
            promote(&mut b);
            let repeated = b.owner_draft_shape();
            assert_eq!(repeated.bytes, after.bytes);
            assert_eq!(repeated.visits - after.visits, 1);
        }
    }

    #[test]
    fn owner_file_store_hit_rechecks_ordinary_depth() {
        let value = AnalysisValue::depset(files());
        let mut b = PublishedValueArenaBuilder::new();
        b.audit_owner_native(&value).unwrap();
        assert_eq!(b.owner_file_stores.proofs.len(), 1);
        b.owner_audit = true;
        native::audit(&mut b, &value, DEPTH_LIMIT - 2).unwrap();
        assert_eq!(b.maximum_depth, DEPTH_LIMIT);
        assert_eq!(
            native::audit(&mut b, &value, DEPTH_LIMIT - 1),
            Err(PublishedValueError::Limit("depth"))
        );
        assert!(b.failed_budget);
    }

    #[test]
    fn strict_factory_replays_facts_and_reuses_paid_store_bytes() {
        let files = DefaultInfo::from_files(files())
            .unwrap()
            .into_files_to_run();
        let mut b = PublishedValueArenaBuilder::new();
        let first = b.files_to_run_atom_borrowed(&files).unwrap();
        let first_shape = b.owner_draft_shape();
        let paid = b.charged_visits();
        let second = b.files_to_run_atom_borrowed(&files).unwrap();
        let second_shape = b.owner_draft_shape();

        assert_eq!(first.retained_visits(), second.retained_visits());
        assert_eq!(first.ordinary_depth(), second.ordinary_depth());
        assert_eq!(second_shape.nodes, first_shape.nodes * 2);
        assert_eq!(second_shape.edges, first_shape.edges * 2);
        let wrapper_bytes = std::mem::size_of::<NativeCertificate>();
        assert!(first_shape.bytes > wrapper_bytes);
        assert_eq!(second_shape.bytes - first_shape.bytes, wrapper_bytes);
        assert_eq!(b.charged_visits() - paid, 2); // Wrapper and proof lookup.

        b.audit_owner_files_to_run(&files).unwrap();
        let retained = b.owner_draft_shape();
        assert_eq!(
            retained.visits - second_shape.visits,
            first.retained_visits()
        );
        assert_eq!(retained.bytes, second_shape.bytes);
        b.audit_owner_files_to_run(&files).unwrap();
        assert_eq!(b.owner_draft_shape().visits - retained.visits, 2);

        let distinct = DefaultInfo::from_files(self::files())
            .unwrap()
            .into_files_to_run();
        b.files_to_run_atom_borrowed(&distinct).unwrap();
        assert_eq!(
            b.owner_draft_shape().bytes - retained.bytes,
            first_shape.bytes
        );
    }

    #[test]
    fn owner_file_store_with_an_original_leaf_keeps_the_import_route() {
        let plain = files().to_list().pop().unwrap();
        let mut producer = PublishedValueArenaBuilder::new();
        let id = producer.reserve().unwrap();
        let atom = producer.native_atom_borrowed(&plain).unwrap();
        producer.set_node(id, PublishedNode::Native(atom)).unwrap();
        producer
            .set_original_slot(id, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let arena = super::super::import_accounting::tests::finish(producer).unwrap();
        let leaf = AnalysisValue::with_original_origin(plain, arena.value(id).unwrap()).unwrap();
        let value = AnalysisValue::depset(
            AnalysisDepset::new(DepsetOrder::Default, vec![leaf], Vec::new()).unwrap(),
        );
        let mut b = PublishedValueArenaBuilder::new();
        for _ in 0..2 {
            b.audit_owner_native(&value).unwrap();
            assert!(b.owner_file_stores.proofs.is_empty());
            assert_eq!(b.imports().len(), 1);
            assert_eq!(b.imports()[0].identity(), arena.identity());
        }
    }
}
