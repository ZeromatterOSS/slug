//! Ordered artifact depset DAGs from the request's retained provider fields.
use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::ActionOutputMetadata;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
#[cfg(test)]
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_identity_v2::CanonicalLabel;
use slug_query_v2::receipt::GraphReceiptDigest;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptLimits;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::WrittenGraphValue;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::CqueryReceiptFailure;
use super::CqueryReceiptProgress;
use super::CqueryReceiptSection;
use super::ReceiptConfigurations;
use super::ReceiptResult;
use super::Written;
use super::label_components;
use super::super::file_depset_graph::FileOccurrenceOrdinals;
use super::super::file_depset_graph::NativeFileSlot;
use super::super::file_depset_graph::file_occurrence_ordinal;
use super::super::file_depset_graph::native_file_slot;
#[path = "artifact_text_atoms.rs"]
mod text_atoms;
use text_atoms::TextAtoms;
use text_atoms::TextFrame;

pub(super) const SECTION: &str = "provider_artifact_depsets";
const MAX_HEIGHT: usize = 128;
const MAX_SCRATCH: usize = 2 << 20;
pub(super) const MAX_WORK: usize = 262_144;
pub(super) const MAX_ENCODED_VISITS: usize = 220_000;
pub(super) const MAX_ENCODED_BYTES: usize = 6 << 20;
// Tags 3 and 4 used literal lengths. Each new tag uses receipt-local atoms.
const SINGLETON_SOURCE_FRAME: u16 = 5;
const STRUCTURAL_FRAME: u16 = 6;
const LABEL_PREFERENCE: [bool; 4] = [true, true, false, true];
const DERIVED_PREFERENCE: [bool; 6] = [true, true, false, true, true, false];
#[derive(Clone, Copy)]
#[repr(u8)]
enum Definition {
    Structural,
    Empty,
    SingletonSource,
}

#[derive(Clone, Copy)]
struct Proof {
    occurrence: u32,
    // Zero means this node is being scanned; successful heights are 1..=128.
    height: u8,
    // None is possible only for an ordinary, wide direct-only row.
    native_leaves: Option<bool>,
    definition: Definition,
    selected_source: bool,
}

const _: () = assert!(MAX_HEIGHT <= u8::MAX as usize && std::mem::size_of::<Proof>() == 8);

type Nodes = SmallMap<AnalysisDepsetNodeIdentity, Proof>;

/// The unspent part of the artifact registry's fixed proof allowance.
pub(super) struct SealedArtifactWork(usize);

impl SealedArtifactWork {
    pub(super) fn remaining(&self) -> usize {
        self.0
    }

    pub(super) fn into_remaining(self) -> usize {
        self.0
    }
}

/// Read-only coordinates of completed definitions from selected source rows.
pub(super) struct SealedSourceArtifacts(Nodes, Option<SelectedSourceIndex>);

pub(super) const SOURCE_FILE_BATCH: usize = u8::BITS as usize;
const SOURCE_FILE_BUCKETS: usize = 256;
const SOURCE_FILE_BUCKET_BITS: u32 = SOURCE_FILE_BUCKETS.trailing_zeros();
const SOURCE_FILE_HASH_SHIFT: u32 = u32::BITS - SOURCE_FILE_BUCKET_BITS;

fn selected_source(proof: &Proof) -> bool {
    proof.height != 0 && proof.selected_source
}

// The seal pass records each selected definition exactly once in Artifact
// ordinal order. Preparing the lookup changes only the second word, from
// its canonical stored hash to the preceding entry in the bucket.
struct SelectedSourceIndex {
    rows: Vec<[u32; 2]>,
    heads: Vec<u32>,
}

impl SelectedSourceIndex {
    fn storage_bytes(rows: usize) -> Option<usize> {
        rows.checked_mul(std::mem::size_of::<[u32; 2]>())?
            .checked_add(SOURCE_FILE_BUCKETS * std::mem::size_of::<u32>())?
            .checked_add(2 * std::mem::size_of::<Option<Self>>())
    }

    fn reserve(count: usize, available: usize) -> Option<Self> {
        if count == 0 || Self::storage_bytes(count)? > available {
            return None;
        }
        let mut rows = Vec::new();
        let mut heads = Vec::new();
        rows.try_reserve_exact(count).ok()?;
        heads.try_reserve_exact(SOURCE_FILE_BUCKETS).ok()?;
        (rows.capacity() == count && heads.capacity() == SOURCE_FILE_BUCKETS)
            .then_some(Self { rows, heads })
    }

    fn mark_sealed(&mut self, id: u32, hash: u32) -> Option<()> {
        if self.rows.len() == self.rows.capacity() {
            return None;
        }
        self.rows.push([id, hash]);
        Some(())
    }

    fn prepare(&mut self, work: &mut usize) -> Result<(), PublishedValueError> {
        if !self.heads.is_empty() {
            return Ok(());
        }
        // Pay setup from the paired receipt's work balance, independently
        // of the remaining Artifact work lent to Source.
        *work = work.checked_sub(SOURCE_FILE_BUCKETS + self.rows.len()).ok_or(
            PublishedValueError::Limit("receipt selected Source File index setup"),
        )?;
        self.heads.resize(SOURCE_FILE_BUCKETS, 0);
        for (index, [_, link]) in self.rows.iter_mut().enumerate() {
            let bucket = (*link >> SOURCE_FILE_HASH_SHIFT) as usize;
            *link = std::mem::replace(&mut self.heads[bucket], index as u32 + 1);
        }
        Ok(())
    }

    fn find(
        &self,
        nodes: &Nodes,
        key: &AnalysisDepsetNodeIdentity,
        charge: &mut impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<u32>, PublishedValueError> {
        const INVALID: PublishedValueError =
            PublishedValueError::Invalid("receipt selected Source File index");
        charge(1)?;
        let hash = Hashed::new(key).hash();
        let mut link = self.heads[(hash.get() >> SOURCE_FILE_HASH_SHIFT) as usize];
        while let Some(index) = link.checked_sub(1) {
            charge(1)?;
            let &[id, next] = self.rows.get(index as usize).ok_or(INVALID)?;
            let (candidate, proof) = nodes.get_index(id as usize).ok_or(INVALID)?;
            if !selected_source(proof) {
                return Err(INVALID);
            }
            if candidate == key {
                return Ok(Some(id));
            }
            link = next;
        }
        Ok(None)
    }
}

impl SealedSourceArtifacts {
    pub(super) fn selected_index_bytes(&self) -> usize {
        self.1.as_ref().map_or(0, |index| {
            SelectedSourceIndex::storage_bytes(index.rows.capacity())
                .expect("admitted selected Source File index")
        })
    }

    pub(super) fn selected_source_ids_for_pair(
        &mut self,
        roots: &[AnalysisDepsetNodeIdentity],
        work: &mut usize,
    ) -> Result<[Option<u32>; SOURCE_FILE_BATCH], PublishedValueError> {
        if roots.len() > SOURCE_FILE_BATCH {
            return Err(PublishedValueError::Limit("receipt selected Source File batch"));
        }
        let mut found = [None; SOURCE_FILE_BATCH];
        if roots.is_empty() {
            return Ok(found);
        }
        let index = self.1.as_mut().ok_or(PublishedValueError::Limit(
            "receipt selected Source File index storage",
        ))?;
        index.prepare(work)?;
        let mut charge = |amount| {
            *work = work.checked_sub(amount).ok_or(PublishedValueError::Limit(
                "receipt selected Source File work",
            ))?;
            Ok(())
        };
        for (root, found) in roots.iter().zip(&mut found) {
            *found = index.find(&self.0, root, &mut charge)?;
        }
        Ok(found)
    }

    /// The caller prepays one row access and exact retained-node identity check.
    pub(super) fn committed_root_at(&self, id: u32, root: &AnalysisDepset) -> Option<[u32; 2]> {
        let (key, proof) = self.0.get_index(id as usize)?;
        (proof.height != 0 && key == &root.node_identity()).then_some([id, proof.occurrence])
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn compile_data_donor(
        &self,
        root: &AnalysisDepset,
        charge: &mut impl FnMut(usize) -> Result<(), slug_build_api_v2::published_value::PublishedValueError>,
    ) -> Result<Option<[usize; 3]>, slug_build_api_v2::published_value::PublishedValueError> {
        use slug_build_api_v2::published_value::PublishedValueError;

        let key = starlark_map::Hashed::new(root.node_identity());
        let index = self.0.find_hashed_bounded(
            key.hash(),
            |candidate| Ok(candidate == key.key()),
            &mut |work, _| charge(work),
        ).map_err(|error| match error {
            BoundedMapError::Operation(error) => error,
            _ => PublishedValueError::Invalid("compile_data artifact definition index"),
        })?;
        let Some(index) = index else {
            return Ok(None);
        };
        let (_, proof) = self.0.get_index(index).expect("completed artifact definition");
        if proof.height == 0 {
            return Err(PublishedValueError::Invalid("unfinished compile_data artifact definition"));
        }
        // 0 is an ordinary definition with deferred native provenance.
        let native = proof.native_leaves.map_or(0, |native| 1 + usize::from(native));
        Ok(Some([index, proof.occurrence as usize, native]))
    }

    /// Reuse a sealed definition with proved native File provenance.
    pub(super) fn native_id(&self, root: &AnalysisDepset) -> Option<u32> {
        self.native_definition(root).map(|(id, _)| id)
    }

    pub(super) fn native_default_empty_id(&self, root: &AnalysisDepset) -> Option<u32> {
        let (id, proof) = self.native_definition(root)?;
        (root.order() == DepsetOrder::Default && matches!(proof.definition, Definition::Empty))
            .then_some(id)
    }

    fn native_definition(&self, root: &AnalysisDepset) -> Option<(u32, &Proof)> {
        let (index, _, proof) = self.0.get_full(&root.node_identity())?;
        (proof.height != 0 && proof.native_leaves == Some(true)).then_some((index as u32, proof))
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
    pub(super) fn selected_source_with_work(
        &self,
        root: &AnalysisDepset,
        mut charge: impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<bool, PublishedValueError> {
        let key = root.node_identity();
        let hash = starlark_map::Hashed::new(&key).hash();
        let found = self
            .0
            .find_hashed_bounded(
                hash,
                |candidate| Ok(candidate == &key),
                &mut |work, _| charge(work),
            )
            .map_err(|error| match error {
                BoundedMapError::Operation(error) => error,
                _ => PublishedValueError::Invalid("receipt selected source map"),
            })?;
        Ok(found
            .and_then(|index| self.0.get_index(index))
            .is_some_and(|(_, proof)| selected_source(proof)))
    }

    pub(super) fn selected_id(&self, root: &AnalysisDepset) -> Option<u32> {
        let (index, _, proof) = self.0.get_full(&root.node_identity())?;
        selected_source(proof).then_some(index as u32)
    }

    /// Resolve ordered File roots against completed selected Source definitions.
    /// The caller pays setup, every inspected row, and each candidate comparison.
    pub(super) fn selected_source_ids_with_work(
        &self,
        roots: &[AnalysisDepsetNodeIdentity],
        mut charge: impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<[Option<u32>; SOURCE_FILE_BATCH], PublishedValueError> {
        if roots.len() > SOURCE_FILE_BATCH {
            return Err(PublishedValueError::Limit("receipt selected Source File batch"));
        }
        let mut found = [None; SOURCE_FILE_BATCH];
        if roots.is_empty() {
            return Ok(found);
        }
        charge(SOURCE_FILE_BUCKETS + roots.len())?;
        let mut masks = [0u8; SOURCE_FILE_BUCKETS];
        let mut hashes = [None; SOURCE_FILE_BATCH];
        let mut pending = u8::MAX >> (SOURCE_FILE_BATCH - roots.len());
        for (slot, root) in roots.iter().enumerate() {
            let hash = Hashed::new(root).hash();
            hashes[slot] = Some(hash);
            masks[(hash.get() >> SOURCE_FILE_HASH_SHIFT) as usize] |= 1 << slot;
        }
        for (id, (key, proof)) in self.0.iter_hashed().enumerate() {
            charge(1)?;
            if !selected_source(proof) {
                continue;
            }
            let hash = key.hash();
            let bucket = (hash.get() >> SOURCE_FILE_HASH_SHIFT) as usize;
            let mut candidates = masks[bucket] & pending;
            while candidates != 0 {
                charge(1)?;
                let slot = candidates.trailing_zeros() as usize;
                let bit = 1u8 << slot;
                candidates &= !bit;
                if hashes[slot] == Some(hash) && &roots[slot] == *key.key() {
                    found[slot] = Some(id as u32);
                    pending &= !bit;
                }
            }
            if pending == 0 {
                break;
            }
        }
        Ok(found)
    }
}

fn registry_storage(nodes: usize) -> Option<usize> {
    Nodes::storage_bytes_for_capacity(nodes)?
        .checked_add(FileOccurrenceOrdinals::storage_bytes_for_capacity(nodes)?)
}

fn registry_capacity() -> usize {
    let mut accepted = 0;
    // At least one registration and one definition visit per admitted node.
    let mut refused = MAX_WORK / 2 + 1;
    while accepted + 1 < refused {
        let probe = accepted + (refused - accepted) / 2;
        if registry_storage(probe).is_some_and(|bytes| bytes <= MAX_SCRATCH) {
            accepted = probe;
        } else {
            refused = probe;
        }
    }
    accepted
}

fn prepare_append<K, V>(
    map: &mut SmallMap<K, V>,
    work: &mut usize,
) -> Result<(), GraphReceiptError> {
    map.prepare_reserved_append(|amount| debit(work, amount))
        .map_err(|error| match error {
            BoundedMapError::Operation(cause) => cause,
            _ => GraphReceiptError::Limit(GraphReceiptLimit::Bytes),
        })
}

/// One instance per receipt. The owned keys keep stores and occurrences live.
/// Only local first-encounter ordinals are emitted.
pub(super) struct ArtifactDepsets {
    nodes: Nodes,
    occurrences: FileOccurrenceOrdinals,
    max_nodes: usize,
    work: usize,
    selected_source_count: usize,
    // At most MAX_WORK rows, each with a dense u32 successor count.
    bypassed_direct_slots: u64,
    refusal: Option<GraphReceiptError>,
}

fn debit(work: &mut usize, amount: usize) -> Result<(), GraphReceiptError> {
    *work = work
        .checked_sub(amount)
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
    Ok(())
}

impl ArtifactDepsets {
    pub(super) fn new() -> Result<Self, GraphReceiptError> {
        Self::with_limit(registry_capacity())
    }

    fn with_limit(max_nodes: usize) -> Result<Self, GraphReceiptError> {
        registry_storage(max_nodes)
            .filter(|&bytes| bytes <= MAX_SCRATCH)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Self {
            nodes: Nodes::with_capacity(max_nodes),
            occurrences: FileOccurrenceOrdinals::with_capacity(max_nodes),
            max_nodes,
            work: MAX_WORK,
            selected_source_count: 0,
            bypassed_direct_slots: 0,
            refusal: None,
        })
    }

    pub(super) fn register(&mut self, depset: &AnalysisDepset) -> Result<u32, GraphReceiptError> {
        self.register_with_native_check(depset, false)
            .map(|(id, _)| id)
    }

    fn register_with_native_check(
        &mut self,
        depset: &AnalysisDepset,
        require_native: bool,
    ) -> Result<(u32, Proof), GraphReceiptError> {
        if let Some(error) = self.refusal {
            return Err(error);
        }
        let result = self.visit(depset, 1, require_native);
        if let Err(error) = result {
            self.refusal = Some(error);
        }
        result
    }

    pub(super) fn registration_failure(
        &self,
        failure: CqueryReceiptFailure,
    ) -> CqueryReceiptFailure {
        if self.refusal != Some(failure.cause) {
            return failure;
        }
        match failure.cause {
            GraphReceiptError::Limit(GraphReceiptLimit::Visits) => {
                CqueryReceiptFailure::section(SECTION, failure.cause)
                    .with_visits("registration work", (MAX_WORK - self.work, MAX_WORK))
            }
            GraphReceiptError::Limit(GraphReceiptLimit::Rows) => {
                CqueryReceiptFailure::section(SECTION, failure.cause)
                    .with_registration_rows(self.nodes.len(), self.max_nodes)
            }
            _ => failure,
        }
    }

    /// Admit an ordered frame of native File roots, returning those same
    /// coordinates only when every present slot passes the provenance check.
    pub(super) fn admit_native_roots<const N: usize>(
        &mut self,
        roots: [Option<&AnalysisDepset>; N],
    ) -> Result<Option<[Option<u32>; N]>, GraphReceiptError> {
        const { assert!(N <= 5) };
        let original_nodes = self.nodes.len();
        let original_occurrences = self.occurrences.len();
        let mut ids = [None; N];
        for (slot, root) in ids.iter_mut().zip(roots) {
            let Some(root) = root else {
                continue;
            };
            let (id, proof) = self.register_with_native_check(root, true)?;
            if proof.native_leaves != Some(true) {
                while self.nodes.len() > original_nodes {
                    let _ = self.nodes.pop();
                }
                while self.occurrences.len() > original_occurrences {
                    let _ = self.occurrences.pop();
                }
                return Ok(None);
            }
            *slot = Some(id);
        }
        Ok(Some(ids))
    }

    fn visit(
        &mut self,
        depset: &AnalysisDepset,
        depth: usize,
        require_native: bool,
    ) -> Result<(u32, Proof), GraphReceiptError> {
        debit(&mut self.work, 1)?;
        if depth > MAX_HEIGHT {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Depth));
        }
        if !matches!(
            depset.element_type(),
            AnalysisValueType::Artifact | AnalysisValueType::Empty
        ) {
            return Err(GraphReceiptError::Unsupported(
                "non-artifact provider depset",
            ));
        }
        let key = depset.node_identity();
        let (id, occurrence, deferred) = if let Some((id, _, proof)) = self.nodes.get_full(&key) {
            let height = usize::from(proof.height);
            if height == 0 {
                return Err(GraphReceiptError::Unsupported("provider depset cycle"));
            }
            if depth - 1 + height > MAX_HEIGHT {
                return Err(GraphReceiptError::Limit(GraphReceiptLimit::Depth));
            }
            if !require_native || proof.native_leaves.is_some() {
                return Ok((id as u32, *proof));
            }
            (id, proof.occurrence, true)
        } else {
            let id = self.nodes.len();
            if id == self.max_nodes {
                return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
            }
            let occurrence = file_occurrence_ordinal(
                &mut self.occurrences,
                self.max_nodes,
                depset.occurrence(),
                |ordinals| prepare_append(ordinals, &mut self.work),
            )?;
            prepare_append(&mut self.nodes, &mut self.work)?;
            self.nodes.insert(
                key.clone(),
                Proof {
                    occurrence,
                    height: 0,
                    native_leaves: None,
                    definition: Definition::Structural,
                    selected_source: false,
                },
            );
            (id, occurrence, false)
        };
        let successors = depset.successors();
        if !require_native && successors.len() > 1 && depset.has_implicit_direct_successors() {
            // No child definitions to register. The definition writer
            // consumes the exact ordered leaves for ordinary-only roots.
            let proof = Proof {
                occurrence,
                height: 1,
                native_leaves: None,
                definition: Definition::Structural,
                selected_source: false,
            };
            *self.nodes.get_mut(&key).expect("registered depset") = proof;
            self.bypassed_direct_slots += successors.len() as u64;
            return Ok((id as u32, proof));
        }
        let mut height = 1;
        let mut native_leaves = true;
        if !deferred
            && successors.len() > 1
            && let Some(blocks) = depset.certified_file_child_blocks()
        {
            let mut children = 0;
            for block in blocks {
                // The block read covers its first logical child encounter.
                debit(&mut self.work, 1)?;
                for (index, child) in block.enumerate() {
                    if index != 0 {
                        debit(&mut self.work, 1)?;
                    }
                    let (_, proof) = self.visit(&child, depth + 1, true)?;
                    height = height.max(usize::from(proof.height) + 1);
                    native_leaves &= proof.native_leaves.expect("checked native provenance");
                    children += 1;
                }
            }
            self.bypassed_direct_slots += (successors.len() - children) as u64;
            let proof = Proof {
                occurrence,
                height: u8::try_from(height).expect("bounded depset height"),
                native_leaves: Some(native_leaves),
                definition: Definition::Structural,
                selected_source: false,
            };
            *self.nodes.get_mut(&key).expect("registered depset") = proof;
            return Ok((id as u32, proof));
        }
        debit(&mut self.work, successors.len())?;
        if deferred {
            self.bypassed_direct_slots -= successors.len() as u64;
        }
        let singleton = successors.len() == 1;
        let mut definition = if successors.len() == 0 && depset.is_empty() {
            Definition::Empty
        } else {
            Definition::Structural
        };
        for successor in successors {
            match successor {
                AnalysisDepsetSuccessor::Direct(leaf) => {
                    native_leaves &= leaf.original_origin().is_none()
                        && matches!(
                            leaf.kind(),
                            AnalysisValueKind::Artifact(
                                AnalysisArtifact::Source(_) | AnalysisArtifact::Derived { .. }
                            )
                        );
                    if singleton
                        && native_leaves
                        && matches!(
                            leaf.kind(),
                            AnalysisValueKind::Artifact(AnalysisArtifact::Source(_))
                        )
                    {
                        definition = Definition::SingletonSource;
                    }
                }
                AnalysisDepsetSuccessor::Transitive(child) => {
                    // Prove every child while walking this structure. A
                    // later native request need never rescan a mixed row.
                    let (_, proof) = self.visit(&child, depth + 1, true)?;
                    height = height.max(usize::from(proof.height) + 1);
                    native_leaves &= proof.native_leaves.expect("checked native provenance");
                }
            }
        }
        let proof = Proof {
            occurrence,
            height: u8::try_from(height).expect("bounded depset height"),
            native_leaves: Some(native_leaves),
            definition,
            selected_source: false,
        };
        *self.nodes.get_mut(&key).expect("registered depset") = proof;
        Ok((id as u32, proof))
    }

    pub(super) fn mark_selected_source(&mut self, files: &AnalysisDepset) {
        if let Some(proof) = self.nodes.get_mut(&files.node_identity())
            && matches!(proof.definition, Definition::SingletonSource)
            && !proof.selected_source
        {
            proof.selected_source = true;
            self.selected_source_count += 1;
        }
    }

    #[cfg(test)]
    pub(super) fn finish(
        self,
        configurations: &mut ReceiptConfigurations,
    ) -> ReceiptResult<GraphReceiptDigest> {
        self.seal(configurations).map(|(digest, _, _)| digest)
    }

    #[cfg(test)]
    pub(super) fn seal(
        self,
        configurations: &mut ReceiptConfigurations,
    ) -> ReceiptResult<(GraphReceiptDigest, SealedSourceArtifacts, SealedArtifactWork)> {
        self.seal_with_selected_source_index(configurations, 0)
    }

    // The root bindings are emitted by the provider record. This flat table
    // contains each definition once, with ordered direct and transitive slots.
    pub(super) fn seal_with_selected_source_index(
        mut self,
        configurations: &mut ReceiptConfigurations,
        index_bytes: usize,
    ) -> ReceiptResult<(GraphReceiptDigest, SealedSourceArtifacts, SealedArtifactWork)> {
        if let Some(cause) = self.refusal {
            return Err(self.registration_failure(CqueryReceiptFailure::section(SECTION, cause)));
        }
        let mut writer = CqueryReceiptSection::new(
            SECTION,
            GraphReceiptLimits::new(self.max_nodes, MAX_ENCODED_VISITS, MAX_ENCODED_BYTES, 12),
        )?;
        // Every proof already owns its occurrence ordinal. Move the temporary
        // occurrence index's bank into the definition pass without overlap.
        drop(std::mem::take(&mut self.occurrences));
        let text_bytes = Nodes::storage_bytes_for_capacity(self.max_nodes)
            .and_then(|bytes| MAX_SCRATCH.checked_sub(bytes))
            .expect("admitted artifact registry");
        let mut texts = TextAtoms::new(text_bytes);
        let mut selected_index = SelectedSourceIndex::reserve(self.selected_source_count, index_bytes);
        for (index, (key, proof)) in self.nodes.iter_hashed().enumerate() {
            let depset = key.key().depset();
            let successors = depset.successors();
            debit(&mut self.work, 1 + successors.len()).map_err(|cause| {
                let mut failure = CqueryReceiptFailure::section(SECTION, cause)
                    .with_visits("definition work", (MAX_WORK - self.work, MAX_WORK));
                failure.progress = Some(CqueryReceiptProgress::ArtifactDefinitions {
                    rows: (index, self.nodes.len()),
                    bypassed_direct_slots: self.bypassed_direct_slots,
                    writer_bytes: writer.writer.encoded_byte_usage(),
                });
                failure
            })?;
            // Reuse the paid definition visit and stored canonical hash.
            if selected_source(proof)
                && let Some(index_rows) = &mut selected_index
                && index_rows.mark_sealed(index as u32, key.hash().get()).is_none()
            {
                selected_index = None;
            }
            let coordinates = [index as u32, proof.occurrence].map(u32::to_be_bytes);
            let order = [order_tag(depset.order())];
            match proof.definition {
                Definition::Empty => {
                    writer.record(2, |row| {
                        row.field(1, |value| {
                            value.bytes_parts([coordinates.as_flattened(), &order])
                        })
                    })?;
                    continue;
                }
                Definition::SingletonSource => {
                    let leaf = depset.singleton_value().expect("proved direct singleton");
                    let AnalysisValueKind::Artifact(AnalysisArtifact::Source(label)) = leaf.kind()
                    else {
                        unreachable!("proved native source File");
                    };
                    writer.record(SINGLETON_SOURCE_FRAME, |row| {
                        row.field(1, |value| {
                            write_source_definition(value, &coordinates, &order, label, &mut texts)
                        })
                    })?;
                    continue;
                }
                Definition::Structural => {}
            }
            writer.record(STRUCTURAL_FRAME, |row| {
                row.field(1, |value| {
                    value.bytes_parts([
                        coordinates.as_flattened(),
                        &order,
                        &[u8::from(depset.is_empty())],
                    ])
                })?;
                row.field(2, |value| {
                    value.sequence(successors.len(), |items| {
                        for successor in successors {
                            items.item(|value| match native_file_slot(
                                successor, "non-artifact provider depset leaf",
                            )? {
                                NativeFileSlot::Direct(artifact) => {
                                    write_definition_artifact(value, artifact, configurations, &mut texts)
                                }
                                NativeFileSlot::Transitive(child) => {
                                    let id = self
                                        .nodes
                                        .get_index_of(&child.node_identity())
                                        .expect("scanned exact depset successor")
                                        as u32;
                                    value.u32(id)
                                }
                            })?;
                        }
                        Ok(())
                    })
                })
            })?;
        }
        let digest = writer.finish()?;
        let selected_index =
            selected_index.filter(|index| index.rows.len() == self.selected_source_count);
        Ok((digest, SealedSourceArtifacts(self.nodes, selected_index), SealedArtifactWork(self.work)))
    }

    pub(super) fn write_root(
        &mut self,
        value: GraphReceiptValue<'_>,
        root: &AnalysisDepset,
    ) -> Written {
        self.write_root_with_id(value, root).map(|(written, _)| written)
    }

    /// Return the same registered ID that the required value emits.
    pub(super) fn write_root_with_id(
        &mut self,
        value: GraphReceiptValue<'_>,
        root: &AnalysisDepset,
    ) -> Result<(WrittenGraphValue, u32), GraphReceiptError> {
        let id = self.register(root)?;
        Ok((value.u32(id)?, id))
    }
}

#[test]
fn required_compile_data_root_reuses_only_the_emitted_exact_node() {
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    let source = slug_build_api_v2::AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//pkg:input").unwrap(),
    ));
    let root = AnalysisDepset::new(DepsetOrder::Default, vec![source.clone()], vec![]).unwrap();
    let replacement = AnalysisDepset::new_with_occurrence(
        root.occurrence(), root.order(), vec![source], vec![],
    ).unwrap();
    assert_eq!(root, replacement);
    let mut artifacts = ArtifactDepsets::with_limit(8).unwrap();
    let make_writer = || GraphReceiptWriter::new(
        GraphReceiptVerb::Cquery, SECTION, GraphReceiptLimits::new(1, 32, 4096, 12),
    ).unwrap();
    let mut writer = make_writer();
    let mut id = None;
    writer.record(1, |row| row.field(1, |value| {
        let (written, captured) = artifacts.write_root_with_id(value, &root)?;
        id = Some(captured);
        Ok(written)
    })).unwrap();
    let mut baseline = make_writer();
    baseline.record(1, |row| row.field(1, |value| artifacts.write_root(value, &root))).unwrap();
    assert_eq!(writer.finish().unwrap(), baseline.finish().unwrap());
    let (_, sealed, _) = artifacts.seal(&mut ReceiptConfigurations::default()).unwrap();
    let id = id.unwrap();
    assert_eq!(sealed.committed_root_at(id, &root), Some([0, 0]));
    assert_eq!(sealed.committed_root_at(id, &replacement), None);
    assert_eq!(sealed.committed_root_at(id + 1, &root), None);
}

// Within a structural successor list, a u32 is a transitive node ordinal.
// A byte scalar begins with Source=1 or Derived=2. A two-element sequence
// carries Derived followed by its exact execution-platform label.
fn write_definition_artifact<'a>(
    value: GraphReceiptValue<'_>,
    artifact: &'a AnalysisArtifact,
    configurations: &mut ReceiptConfigurations,
    texts: &mut TextAtoms<'a>,
) -> Written {
    match artifact {
        AnalysisArtifact::Source(label) => {
            let label = label_frame(label, texts)?;
            let [repo, package, target, mapping] = label.payload;
            value.bytes_parts([
                &[1],
                label.words.as_flattened(),
                repo,
                package,
                target,
                mapping,
            ])
        }
        AnalysisArtifact::Derived { owner, output } => {
            let packed = DerivedFrame::new(owner, output, configurations, texts)?;
            match owner.toolchain_execution_platform() {
                None => value.bytes_parts(packed.parts()),
                Some(platform) => value.sequence(2, |items| {
                    items.item(|value| value.bytes_parts(packed.parts()))?;
                    items.item(|value| {
                        let platform = label_frame(platform, texts)?;
                        let [repo, package, target, mapping] = platform.payload;
                        value.bytes_parts([
                            platform.words.as_flattened(),
                            repo,
                            package,
                            target,
                            mapping,
                        ])
                    })
                }),
            }
        }
        AnalysisArtifact::WorkspaceStatus(_) => Err(GraphReceiptError::Unsupported(
            "workspace status artifact receipt",
        )),
    }
}

struct DerivedFrame<'a> {
    prefix: [u8; 11],
    text: TextFrame<'a, 6>,
}

impl<'a> DerivedFrame<'a> {
    fn new(
        owner: &'a AnalysisConfiguredTargetKey,
        output: &'a ActionOutput,
        configurations: &mut ReceiptConfigurations,
        texts: &mut TextAtoms<'a>,
    ) -> Result<Self, GraphReceiptError> {
        let owner_config = configurations.register(owner.configuration_backing())?;
        let root = output.root();
        let root_config =
            configurations.register(root.configuration().canonical_bytes_backing())?;
        let kind = match output.kind() {
            ActionOutputKind::File => 1,
            ActionOutputKind::Directory => 2,
            ActionOutputKind::Symlink => 3,
            ActionOutputKind::RunfilesTree => 4,
        };
        let metadata = match output.metadata() {
            ActionOutputMetadata::Ordinary => 0,
            ActionOutputMetadata::Constant => 1,
        };
        let mut prefix = [0; 11];
        prefix[..3].copy_from_slice(&[2, kind, metadata]);
        prefix[3..7].copy_from_slice(&owner_config.to_be_bytes());
        prefix[7..].copy_from_slice(&root_config.to_be_bytes());

        let ([repo, package, target], mapping) = label_components(owner.label());
        let [root, relative] = [root.path(), output.root_relative_path()];
        let text = texts.frame(
            [
                Some(repo),
                Some(package),
                Some(target),
                mapping,
                Some(root),
                Some(relative),
            ],
            DERIVED_PREFERENCE,
        )?;
        Ok(Self { prefix, text })
    }

    fn parts(&self) -> [&[u8]; 8] {
        let [repo, package, target, mapping, root, relative] = self.text.payload;
        [
            &self.prefix,
            self.text.words.as_flattened(),
            repo,
            package,
            target,
            mapping,
            root,
            relative,
        ]
    }
}

fn order_tag(order: DepsetOrder) -> u8 {
    match order {
        DepsetOrder::Default => 1,
        DepsetOrder::Postorder => 2,
        DepsetOrder::Preorder => 3,
        DepsetOrder::Topological => 4,
    }
}

fn label_frame<'a>(
    label: &'a CanonicalLabel,
    texts: &mut TextAtoms<'a>,
) -> Result<TextFrame<'a, 4>, GraphReceiptError> {
    let ([repo, package, target], mapping) = label_components(label);
    texts.frame(
        [Some(repo), Some(package), Some(target), mapping],
        LABEL_PREFERENCE,
    )
}

fn write_source_definition<'a>(
    value: GraphReceiptValue<'_>,
    coordinates: &[[u8; 4]; 2],
    order: &[u8; 1],
    label: &'a CanonicalLabel,
    texts: &mut TextAtoms<'a>,
) -> Written {
    let label = label_frame(label, texts)?;
    let [repo, package, target, mapping] = label.payload;
    value.bytes_parts([
        coordinates.as_flattened(),
        order,
        label.words.as_flattened(),
        repo,
        package,
        target,
        mapping,
    ])
}

#[test]
fn refused_native_roots_discard_only_their_definitions_and_keep_work_charged() {
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::WorkspaceStatusArtifacts;
    use slug_identity_v2::CanonicalLabel;
    use slug_workspace_v2::NormalizedAbsolutePath;

    let root = |file| {
        AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(file)],
            Vec::new(),
        )
        .unwrap()
    };
    let file = |label| {
        root(AnalysisArtifact::Source(
            CanonicalLabel::parse(label).unwrap(),
        ))
    };
    let original = file("@@//:original");
    let unrelated = file("@@//:other");
    let status = WorkspaceStatusArtifacts::new(
        NormalizedAbsolutePath::new(std::env::current_dir().unwrap()).unwrap(),
    );
    let unsupported = root(AnalysisArtifact::WorkspaceStatus(status.stable().clone()));
    let mut graph = ArtifactDepsets::with_limit(8).unwrap();
    assert_eq!(graph.register(&original).unwrap(), 0);
    let work = graph.work;
    assert!(
        graph
            .admit_native_roots([Some(&unrelated), Some(&original), Some(&unsupported)])
            .unwrap()
            .is_none()
    );
    assert!(graph.work < work);
    assert_eq!(graph.nodes.len(), 1);
    assert_eq!(graph.occurrences.len(), 1);
    assert_eq!(graph.register(&unrelated).unwrap(), 1);
    assert!(graph.finish(&mut ReceiptConfigurations::default()).is_ok());
}

#[test]
fn admitted_native_roots_reuse_ordered_ids_at_exact_definition_budget() {
    use slug_build_api_v2::AnalysisValue;

    let singleton = || {
        AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(AnalysisArtifact::Source(
                CanonicalLabel::parse("@@//pkg:file").unwrap(),
            ))],
            Vec::new(),
        )
        .unwrap()
    };
    let first = singleton();
    let equal_but_distinct = singleton();
    let seal = |reprobe: bool| {
        let mut graph = ArtifactDepsets::with_limit(8).unwrap();
        assert_eq!(
            graph
                .admit_native_roots([Some(&first), None, Some(&equal_but_distinct), Some(&first),])
                .unwrap(),
            Some([Some(0), None, Some(1), Some(0)])
        );
        // Two retained nodes with one successor each. Writing the returned
        // IDs requires no more registry visits; a second probe still does.
        graph.work = 4;
        if reprobe {
            assert_eq!(graph.register(&first).unwrap(), 0);
        }
        graph.finish(&mut ReceiptConfigurations::default())
    };
    let receipt = seal(false).unwrap();
    assert_eq!(receipt.rows, 2);
    let failure = seal(true).unwrap_err();
    assert_eq!(
        failure.cause,
        GraphReceiptError::Limit(GraphReceiptLimit::Visits)
    );
    assert_eq!(
        failure.visits,
        Some(("definition work", MAX_WORK - 1, MAX_WORK))
    );
    let Some(CqueryReceiptProgress::ArtifactDefinitions {
        rows,
        bypassed_direct_slots,
        writer_bytes,
    }) = failure.progress
    else {
        panic!("expected artifact definition progress");
    };
    assert_eq!(rows, (1, 2));
    assert_eq!(bypassed_direct_slots, 0);
    assert_eq!(writer_bytes.1, MAX_ENCODED_BYTES);
}

#[test]
fn artifact_depset_receipt_distinguishes_node_occurrence_and_leaf_order() {
    use slug_build_api_v2::AnalysisArtifact;
    use slug_build_api_v2::AnalysisDepsetInput::Direct;
    use slug_build_api_v2::AnalysisDepsetInput::Transitive;
    use slug_build_api_v2::AnalysisValue;
    use slug_identity_v2::CanonicalLabel;

    let leaf = |name: &str| {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(name).unwrap(),
        ))
    };
    let child = |occurrence, reverse| {
        let a = Direct(leaf("@@//pkg:a"));
        let b = Direct(leaf("@@//pkg:b"));
        AnalysisDepset::from_canonical_successors(
            occurrence,
            DepsetOrder::Default,
            1,
            if reverse { vec![b, a] } else { vec![a, b] },
        )
        .unwrap()
    };
    let pair = |left, right| {
        AnalysisDepset::from_canonical_successors(
            AnalysisDepsetOccurrence::new(),
            DepsetOrder::Default,
            2,
            vec![Transitive(left), Transitive(right)],
        )
        .unwrap()
    };
    let digest = |root: AnalysisDepset| {
        let mut graph = ArtifactDepsets::with_limit(8).unwrap();
        assert_eq!(graph.register(&root).unwrap(), 0);
        graph
            .finish(&mut ReceiptConfigurations::default())
            .unwrap()
            .sha256
    };
    let occurrence = AnalysisDepsetOccurrence::new();
    let normal = child(occurrence.clone(), false);
    let shared = digest(pair(normal.clone(), normal.clone()));
    let fresh = child(AnalysisDepsetOccurrence::new(), false);
    assert_eq!(shared, digest(pair(fresh.clone(), fresh)));
    let split = digest(pair(normal.clone(), child(occurrence.clone(), false)));
    assert_ne!(shared, split);
    assert_ne!(
        split,
        digest(pair(
            normal.clone(),
            child(AnalysisDepsetOccurrence::new(), false)
        ))
    );
    assert_ne!(split, digest(pair(normal, child(occurrence, true))));
}

#[test]
fn registry_capacity_is_backed_and_attributes_the_first_missing_row() {
    let capacity = registry_capacity();
    assert!(capacity > 16_384);
    assert!(registry_storage(capacity).unwrap() <= MAX_SCRATCH);
    assert!(registry_storage(capacity + 1).unwrap() > MAX_SCRATCH);
    assert!(matches!(
        ArtifactDepsets::with_limit(capacity + 1),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes)),
    ));

    let mut registry = ArtifactDepsets::with_limit(2).unwrap();
    let empty = AnalysisDepset::empty(DepsetOrder::Default);
    assert_eq!(registry.register(&empty).unwrap(), 0);
    assert_eq!(registry.register(&empty.clone()).unwrap(), 0);
    assert_eq!(
        registry
            .register(&AnalysisDepset::empty(DepsetOrder::Postorder))
            .unwrap(),
        1
    );
    let error = registry
        .register(&AnalysisDepset::empty(DepsetOrder::Preorder))
        .unwrap_err();
    let failure = registry.registration_failure(CqueryReceiptFailure::section("prior", error));
    assert_eq!(failure.section, SECTION);
    assert_eq!(
        failure.cause,
        GraphReceiptError::Limit(GraphReceiptLimit::Rows)
    );
    assert!(matches!(
        failure.progress,
        Some(CqueryReceiptProgress::RegistrationRows(2, 2))
    ));
}

#[test]
fn packed_artifact_depsets_preserve_mapping_order_and_distinct_occurrences() {
    use slug_build_api_v2::AnalysisDepsetInput::Direct;
    use slug_build_api_v2::AnalysisValue;
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;

    let source = |mapping, order, occurrence| {
        let mapping = RepositoryMapping::new(RepositoryMappingId::new(mapping).unwrap());
        let label = ApparentLabel::parse("//pkg:source")
            .unwrap()
            .resolve(&mapping);
        AnalysisDepset::from_canonical_successors(
            occurrence,
            order,
            1,
            vec![Direct(AnalysisValue::artifact(AnalysisArtifact::Source(
                label,
            )))],
        )
        .unwrap()
    };
    let empty = AnalysisDepset::empty(DepsetOrder::Default);
    let register = |first: &AnalysisDepset, second: &AnalysisDepset| {
        let mut graph = ArtifactDepsets::with_limit(3).unwrap();
        assert_eq!(graph.register(&empty).unwrap(), 0);
        let order = [
            graph.register(first).unwrap(),
            graph.register(second).unwrap(),
        ];
        let digest = graph.finish(&mut ReceiptConfigurations::default()).unwrap();
        assert_eq!(digest.visits, digest.rows * 3);
        (order, digest)
    };
    let occurrence = AnalysisDepsetOccurrence::new();
    let first = source("root-map", DepsetOrder::Default, occurrence.clone());
    let same_body = source("root-map", DepsetOrder::Default, occurrence.clone());
    let new_occurrence = source(
        "root-map",
        DepsetOrder::Default,
        AnalysisDepsetOccurrence::new(),
    );
    assert_eq!(register(&first, &first.clone()).0, [1, 1]);
    let split = register(&first, &same_body);
    assert_eq!(split.0, [1, 2]);
    let mut selected = ArtifactDepsets::with_limit(3).unwrap();
    assert_eq!(selected.register(&empty).unwrap(), 0);
    assert_eq!(selected.register(&first).unwrap(), 1);
    assert_eq!(selected.register(&same_body).unwrap(), 2);
    selected.mark_selected_source(&first);
    let (digest, sources, _) = selected.seal(&mut ReceiptConfigurations::default()).unwrap();
    assert_eq!(digest, split.1);
    assert_eq!(sources.selected_id(&first.clone()), Some(1));
    assert_eq!(sources.selected_id(&same_body), None);
    assert_eq!(sources.selected_id(&new_occurrence), None);
    assert_ne!(register(&first, &new_occurrence).1.sha256, split.1.sha256);
    let other_mapping = register(
        &first,
        &source("next-map", DepsetOrder::Default, occurrence.clone()),
    );
    assert_ne!(other_mapping.1.sha256, split.1.sha256);
    assert_eq!(
        other_mapping.1.encoded_bytes - split.1.encoded_bytes,
        "next-map".len()
    );
    assert_ne!(
        register(
            &first,
            &source("root-map", DepsetOrder::Postorder, occurrence)
        )
        .1
        .sha256,
        split.1.sha256,
    );
}

#[test]
fn structural_artifact_frame_decodes_exact_owner_and_output_roles() {
    use std::sync::Arc;

    use slug_build_api_v2::DerivedArtifactRoot;
    use slug_configuration_v2::HostPathFlavor;
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    fn decode_text<const N: usize>(bytes: &[u8]) -> Option<[Option<&str>; N]> {
        let (lengths, mut data) = bytes.split_at_checked(N * 4)?;
        let mut fields = [None; N];
        for (slot, length) in fields.iter_mut().zip(lengths.as_chunks::<4>().0) {
            let length = u32::from_be_bytes(*length);
            if length != u32::MAX {
                let (text, remainder) = data.split_at_checked(length as usize)?;
                *slot = Some(std::str::from_utf8(text).ok()?);
                data = remainder;
            }
        }
        data.is_empty().then_some(fields)
    }

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let owner_configuration = SlugConfiguration::default_exec(&host).unwrap();
    let root_configuration = SlugConfiguration::default_target(&host).unwrap();
    let root = DerivedArtifactRoot::bin(root_configuration.clone()).unwrap();
    let label = |spelling, mapping| {
        ApparentLabel::parse(spelling)
            .unwrap()
            .resolve(&RepositoryMapping::new(
                RepositoryMappingId::new(mapping).unwrap(),
            ))
    };
    let owner = AnalysisConfiguredTargetKey::new(
        label("//pkg:owner", "owner-map"),
        owner_configuration.canonical_bytes_backing().clone(),
    );
    let platform = Arc::new(label("//platform:worker", "platform-map"));
    let tree = ActionOutput::new(root.clone(), "pkg/out", ActionOutputKind::RunfilesTree);
    let mut configurations = ReceiptConfigurations::default();
    let scalar = DerivedFrame::new(&owner, &tree, &mut configurations, &mut TextAtoms::new(0))
        .unwrap()
        .parts()
        .concat();
    assert_eq!(&scalar[..11], &[2, 4, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
    assert_eq!(
        decode_text::<6>(&scalar[11..]),
        Some([
            Some(""),
            Some("pkg"),
            Some("owner"),
            Some("owner-map"),
            Some(root.path()),
            Some("pkg/out")
        ]),
    );
    assert!(decode_text::<6>(&scalar[11..scalar.len() - 1]).is_none());
    let mut trailing = scalar.clone();
    trailing.push(0);
    assert!(decode_text::<6>(&trailing[11..]).is_none());

    let receipt = |artifact: AnalysisArtifact, max_visits, max_bytes| {
        let mut configurations = ReceiptConfigurations::default();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            SECTION,
            GraphReceiptLimits::new(1, max_visits, max_bytes, 12),
        )?;
        writer.record(STRUCTURAL_FRAME, |row| {
            row.field(1, |value| {
                write_definition_artifact(
                    value,
                    &artifact,
                    &mut configurations,
                    &mut TextAtoms::new(0),
                )
            })
        })?;
        writer.finish()
    };
    let derived = |owner, output| AnalysisArtifact::Derived { owner, output };
    let ordinary = receipt(derived(owner.clone(), tree.clone()), 3, MAX_ENCODED_BYTES).unwrap();
    let platform_bound = receipt(
        derived(
            owner
                .clone()
                .with_toolchain_execution_platform(platform.clone()),
            tree.clone(),
        ),
        5,
        MAX_ENCODED_BYTES,
    )
    .unwrap();
    assert_eq!(ordinary.visits, 3);
    assert_eq!(platform_bound.visits, 5);
    assert_ne!(ordinary.sha256, platform_bound.sha256);
    assert_eq!(
        receipt(
            derived(owner.clone(), tree.clone()),
            3,
            ordinary.encoded_bytes - 1
        )
        .unwrap_err(),
        GraphReceiptError::Limit(GraphReceiptLimit::Bytes),
    );
    assert_eq!(
        receipt(
            derived(
                owner.clone().with_toolchain_execution_platform(platform),
                tree.clone()
            ),
            4,
            MAX_ENCODED_BYTES
        )
        .unwrap_err(),
        GraphReceiptError::Limit(GraphReceiptLimit::Visits),
    );
    for output in [
        ActionOutput::new(root.clone(), "pkg/out", ActionOutputKind::File),
        ActionOutput::new_constant(root.clone(), "pkg/out"),
        ActionOutput::new(root.clone(), "pkg/other", ActionOutputKind::RunfilesTree),
    ] {
        assert_ne!(
            ordinary.sha256,
            receipt(derived(owner.clone(), output), 3, MAX_ENCODED_BYTES)
                .unwrap()
                .sha256
        );
    }
    let file = ActionOutput::new(root.clone(), "pkg/out", ActionOutputKind::File);
    let constant = ActionOutput::new_constant(root, "pkg/out");
    assert_ne!(
        receipt(derived(owner.clone(), file), 3, MAX_ENCODED_BYTES)
            .unwrap()
            .sha256,
        receipt(derived(owner, constant), 3, MAX_ENCODED_BYTES)
            .unwrap()
            .sha256,
    );
}

#[test]
fn compact_structural_definitions_meter_mixed_and_repeated_successor_slots() {
    use slug_build_api_v2::AnalysisDepsetInput::Direct;
    use slug_build_api_v2::AnalysisDepsetInput::Transitive;
    use slug_build_api_v2::AnalysisValue;

    let source = |name| {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(name).unwrap(),
        ))
    };
    let child =
        AnalysisDepset::new(DepsetOrder::Default, vec![source("@@//:child")], vec![]).unwrap();
    let digest = |successors| {
        let root = AnalysisDepset::from_canonical_successors(
            AnalysisDepsetOccurrence::new(),
            DepsetOrder::Default,
            2,
            successors,
        )
        .unwrap();
        let mut arena = ArtifactDepsets::with_limit(2).unwrap();
        arena.register(&root).unwrap();
        arena.finish(&mut ReceiptConfigurations::default()).unwrap()
    };
    let ordered = digest(vec![
        Direct(source("@@//:own")),
        Transitive(child.clone()),
        Transitive(child.clone()),
    ]);
    assert_eq!(ordered.rows, 2);
    // Structural header + sequence (5), every ordered slot (3), and the
    // natural singleton Source (3). Duplicate arcs consume member positions.
    assert_eq!(ordered.visits, 11);
    assert_ne!(
        ordered.sha256,
        digest(vec![
            Transitive(child.clone()),
            Direct(source("@@//:own")),
            Transitive(child.clone())
        ])
        .sha256,
    );
    assert_ne!(
        ordered.sha256,
        digest(vec![Direct(source("@@//:own")), Transitive(child)]).sha256,
    );
}

#[test]
fn ordinary_wide_direct_depset_registers_without_rescanning_its_definition() {
    use slug_build_api_v2::AnalysisDepsetInput::Direct;
    use slug_build_api_v2::AnalysisValue;

    const LEAVES: usize = 406;
    let label = CanonicalLabel::parse("@@//:file").unwrap();
    let root = AnalysisDepset::from_canonical_successors(
        AnalysisDepsetOccurrence::new(),
        DepsetOrder::Default,
        1,
        vec![Direct(AnalysisValue::artifact(AnalysisArtifact::Source(label))); LEAVES],
    )
    .unwrap();
    assert!(root.has_implicit_direct_successors());
    assert_eq!(root.successors().len(), LEAVES);

    let mut eager = ArtifactDepsets::with_limit(1).unwrap();
    assert_eq!(
        eager.admit_native_roots([Some(&root)]).unwrap(),
        Some([Some(0)])
    );
    let eager_work = eager.work;
    let expected = eager.finish(&mut ReceiptConfigurations::default()).unwrap();

    let seal = |definition_work| {
        let mut registry = ArtifactDepsets::with_limit(1).unwrap();
        assert_eq!(registry.register(&root).unwrap(), 0);
        assert_eq!(registry.work - eager_work, LEAVES);
        registry.work = definition_work;
        registry.finish(&mut ReceiptConfigurations::default())
    };
    assert_eq!(seal(LEAVES + 1).unwrap(), expected);
    let failure = seal(LEAVES).unwrap_err();
    assert_eq!(
        failure.cause,
        GraphReceiptError::Limit(GraphReceiptLimit::Visits)
    );
    assert_eq!(
        failure.visits,
        Some(("definition work", MAX_WORK - LEAVES, MAX_WORK))
    );
    assert!(
        failure
            .to_string()
            .contains("definition rows 0/1, bypassed direct slots 406")
    );
}

#[test]
fn native_output_group_mixed_files_admit_only_mask_blocks_and_ordered_children() {
    use slug_build_api_v2::AnalysisDepsetGraphInput as Input;
    use slug_build_api_v2::AnalysisDepsetGraphNode as GraphNode;
    use slug_build_api_v2::AnalysisDepsetGraphRow as GraphRow;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::OutputGroupInfo;
    use slug_build_api_v2::WorkspaceStatusArtifacts;
    use slug_workspace_v2::NormalizedAbsolutePath;

    let source = |name: &str| {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(name).unwrap(),
        ))
    };
    let node = |depth, slots, inspected| {
        GraphNode::new(
            AnalysisDepsetOccurrence::new(),
            DepsetOrder::Default,
            depth,
            GraphRow::Successors(slots),
        )
        .with_evaluator_file_successors(inspected)
    };
    let child = |name| {
        AnalysisDepset::from_local_graph(vec![node(1, vec![Input::Direct(source(name))], true)])
            .unwrap()
            .pop()
            .unwrap()
    };
    let first = child("@@//pkg:t1");
    let second = child("@@//pkg:t2");
    let parent = |certified: bool, reversed: bool, bad: bool| {
        let status =
            WorkspaceStatusArtifacts::new(NormalizedAbsolutePath::new("/workspace").unwrap());
        let slots = (0..128)
            .map(|index| match index {
                2 if !reversed => Input::External(first.clone()),
                65 if !reversed => Input::External(second.clone()),
                2 => Input::External(second.clone()),
                65 => Input::External(first.clone()),
                70 if bad => Input::Direct(AnalysisValue::artifact(
                    AnalysisArtifact::WorkspaceStatus(status.stable().clone()),
                )),
                _ => Input::Direct(source(&format!("@@//pkg:file{index}"))),
            })
            .collect();
        AnalysisDepset::from_local_graph(vec![node(2, slots, certified)])
            .unwrap()
            .pop()
            .unwrap()
    };
    let trusted = parent(true, false, false);
    let ordinary = parent(false, false, false);
    let bad = parent(true, false, true);
    assert!(trusted.certified_file_child_blocks().is_some());
    assert!(ordinary.certified_file_child_blocks().is_none());
    assert!(bad.certified_file_child_blocks().is_none());

    let capture = |root: &AnalysisDepset, work| {
        let mut registry = ArtifactDepsets::with_limit(4).unwrap();
        registry.work = work;
        let provider = OutputGroupInfo::new([("files", root.clone())]).unwrap();
        let mut groups = CqueryReceiptSection::new(
            "source_groups_test",
            GraphReceiptLimits::new(1, 32, 1024, 12),
        )
        .unwrap();
        assert!(
            super::write_output_group_roots(&mut groups.writer, &mut registry, 0, 0, &provider,)
                .unwrap()
        );
        let registration = work - registry.work;
        let artifact_digest = registry
            .finish(&mut ReceiptConfigurations::default())
            .unwrap();
        (registration, [groups.finish().unwrap(), artifact_digest])
    };
    let (trusted_work, trusted_digest) = capture(&trusted, MAX_WORK);
    let (ordinary_work, ordinary_digest) = capture(&ordinary, MAX_WORK);
    assert_eq!(ordinary_work - trusted_work, 126);
    assert_eq!(trusted_digest, ordinary_digest);
    assert_ne!(
        trusted_digest,
        capture(&parent(true, true, false), MAX_WORK).1
    );

    let mut registry = ArtifactDepsets::with_limit(4).unwrap();
    registry.work = trusted_work - 1;
    assert_eq!(
        registry.admit_native_roots([Some(&trusted)]),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)),
    );
    let mut registry = ArtifactDepsets::with_limit(4).unwrap();
    registry.work = trusted_work;
    assert_eq!(
        registry.admit_native_roots([Some(&trusted)]).unwrap(),
        Some([Some(0)])
    );
    assert_eq!(registry.work, 0);
    let mut registry = ArtifactDepsets::with_limit(4).unwrap();
    assert_eq!(registry.admit_native_roots([Some(&bad)]).unwrap(), None);
}

#[test]
fn late_native_depset_admission_proves_previously_registered_direct_children() {
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::WorkspaceStatusArtifacts;
    use slug_workspace_v2::NormalizedAbsolutePath;

    let source = |name| {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(name).unwrap(),
        ))
    };
    let wide = |leaf| {
        AnalysisDepset::new(DepsetOrder::Default, vec![source("@@//:a"), leaf], vec![]).unwrap()
    };
    let mixed = |child| {
        AnalysisDepset::new(
            DepsetOrder::Default,
            vec![source("@@//:parent")],
            vec![child],
        )
        .unwrap()
    };
    let status = WorkspaceStatusArtifacts::new(
        NormalizedAbsolutePath::new(std::env::current_dir().unwrap()).unwrap(),
    );
    let good_child = wide(source("@@//:b"));
    let bad_child = wide(AnalysisValue::artifact(AnalysisArtifact::WorkspaceStatus(
        status.stable().clone(),
    )));
    assert!(good_child.has_implicit_direct_successors());
    assert!(bad_child.has_implicit_direct_successors());
    let good = mixed(good_child.clone());
    let bad = mixed(bad_child.clone());
    let other = wide(source("@@//:other"));

    let mut registry = ArtifactDepsets::with_limit(5).unwrap();
    assert_eq!(registry.register(&good_child).unwrap(), 0);
    assert_eq!(registry.register(&bad_child).unwrap(), 1);
    assert_eq!(registry.bypassed_direct_slots, 4);
    for row in [&good_child, &bad_child] {
        let proof = registry.nodes.get(&row.node_identity()).unwrap();
        assert_eq!(proof.native_leaves, None);
    }

    assert_eq!(registry.register(&good).unwrap(), 2);
    assert_eq!(registry.bypassed_direct_slots, 2);
    let work = registry.work;
    assert_eq!(
        registry
            .admit_native_roots([Some(&good), Some(&good_child)])
            .unwrap(),
        Some([Some(2), Some(0)])
    );
    assert_eq!(registry.work, work - 2);

    assert_eq!(
        registry
            .admit_native_roots([Some(&other), Some(&bad)])
            .unwrap(),
        None
    );
    assert_eq!(registry.nodes.len(), 3);
    assert_eq!(registry.occurrences.len(), 3);
    let bad_proof = registry.nodes.get(&bad_child.node_identity()).unwrap();
    assert_eq!(bad_proof.native_leaves, Some(false));
    assert_eq!(registry.bypassed_direct_slots, 0);
    assert_eq!(registry.register(&other).unwrap(), 3);
}

#[test]
fn selected_source_batch_meters_one_scan_and_keeps_exact_ordered_roots() {
    use slug_build_api_v2::AnalysisValue;

    let make = || {
        AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(AnalysisArtifact::Source(
                CanonicalLabel::parse("@@//pkg:source").unwrap(),
            ))],
            Vec::new(),
        )
        .unwrap()
    };
    let selected = make();
    let equal_unselected = make();
    let unfinished = make();
    let absent = make();
    let mut nodes = Nodes::with_capacity(3);
    let admitted = Proof {
        occurrence: 0,
        height: 1,
        native_leaves: Some(true),
        definition: Definition::SingletonSource,
        selected_source: true,
    };
    nodes.insert(
        equal_unselected.node_identity(),
        Proof { selected_source: false, ..admitted },
    );
    nodes.insert(selected.node_identity(), admitted);
    nodes.insert(unfinished.node_identity(), Proof { height: 0, ..admitted });
    let index = SealedSourceArtifacts(nodes, None);
    let roots = [
        absent.node_identity(),
        selected.node_identity(),
        unfinished.node_identity(),
        selected.node_identity(),
        equal_unselected.node_identity(),
    ];
    const LIMIT: PublishedValueError = PublishedValueError::Limit("test selected Source scan");
    let mut work = 0;
    let expected = [None, Some(1), None, Some(1), None, None, None, None];
    let found = index.selected_source_ids_with_work(&roots, |spent| {
        work += spent;
        Ok(())
    });
    assert_eq!(found, Ok(expected));
    assert!((SOURCE_FILE_BUCKETS + roots.len() + 3 + 2..=
        SOURCE_FILE_BUCKETS + roots.len() + 3 + roots.len()).contains(&work));
    let run = |limit: usize| {
        let mut remaining = limit;
        index.selected_source_ids_with_work(&roots, |spent| {
            remaining = remaining.checked_sub(spent).ok_or(LIMIT)?;
            Ok(())
        })
    };
    assert_eq!(run(work), Ok(expected));
    assert_eq!(run(work - 1), Err(LIMIT));
    assert_eq!(index.selected_id(&selected), Some(1));
    assert_eq!(index.selected_id(&equal_unselected), None);
    assert_eq!(index.selected_id(&unfinished), None);
    assert_eq!(
        index.selected_source_ids_with_work(&[], |_| Err(LIMIT)),
        Ok([None; SOURCE_FILE_BATCH]),
    );
}

#[test]
fn selected_source_seal_index_preserves_body_and_replay_credit() {
    use slug_build_api_v2::AnalysisValue;

    let make = || {
        AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(AnalysisArtifact::Source(
                CanonicalLabel::parse("@@//pkg:source").unwrap(),
            ))],
            Vec::new(),
        )
        .unwrap()
    };
    let selected = make();
    let equal_unselected = make();
    let seal = |bytes| {
        let mut artifacts = ArtifactDepsets::with_limit(8).unwrap();
        assert_eq!(artifacts.register(&equal_unselected).unwrap(), 0);
        assert_eq!(artifacts.register(&selected).unwrap(), 1);
        artifacts.mark_selected_source(&selected);
        artifacts.mark_selected_source(&selected);
        artifacts.seal_with_selected_source_index(&mut ReceiptConfigurations::default(), bytes)
            .unwrap()
    };
    let quote = SelectedSourceIndex::storage_bytes(1).unwrap();
    let (baseline, without, baseline_work) = seal(quote - 1);
    let (indexed, mut with, indexed_work) = seal(quote);
    assert_eq!(baseline, indexed);
    assert_eq!(baseline_work.remaining(), indexed_work.remaining());
    assert_eq!(without.selected_index_bytes(), 0);
    assert_eq!(with.selected_index_bytes(), quote);
    let roots = [selected.node_identity(), equal_unselected.node_identity(), selected.node_identity()];
    let expected = [Some(1), None, Some(1), None, None, None, None, None];
    let mut preparation_short = SOURCE_FILE_BUCKETS;
    assert!(matches!(
        with.selected_source_ids_for_pair(&roots, &mut preparation_short),
        Err(PublishedValueError::Limit(_))
    ));
    assert_eq!(preparation_short, SOURCE_FILE_BUCKETS);
    let mut first = 512;
    assert_eq!(with.selected_source_ids_for_pair(&roots, &mut first).unwrap(), expected);
    let mut second = 512;
    assert_eq!(with.selected_source_ids_for_pair(&roots, &mut second).unwrap(), expected);
    assert_eq!(second - first, SOURCE_FILE_BUCKETS + 1);
    let lookup_work = 512 - second;
    let mut exact = lookup_work;
    assert_eq!(with.selected_source_ids_for_pair(&roots, &mut exact), Ok(expected));
    assert_eq!(exact, 0);
    assert!(matches!(
        with.selected_source_ids_for_pair(&roots, &mut (lookup_work - 1)),
        Err(PublishedValueError::Limit(_))
    ));
    assert_eq!(with.selected_id(&equal_unselected), None);
}
