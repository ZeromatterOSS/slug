//! Borrowed owner audits share successful closed file-store proofs.
use super::*;
use crate::AnalysisDepset;
use crate::RunfilesSymlinkDepset;
use crate::providers::FileDepset;

#[derive(Clone, Copy)]
pub(in crate::published_value) enum FileStore<'a> {
    Files(&'a AnalysisDepset),
    Symlinks(&'a RunfilesSymlinkDepset),
    Names(&'a FileDepset),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum StoreKey {
    Files(usize),
    Symlinks(usize),
    Names(usize),
}

#[derive(Debug)]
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
}

#[derive(Debug)]
struct StoreProof {
    guard: StoreGuard,
    relative_depth: usize,
}

#[derive(Debug, Default)]
pub(super) struct OwnerFileStores {
    proofs: fxhash::FxHashMap<StoreKey, StoreProof>,
    pub(super) scratch_bytes: usize,
}

impl PublishedValueArenaBuilder {
    pub(in crate::published_value) fn audit_file_store(
        &mut self,
        store: FileStore<'_>,
        depth: usize,
        audit: impl FnOnce(&mut Self) -> Result<bool, PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        if self.owner_audit {
            return self.audit_owner_file_store(store, depth, audit);
        }
        let before = self.visits;
        if audit(self)? {
            // The full strict contribution includes the incoming reference.
            // That one visit still belongs to each individual occurrence.
            let visits = (self.visits - before - 1) as u32;
            self.charge_closure_visit()?;
            if store.body_visits() != visits && !store.certify_body_visits(visits) {
                self.failed_budget = true;
                return Err(PublishedValueError::Invalid(
                    "native file store certificate",
                ));
            }
        }
        Ok(())
    }

    /// Audit the whole physical store first, including hidden rows. The audit
    /// returns false when a leaf requires an occurrence-sensitive audit.
    pub(in crate::published_value) fn audit_owner_file_store(
        &mut self,
        store: FileStore<'_>,
        depth: usize,
        audit: impl FnOnce(&mut Self) -> Result<bool, PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        let result = (|| {
            self.charge_closure_visit()?;
            let key = store.key();
            if let Some(proof) = self.owner_file_stores.proofs.get(&key) {
                if !proof.guard.shares_store_with(store) {
                    return Err(PublishedValueError::Invalid("owner file store guard"));
                }
                let depth = depth.saturating_add(proof.relative_depth);
                self.charge_visit()?;
                return self.observe_depth(depth);
            }

            let outer_depth = std::mem::replace(&mut self.maximum_depth, 0);
            let audited = audit(self);
            let observed = self.maximum_depth;
            self.maximum_depth = outer_depth.max(observed);
            if !audited? {
                return Ok(());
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
                    relative_depth: observed - depth,
                },
            );
            debug_assert!(prior.is_none());
            Ok(())
        })();
        if result.is_err() {
            self.failed_budget = true;
        }
        result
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
    fn owner_provider_references_pay_the_shared_file_body_once() {
        let files = files();
        let default = DefaultInfo::from_files(files.clone()).unwrap();
        let provider = ProviderValue::DefaultInfo(default.clone());
        let mut b = PublishedValueArenaBuilder::new();
        b.audit_owner_provider_value(&provider).unwrap();
        let first = b.owner_draft_shape();
        let paid = b.charged_visits();
        b.audit_owner_files_to_run(&default.files_to_run).unwrap();
        let repeated = b.owner_draft_shape();
        assert_eq!(repeated.visits, first.visits + 2);
        assert_eq!(repeated.nodes, first.nodes);
        assert_eq!(b.charged_visits(), paid + 3);
        assert!(b.owner_file_stores.scratch_bytes > 0);

        let separate = DefaultInfo::from_files(self::files()).unwrap();
        assert_eq!(files.to_list(), separate.files().to_list());
        assert!(!files.shares_store_with(separate.files()));
        b.audit_owner_files_to_run(&separate.files_to_run).unwrap();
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
