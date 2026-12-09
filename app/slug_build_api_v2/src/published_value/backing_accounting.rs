//! Compose exact immutable backings guarded by owners and published rows.
use std::collections::hash_map::Entry;
use std::mem::size_of;

use starlark_map::StarlarkHashValue;

use super::owner_file_stores::FileStoreBackingProof;
use super::owner_runfiles::OwnerBackingKey;
use super::owner_runfiles::VISITS_PER_ENTRY;
use super::row_backing_accounting::BackingWord;
use super::row_backing_accounting::BackingWordKey;
use super::row_backing_accounting::BackingWords;
use super::row_backing_accounting::LocalBackingWordIndex;
use super::row_backing_accounting::ProofMembership;
use super::row_backing_accounting::RecentImportedWords;
use super::row_backing_accounting::RegionRowBackingIndex;
use super::row_backing_accounting::RegionalImportRow;
use super::row_backing_accounting::RowBacking;
use super::row_backing_accounting::RowBackingKind;
use super::row_backing_accounting::RowBackings;
use super::row_backing_accounting::RowFingerprint;
use super::source_preparation::SourceUse;
use super::*;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Allocative)]
enum Backing {
    Mapping(usize),
    SourceChildren(usize),
    SourceBindings(usize),
    SourceReachable(usize),
    FeatureModel(usize),
    Row(RowBackingKind, usize),
    NameTable(usize),
    PackedEdges(usize),
    EdgePageDirectory(usize),
    LiteralPage(usize),
    DerivedFilePage(usize),
    RunfilesEntryNames(usize),
    RunfilesPackage(usize),
    OwnerProviders(usize),
    OutputGroupNames(usize),
    DefaultInfoDetails(usize),
    OwnerLabelHeader(usize),
}

/// A sealed byte allocation that the arena's raw local shape pays in full.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct PrepaidArenaBacking(Backing);

/// Pay this forecast before visiting any of the arena's backing records.
/// The arena and edge headers take two visits. The sealed name and page
/// directory lengths bound the remaining inspections without scanning them.
pub(super) fn prepaid_arena_backing_work(arena: &PublishedValueArena) -> usize {
    let literal_pages = match &arena.0.rows {
        ArenaRows::Packed(rows) => rows.literals.len(),
        ArenaRows::Dense(_) | ArenaRows::Partitioned(_) => 0,
    };
    2 + arena.0.name_rows.len() + literal_pages
}

pub(super) fn visit_prepaid_arena_backings(
    arena: &PublishedValueArena,
    mut visit: impl FnMut(PrepaidArenaBacking, usize) -> Result<(), PublishedValueError>,
) -> Result<(), PublishedValueError> {
    if let ArenaEdges::Packed(edges) = &arena.0.edges {
        if let Some((allocation, _, bytes)) = edges.shared_backing() {
            visit(PrepaidArenaBacking(Backing::PackedEdges(allocation)), bytes)?;
        } else if let Some(pages) = edges.pages() {
            // The raw packed storage charge includes this complete directory
            // and all the pages it owns. Individual page pointers are omitted
            // so a repeated directory cannot overlap another byte credit.
            visit(
                PrepaidArenaBacking(Backing::EdgePageDirectory(pages.as_ptr() as usize)),
                edges.relocated_bytes(),
            )?;
        }
    }
    if let ArenaRows::Packed(rows) = &arena.0.rows {
        for page in &rows.literals {
            let (key, _, bytes) = page.backing();
            let backing = if page.is_derived_file() {
                Backing::DerivedFilePage(key)
            } else {
                Backing::LiteralPage(key)
            };
            visit(PrepaidArenaBacking(backing), bytes)?;
        }
    }
    for &id in &arena.0.name_rows {
        let (key, _, bytes) = name_tables::name_backing(arena.node(id)?)
            .ok_or(PublishedValueError::Invalid("import name backing proof"))?;
        visit(PrepaidArenaBacking(Backing::NameTable(key)), bytes)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum BackingRoute {
    Arena,
    Owner,
    RootOwner,
}

impl From<&RowBacking> for Backing {
    fn from(row: &RowBacking) -> Self {
        Self::Row(row.body.kind, row.key)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SharedBackingReuse {
    pub(super) mapping_rows: usize,
    source_body_facts: usize,
    feature_visits: usize,
    row_backing_visits: usize,
    descriptor_rows: usize,
    name_visits: usize,
    edge_words: usize,
    backing_bytes: usize,
    owner_body_visits: usize,
    root_owner_body_visits: usize,
}

impl SharedBackingReuse {
    pub(super) fn remove_from(self, raw: usize) -> Option<usize> {
        raw.checked_sub(self.mapping_rows)?
            .checked_sub(self.source_body_facts)?
            .checked_sub(self.feature_visits)?
            .checked_sub(self.row_backing_visits)?
            .checked_sub(self.descriptor_rows)?
            .checked_sub(self.name_visits)?
            .checked_sub(self.edge_words)
    }

    pub(super) fn remove_owner_visits(self, raw: usize) -> Option<usize> {
        raw.checked_sub(self.owner_body_visits)
    }

    pub(super) fn remove_root_owner_visits(self, raw: usize) -> Option<usize> {
        raw.checked_sub(self.root_owner_body_visits)
    }

    pub(super) fn additional_backing_bytes(
        self,
        prior: Self,
    ) -> Result<usize, PublishedValueError> {
        self.backing_bytes
            .checked_sub(prior.backing_bytes)
            .ok_or(PublishedValueError::Invalid("shared backing byte proof"))
    }

    pub(super) fn additional_descriptor_rows(
        self,
        prior: Self,
    ) -> Result<usize, PublishedValueError> {
        self.descriptor_rows
            .checked_sub(prior.descriptor_rows)
            .ok_or(PublishedValueError::Invalid(
                "shared descriptor reuse proof",
            ))
    }

    fn repeat(
        &mut self,
        backing: Backing,
        facts: usize,
        route: BackingRoute,
    ) -> Result<(), PublishedValueError> {
        let repeated = match (route, backing) {
            (BackingRoute::Owner, _) => &mut self.owner_body_visits,
            (BackingRoute::RootOwner, _) => &mut self.root_owner_body_visits,
            (_, Backing::Mapping(_)) => &mut self.mapping_rows,
            (
                _,
                Backing::SourceChildren(_)
                | Backing::SourceBindings(_)
                | Backing::SourceReachable(_),
            ) => &mut self.source_body_facts,
            (_, Backing::FeatureModel(_)) => &mut self.feature_visits,
            (_, Backing::Row(..)) => &mut self.row_backing_visits,
            (_, Backing::NameTable(_)) => &mut self.name_visits,
            (_, Backing::PackedEdges(_) | Backing::EdgePageDirectory(_)) => &mut self.edge_words,
            (_, Backing::LiteralPage(_) | Backing::DerivedFilePage(_)) => &mut self.descriptor_rows,
            (
                _,
                Backing::RunfilesEntryNames(_)
                | Backing::RunfilesPackage(_)
                | Backing::OwnerProviders(_)
                | Backing::OutputGroupNames(_)
                | Backing::DefaultInfoDetails(_)
                | Backing::OwnerLabelHeader(_),
            ) => {
                return Err(PublishedValueError::Invalid("native owner backing route"));
            }
        };
        *repeated = repeated
            .checked_add(facts)
            .ok_or(PublishedValueError::Limit("shared backing visits"))?;
        Ok(())
    }

    fn repeat_mapping_authority(
        &mut self,
        rows: u32,
        paid: bool,
    ) -> Result<(), PublishedValueError> {
        let rows = rows as usize;
        self.mapping_rows = self
            .mapping_rows
            .checked_add(rows)
            .ok_or(PublishedValueError::Limit("shared backing visits"))?;
        if paid {
            self.backing_bytes = self
                .backing_bytes
                .checked_add(
                    rows * std::mem::size_of::<(
                        slug_identity_v2::ApparentRepoName,
                        slug_identity_v2::CanonicalRepoName,
                    )>(),
                )
                .ok_or(PublishedValueError::Limit("shared mapping bytes"))?;
        }
        Ok(())
    }

    fn repeat_edge_pages(&mut self, directory: &EdgePages) -> Result<(), PublishedValueError> {
        let words = self
            .edge_words
            .checked_add(directory.shared_words())
            .ok_or(PublishedValueError::Limit("shared edge words"))?;
        let bytes = self
            .backing_bytes
            .checked_add(directory.shared_bytes())
            .ok_or(PublishedValueError::Limit("shared edge bytes"))?;
        self.edge_words = words;
        self.backing_bytes = bytes;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Allocative)]
struct BackingProof {
    visits: u32,
    bytes_paid: bool,
}

impl BackingProof {
    fn repeat(
        &mut self,
        shared: &mut SharedBackingReuse,
        backing: Backing,
        facts: usize,
        backing_bytes: usize,
        route: BackingRoute,
    ) -> Result<(), PublishedValueError> {
        if self.visits as usize != facts {
            return Err(PublishedValueError::Invalid("shared backing visit proof"));
        }
        if self.bytes_paid {
            shared.backing_bytes = shared
                .backing_bytes
                .checked_add(backing_bytes)
                .ok_or(PublishedValueError::Limit("shared mapping bytes"))?;
        } else {
            self.bytes_paid = backing_bytes != 0;
        }
        shared.repeat(backing, facts, route)
    }
}

#[derive(Clone, Debug, Allocative)]
pub(super) struct ImportedRowIndex {
    pub(super) arena: Option<PublishedValueArena>,
    pub(super) lookup: Arc<RegionRowBackingIndex>,
    pub(super) full_closure: bool,
}

impl ImportedRowIndex {
    fn anchors_arena(&self, identity: &PublishedArenaIdentity) -> bool {
        self.arena
            .as_ref()
            .is_some_and(|arena| Arc::ptr_eq(&arena.0, &identity.0.0))
    }
}

#[derive(Clone, Copy, Hash)]
pub(super) enum ClosureKey<'a> {
    Arena(&'a PublishedArenaIdentity),
    Owner(usize),
    Shared(usize),
    Source(usize),
}

impl ClosureKey<'_> {
    fn is_anchor(self, index: &ImportedRowIndex) -> bool {
        matches!(self, Self::Arena(identity) if index.anchors_arena(identity))
    }

    fn is_guarded_by(self, closure: &RegionClosureIndex) -> bool {
        match self {
            Self::Arena(identity) => closure.arenas.contains_key(identity),
            Self::Owner(identity) => closure.owners.contains_key(&identity),
            Self::Shared(identity) => closure.shared.contains_key(&identity),
            Self::Source(identity) => closure.sources.contains_key(&identity),
        }
    }

    fn probe_scope(self, index: &ImportedRowIndex) -> Option<&ImportedRowIndex> {
        if !index.full_closure {
            return None;
        }
        let has_candidates = index
            .lookup
            .closure
            .as_ref()
            .is_some_and(|closure| match self {
                Self::Arena(_) => !closure.arenas.is_empty() || self.is_anchor(index),
                Self::Owner(_) => !closure.owners.is_empty(),
                Self::Shared(_) => !closure.shared.is_empty(),
                Self::Source(_) => !closure.sources.is_empty(),
            });
        if has_candidates {
            Some(index)
        } else {
            // Route across one empty table while selecting the probe. The
            // ordinary metered search handles any further predecessors.
            index.lookup.previous.as_ref()
        }
    }
}

const CLOSURE_PRESENCE_WORDS: usize = u16::BITS as usize;

// Negative membership only. The exact tables and imported roots still own
// every allocation and establish every positive match.
#[derive(Debug, Default, Allocative)]
pub(super) struct ClosurePresence {
    words: [u64; CLOSURE_PRESENCE_WORDS],
    newest_arena: u32,
    occupied: u16,
}

const _: () =
    assert!(size_of::<ClosurePresence>() == size_of::<([u64; CLOSURE_PRESENCE_WORDS], u64)>());

impl ClosurePresence {
    fn bits(key: ClosureKey<'_>) -> [(usize, u64); 2] {
        let hash = StarlarkHashValue::hash_64(fxhash::hash64(&key)).get();
        [hash, hash >> 16].map(|part| {
            let bit = part as usize % (CLOSURE_PRESENCE_WORDS * u64::BITS as usize);
            (bit / u64::BITS as usize, 1 << (bit % u64::BITS as usize))
        })
    }

    fn insert(&mut self, key: ClosureKey<'_>) {
        if let ClosureKey::Arena(arena) = key {
            self.newest_arena = self.newest_arena.max(arena.0.0.admission_ordinal);
        }
        for (word, bit) in Self::bits(key) {
            self.words[word] |= bit;
            self.occupied |= 1 << word;
        }
    }

    fn might_contain(&self, key: ClosureKey<'_>, bits: [(usize, u64); 2]) -> bool {
        if let ClosureKey::Arena(arena) = key
            && arena.0.0.admission_ordinal > self.newest_arena
        {
            return false;
        }
        bits.into_iter()
            .all(|(word, bit)| self.words[word] & bit != 0)
    }

    pub(super) fn merge_work(&self) -> usize {
        self.occupied.count_ones() as usize
    }
}

#[derive(Debug, Allocative)]
pub(super) struct RegionClosureIndex {
    arenas: fxhash::FxHashMap<PublishedArenaIdentity, ()>,
    owners: fxhash::FxHashMap<usize, owner_accounting::SeenOwner>,
    shared: fxhash::FxHashMap<usize, SharedPublicationInput>,
    sources: fxhash::FxHashMap<usize, SourceUse>,
    seen: fxhash::FxHashMap<Backing, BackingProof>,
    backing_words: ClosureBackingWords,
}

#[derive(Debug, Allocative)]
enum ClosureBackingWords {
    // The imported arena owning this closure guards the dense word array.
    Local(LocalBackingWordIndex),
    Merged {
        words: BackingWords,
        // Memoized words that equal the inherited word add no partition.
        added_partitions: u64,
    },
    // A closure without local words points directly at the nearest scope
    // with a word table, alongside the ordinary index for other lookups.
    Inherited(Option<ImportedRowIndex>),
}

const WORD_PARTITIONS: usize = u64::BITS as usize;

fn word_partition(hash: u64) -> usize {
    (hash ^ (hash >> u32::BITS)) as usize % WORD_PARTITIONS
}

impl ClosureBackingWords {
    fn first_index(index: &ImportedRowIndex) -> Option<&ImportedRowIndex> {
        if !index.full_closure {
            return None;
        }
        match &index.lookup.closure.as_ref()?.backing_words {
            Self::Inherited(previous) => previous.as_ref(),
            Self::Local(_) | Self::Merged { .. } => Some(index),
        }
    }

    fn routed_index(index: &ImportedRowIndex, partition: usize) -> Option<&ImportedRowIndex> {
        let index = Self::first_index(index)?;
        match &index.lookup.closure.as_ref()?.backing_words {
            Self::Merged {
                added_partitions, ..
            } if added_partitions & (1 << partition) == 0 => {
                // Follow one existing link. If its table also has no entry
                // for the key, the ordinary paid search resumes from there.
                index.lookup.previous.as_ref().and_then(Self::first_index)
            }
            _ => Some(index),
        }
    }

    fn find(&self, key: BackingWordKey, arena: Option<&PublishedValueArena>) -> Option<u64> {
        match self {
            Self::Local(index) => index.find(&arena?.0.row_backings, key),
            Self::Merged { words, .. } => words.get(&key).copied(),
            Self::Inherited(_) => None,
        }
    }

    fn storage_bytes(&self) -> usize {
        match self {
            Self::Local(index) => index.storage_bytes(),
            Self::Merged { words, .. } => table_storage_bytes::<BackingWord>(words.capacity()),
            Self::Inherited(_) => 0,
        }
    }
}

pub(super) fn table_storage_bytes<T>(capacity: usize) -> usize {
    if capacity == 0 {
        return 0;
    }
    // These tables grow by insertion and have no deleted buckets. Rounded
    // capacity covers their bucket storage plus control lanes and alignment.
    capacity.max(4).next_power_of_two() * (size_of::<T>() + 1) + 32
}

impl RegionClosureIndex {
    pub(super) fn storage_bytes(&self) -> (usize, usize) {
        let guards = table_storage_bytes::<PublishedArenaIdentity>(self.arenas.capacity())
            + table_storage_bytes::<(usize, owner_accounting::SeenOwner)>(self.owners.capacity())
            + table_storage_bytes::<(usize, SharedPublicationInput)>(self.shared.capacity())
            + table_storage_bytes::<(usize, SourceUse)>(self.sources.capacity());
        let proof_scratch = table_storage_bytes::<(Backing, BackingProof)>(self.seen.capacity())
            + self.backing_words.storage_bytes();
        (proof_scratch, guards)
    }
}

#[derive(Debug, Default)]
pub(super) struct RetainedBackings {
    // The active/accepted arena and local row guards keep every address live.
    seen: fxhash::FxHashMap<Backing, BackingProof>,
    backing_words: BackingWords,
    pub(super) recent_imported_words: RecentImportedWords,
    added_word_partitions: u64,
    local_backing_words: Option<LocalBackingWordIndex>,
    pub(super) first_row_index: Option<ImportedRowIndex>,
    pub(super) inherited_arena_memos: usize,
    local_guards: ClosurePresence,
    pub(super) allocation_presence: ProofMembership,
    has_row_proofs: bool,
    pub(super) alternate_row_kinds: bool,
    pub(super) regional_row_overlaps: Option<usize>,
    pub(super) imported: SharedBackingReuse,
    pub(super) scratch_bytes: usize,
}

impl PublishedValueArenaBuilder {
    pub(super) fn take_closure_presence(
        &mut self,
        previous: Option<&ImportedRowIndex>,
    ) -> Result<Option<ClosurePresence>, PublishedValueError> {
        let mut presence = std::mem::take(&mut self.retained_backings.local_guards);
        if let Some(previous) = previous.filter(|index| index.full_closure) {
            let Some(prior) = &previous.lookup.closure_presence else {
                return Ok(None);
            };
            let merge_work = prior.merge_work() + usize::from(previous.arena.is_some());
            if merge_work > self.remaining_producer_work() {
                return Ok(None);
            }
            let mut remaining = prior.occupied;
            while remaining != 0 {
                let word = remaining.trailing_zeros() as usize;
                remaining &= remaining - 1;
                self.charge_visit()?;
                presence.words[word] |= prior.words[word];
            }
            presence.occupied |= prior.occupied;
            presence.newest_arena = presence.newest_arena.max(prior.newest_arena);
            if let Some(arena) = &previous.arena {
                self.charge_visit()?;
                presence.insert(ClosureKey::Arena(&arena.identity()));
            }
        }
        Ok(Some(presence))
    }

    pub(super) fn record_closure_key(&mut self, key: ClosureKey<'_>) {
        if self.keep_region_row_backing_index {
            self.retained_backings.local_guards.insert(key);
        }
    }

    pub(super) fn record_admitted_arena(&mut self, identity: PublishedArenaIdentity) {
        self.record_closure_key(ClosureKey::Arena(&identity));
        self.closure_seen.insert(identity, ());
    }

    pub(super) fn freeze_region_closure_index(
        &mut self,
        previous: Option<&ImportedRowIndex>,
    ) -> RegionClosureIndex {
        self.retained_backings.recent_imported_words = Default::default();
        let backing_words = match self.retained_backings.local_backing_words.take() {
            Some(index) => ClosureBackingWords::Local(index),
            None => {
                let words = std::mem::take(&mut self.retained_backings.backing_words);
                let added_partitions = self.retained_backings.added_word_partitions;
                if added_partitions == 0 {
                    ClosureBackingWords::Inherited(
                        previous.and_then(ClosureBackingWords::first_index).cloned(),
                    )
                } else {
                    ClosureBackingWords::Merged {
                        words,
                        added_partitions,
                    }
                }
            }
        };
        RegionClosureIndex {
            arenas: std::mem::take(&mut self.closure_seen),
            owners: std::mem::take(&mut self.owner_seen),
            shared: std::mem::take(&mut self.shared_seen),
            sources: std::mem::take(&mut self.source_seen),
            seen: std::mem::take(&mut self.retained_backings.seen),
            backing_words,
        }
    }

    pub(super) fn can_keep_local_backing_words(&self) -> bool {
        self.keep_region_row_backing_index
            && self.retained_backings.regional_row_overlaps.is_some()
            && !self.retained_backings.alternate_row_kinds
            && self.retained_backings.first_row_index.is_none()
            && self.retained_backings.backing_words.is_empty()
    }

    pub(super) fn inherited_guard(
        &mut self,
        key: ClosureKey<'_>,
    ) -> Result<bool, PublishedValueError> {
        Ok(self
            .inherited_closure_key(key, |index, closure| {
                (key.is_anchor(index) || key.is_guarded_by(closure)).then_some(())
            })?
            .is_some())
    }

    pub(super) fn inherited_source_use(
        &mut self,
        identity: usize,
    ) -> Result<Option<SourceUse>, PublishedValueError> {
        self.inherited_closure_key(ClosureKey::Source(identity), |_, closure| {
            closure.sources.get(&identity).map(SourceUse::borrowed)
        })
    }

    fn inherited_closure_key<T>(
        &mut self,
        key: ClosureKey<'_>,
        mut find: impl FnMut(&ImportedRowIndex, &RegionClosureIndex) -> Option<T>,
    ) -> Result<Option<T>, PublishedValueError> {
        if self
            .retained_backings
            .first_row_index
            .as_ref()
            .is_none_or(|index| !index.full_closure)
        {
            return Ok(None);
        }
        let bits = ClosurePresence::bits(key);
        self.inherited_proof(
            |index| key.probe_scope(index),
            |index| {
                index.full_closure
                    && (key.is_anchor(index)
                        || index
                            .lookup
                            .closure_presence
                            .as_ref()
                            .is_none_or(|presence| presence.might_contain(key, bits)))
            },
            |index| find(index, index.lookup.closure.as_ref()?),
        )
    }

    pub(super) fn record_regional_row_overlap(
        &mut self,
        facts: u32,
    ) -> Result<(), PublishedValueError> {
        let overlaps = self
            .retained_backings
            .regional_row_overlaps
            .as_mut()
            .ok_or(PublishedValueError::Invalid("regional row proof scope"))?;
        *overlaps = overlaps
            .checked_add(facts as usize)
            .ok_or(PublishedValueError::Limit("shared row backing visits"))?;
        Ok(())
    }

    pub(super) fn matches_previous_regional_row(
        &mut self,
        row: &RowBacking,
        other_kind: bool,
    ) -> Result<bool, PublishedValueError> {
        let key = Backing::from(row);
        let facts = row.body.visits as usize;
        if other_kind && let Some(prior) = self.retained_backings.seen.get(&key) {
            if prior.visits != row.body.visits {
                return Err(PublishedValueError::Invalid("shared backing visit proof"));
            }
            return Ok(true);
        }
        self.reuse_borrowed_row(
            &mut SharedBackingReuse::default(),
            key,
            facts,
            BackingRoute::Arena,
        )
    }

    pub(super) fn offer_imported_row_index(
        &mut self,
        arena: &PublishedValueArena,
        lookup: &Arc<RegionRowBackingIndex>,
    ) {
        let backings = &mut self.retained_backings;
        if !backings.has_row_proofs && backings.first_row_index.is_none() {
            backings.first_row_index = Some(ImportedRowIndex {
                arena: Some(arena.clone()),
                lookup: lookup.clone(),
                full_closure: false,
            });
        }
    }

    pub(super) fn audit_first_regional_import(
        &mut self,
        arena: &PublishedValueArena,
        lookup: &Arc<RegionRowBackingIndex>,
    ) -> Result<(), PublishedValueError> {
        self.offer_imported_row_index(arena, lookup);
        let pristine = self.closure_seen.is_empty()
            && self.owner_seen.is_empty()
            && self.shared_seen.is_empty()
            && self.rows.is_empty()
            && self.retained_backings.regional_row_overlaps == Some(0);
        if lookup.closure.is_none() || !pristine {
            return self.audit_arena_closure(arena, 0);
        }
        let index = self
            .retained_backings
            .first_row_index
            .as_ref()
            .filter(|index| {
                index
                    .arena
                    .as_ref()
                    .is_some_and(|root| root.identity() == arena.identity())
                    && Arc::ptr_eq(&index.lookup, lookup)
            })
            .ok_or(PublishedValueError::Invalid("regional closure seed"))?;
        let shape = index.arena.as_ref().unwrap().shape();
        self.observe_closure_depth(shape.depth)?;
        self.charge_closure_visit()?;
        self.charge_owner_edge()?;
        if shape.visits > RETAINED_CLOSURE_FACT_LIMIT || self.import_visits != 0 {
            return Err(PublishedValueError::Limit("regional closure seed facts"));
        }
        self.adopt_regional_import_shape(arena)?;
        self.retained_backings
            .first_row_index
            .as_mut()
            .unwrap()
            .full_closure = true;
        self.retained_backings.has_row_proofs = true;
        Ok(())
    }

    pub(super) fn audit_grouped_regional_import(
        &mut self,
        lookup: &Arc<RegionRowBackingIndex>,
        shape: PublicationShape,
        resident_nodes: usize,
        projection_rows: usize,
    ) -> Result<(), PublishedValueError> {
        if lookup.closure.is_none()
            || self.retained_backings.first_row_index.is_some()
            || !self.closure_seen.is_empty()
            || !self.owner_seen.is_empty()
            || !self.shared_seen.is_empty()
            || !self.rows.is_empty()
            || self.import_visits != 0
            || self.retained_backings.regional_row_overlaps != Some(0)
            || shape.visits > RETAINED_CLOSURE_FACT_LIMIT
        {
            return Err(PublishedValueError::Invalid("regional import group seed"));
        }
        self.observe_closure_depth(shape.depth)?;
        self.charge_closure_visit()?;
        // The group contains only imports already admitted by this publication.
        self.adopt_regional_shape(shape, resident_nodes, projection_rows, true)?;
        self.retained_backings.first_row_index = Some(ImportedRowIndex {
            arena: None,
            lookup: lookup.clone(),
            full_closure: true,
        });
        self.retained_backings.has_row_proofs = true;
        Ok(())
    }

    pub(super) fn cached_import_visits(&self) -> Option<usize> {
        self.retained_backings
            .imported
            .remove_from(self.import_visits)
    }

    pub(super) fn cached_owner_visits(&self) -> Option<usize> {
        self.retained_backings
            .imported
            .remove_owner_visits(self.owner_payload.visits)
    }

    /// The draft or completed owner guards each exact backing allocation.
    /// Keep raw owner and producer totals separate from the retained union.
    pub(super) fn count_owner_backing_reuse(
        &mut self,
        backings: &AuditedOwnerBackings,
    ) -> Result<(), PublishedValueError> {
        self.count_owner_backings(backings, BackingRoute::Owner)
    }

    pub(in crate::published_value) fn count_root_owner_backing_reuse(
        &mut self,
        backings: &AuditedOwnerBackings,
    ) -> Result<(), PublishedValueError> {
        self.count_owner_backings(backings, BackingRoute::RootOwner)
    }

    fn count_owner_backings(
        &mut self,
        backings: &AuditedOwnerBackings,
        route: BackingRoute,
    ) -> Result<(), PublishedValueError> {
        let before = self.visits;
        let result = (|| {
            let mut shared = self.retained_backings.imported;
            for (key, mut visits) in backings.native_bodies() {
                self.charge_visit()?;
                let backing = match key {
                    OwnerBackingKey::Entries(key) => {
                        // Callable sources and Runfiles can retain the same
                        // ordered rows. Runfiles also counts both names.
                        let rows = visits / VISITS_PER_ENTRY;
                        self.charge_visit()?;
                        self.admit_backing(&mut shared, Backing::Mapping(key), rows, 0, route)?;
                        visits -= rows;
                        Backing::RunfilesEntryNames(key)
                    }
                    OwnerBackingKey::Package(key) => Backing::RunfilesPackage(key),
                    OwnerBackingKey::Providers(key) => Backing::OwnerProviders(key),
                    OwnerBackingKey::OutputGroupNames(key) => Backing::OutputGroupNames(key),
                    OwnerBackingKey::DefaultInfoDetails(key) => Backing::DefaultInfoDetails(key),
                    OwnerBackingKey::Label(key) => {
                        // Configured keys audit the label header. Artifact
                        // certificates independently audit the same text slots.
                        self.charge_visit()?;
                        self.admit_backing(
                            &mut shared,
                            Backing::OwnerLabelHeader(key),
                            1,
                            0,
                            route,
                        )?;
                        visits -= 1;
                        Backing::Row(RowBackingKind::CanonicalLabel, key)
                    }
                };
                self.admit_backing(&mut shared, backing, visits, 0, route)?;
            }
            for store in backings.file_stores() {
                store.visit_backings(|proof| match proof {
                    FileStoreBackingProof::LeafReads(reads) => {
                        self.charge_file_store_leaf_reads(reads)
                    }
                    FileStoreBackingProof::Row(row) => {
                        self.charge_visit()?;
                        self.admit_backing(
                            &mut shared,
                            Backing::from(&row),
                            row.body.visits as usize,
                            0,
                            route,
                        )
                    }
                    FileStoreBackingProof::Word(word) => {
                        self.count_backing_word_reuse(std::iter::once(word), &mut shared, route)
                    }
                })?;
            }
            self.retained_backings.imported = shared;
            Ok(())
        })();
        self.closure_walk_visits += self.visits - before;
        result
    }

    pub(super) fn index_feature_atom(
        &mut self,
        id: PublishedNodeId,
    ) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        let capacity = self.feature_atoms.capacity();
        if self.feature_atoms.len() == capacity {
            let next = (capacity * 2).max(2);
            let cell = std::mem::size_of::<PublishedNodeId>();
            self.producer_scratch()
                .charge_parts((next - capacity) * cell, capacity * cell)?;
            self.feature_atoms.reserve_exact(next - capacity);
        }
        self.feature_atoms.push(id);
        Ok(())
    }

    pub(super) fn admit_import_backings(
        &mut self,
        arena: &PublishedValueArena,
    ) -> Result<SharedBackingReuse, PublishedValueError> {
        let before = self.visits;
        let result = (|| {
            let mut shared = self.retained_backings.imported;
            if let ArenaEdges::Packed(edges) = &arena.0.edges {
                self.admit_packed_edge_backing(edges, &mut shared)?;
            }
            if let ArenaRows::Packed(rows) = &arena.0.rows {
                self.admit_literal_backings(&rows.literals, &mut shared)?;
            }
            for (index, source) in arena.sources().iter().enumerate() {
                self.charge_visit()?;
                let paid = arena.0.source_body_paid.get(index).copied().unwrap_or(true);
                // The active arena owns this authority while both its mapping
                // proof and imported payment guard are admitted.
                let identity = source.storage_identity();
                if !self.source_seen.contains_key(&identity) {
                    self.charge_bytes(SOURCE_REFERENCE_BYTES)?;
                    let prior = self.inherited_source_use(identity)?.unwrap_or_default();
                    self.record_source_use(source, identity, prior);
                }
                self.count_source_backing_reuse(source, paid, &mut shared)?;
            }
            let rows = &arena.0.row_backings;
            if self
                .retained_backings
                .first_row_index
                .as_ref()
                .and_then(|index| index.arena.as_ref())
                .is_some_and(|root| root.identity() == arena.identity())
            {
                // This is the first row index in the import union and it is
                // already bound to these exact rows. Count only its scalar
                // internal overlaps and use its entries for later overlap lookups.
                self.count_repeated_rows(rows, &mut shared)?;
                self.retained_backings.has_row_proofs = true;
            } else {
                self.count_imported_rows(rows, &mut shared)?;
            }
            self.count_backing_word_reuse(
                rows.backing_words.iter().copied(),
                &mut shared,
                BackingRoute::Arena,
            )?;
            for id in &arena.0.name_rows {
                self.charge_visit()?;
                let (key, facts, bytes) = name_tables::name_backing(arena.node(*id)?)
                    .ok_or(PublishedValueError::Invalid("import name backing proof"))?;
                self.admit_backing(
                    &mut shared,
                    Backing::NameTable(key),
                    facts,
                    bytes,
                    BackingRoute::Arena,
                )?;
            }
            for id in &arena.0.feature_atoms {
                self.charge_visit()?;
                let (backing, facts) = feature_backing(arena.node(*id)?)?;
                self.charge_visit()?;
                self.admit_backing(&mut shared, backing, facts, 0, BackingRoute::Arena)?;
            }
            Ok(shared)
        })();
        // The retained owner shape excludes import traversal. The producer
        // still pays every certificate read, lookup and insertion above.
        self.closure_walk_visits += self.visits - before;
        result
    }

    pub(super) fn packed_backing_proof_fits(&self, lookup_work: usize) -> bool {
        self.packed_backings_fit(lookup_work, 0, 1)
    }

    pub(super) fn admit_packed_edge_backing(
        &mut self,
        edges: &PackedEdgeWords,
        shared: &mut SharedBackingReuse,
    ) -> Result<(), PublishedValueError> {
        if let Some((allocation, words, bytes)) = edges.shared_backing() {
            self.charge_visit()?;
            self.admit_backing(
                shared,
                Backing::PackedEdges(allocation),
                words,
                bytes,
                BackingRoute::Arena,
            )?;
        }
        if let Some(pages) = edges.pages() {
            let directory = &pages[0];
            let prior_words = shared.edge_words;
            self.charge_visit()?;
            self.admit_backing(
                shared,
                Backing::EdgePageDirectory(pages.as_ptr() as usize),
                directory.directory_records(),
                directory.directory_bytes(),
                BackingRoute::Arena,
            )?;
            // An admitted directory guards every page in its complete
            // immutable array. A failed first admission poisons the builder.
            if shared.edge_words != prior_words {
                return shared.repeat_edge_pages(directory);
            }
            for (allocation, words, bytes) in directory.page_backings() {
                self.charge_visit()
                    .and_then(|()| {
                        self.admit_backing(
                            shared,
                            Backing::PackedEdges(allocation),
                            words,
                            bytes,
                            BackingRoute::Arena,
                        )
                    })
                    .inspect_err(|_| self.failed_budget = true)?;
            }
        }
        Ok(())
    }

    pub(super) fn packed_backings_fit(&self, work: usize, bytes: usize, pages: usize) -> bool {
        self.packed_backing_work_left(bytes, pages)
            .is_some_and(|remaining| work <= remaining)
    }

    pub(super) fn packed_backing_work_left(&self, bytes: usize, pages: usize) -> Option<usize> {
        let seen = &self.retained_backings.seen;
        let growth = if pages == 1 {
            backing_table_growth_bytes(seen)
        } else if seen.len() + pages > seen.capacity() {
            // Allow each prospective bucket expansion, including the first
            // table and its successor when starting with no entries.
            let buckets = ((seen.len() + pages) * 4).next_power_of_two();
            2 * (buckets * (size_of::<(Backing, BackingProof)>() + 1) + 32)
        } else {
            0
        };
        let inheritance = self
            .retained_backings
            .first_row_index
            .as_ref()
            .is_some_and(|index| index.full_closure);
        let lookups = pages * (2 + if inheritance { DEPTH_LIMIT } else { 0 });
        if bytes + growth > BYTE_LIMIT - self.charged_bytes() {
            return None;
        }
        self.remaining_producer_work().checked_sub(lookups)
    }

    pub(super) fn admit_literal_backings(
        &mut self,
        pages: &[literal_rows::LiteralPage],
        shared: &mut SharedBackingReuse,
    ) -> Result<(), PublishedValueError> {
        for page in pages {
            let (key, facts, bytes) = page.backing();
            let backing = if page.is_derived_file() {
                Backing::DerivedFilePage(key)
            } else {
                Backing::LiteralPage(key)
            };
            self.charge_visit()?;
            self.admit_backing(shared, backing, facts, bytes, BackingRoute::Arena)?;
        }
        Ok(())
    }

    pub(super) fn count_local_backing_reuse(
        &mut self,
        sources: &[CallableSourceAuthority],
        row_backings: &RowBackings,
        name_rows: &[PublishedNodeId],
    ) -> Result<(SharedBackingReuse, Box<[bool]>), PublishedValueError> {
        // The sealed source list preserves each arena's owning references.
        // Reuse below applies to the guarded bodies and their mapping rows.
        let mut shared = self.retained_backings.imported;
        let mut source_body_paid = Vec::new();
        for (index, source) in sources.iter().enumerate() {
            self.charge_visit()?;
            let paid = self
                .source_seen
                .get(&source.storage_identity())
                .ok_or(PublishedValueError::Invalid("local source payment proof"))?
                .paid_locally;
            self.count_source_backing_reuse(source, paid, &mut shared)?;
            if !paid && source_body_paid.is_empty() {
                self.charge_bytes(sources.len() * std::mem::size_of::<bool>())?;
                source_body_paid.reserve_exact(sources.len());
                source_body_paid.resize(index, true);
                source_body_paid.push(false);
            } else if !source_body_paid.is_empty() {
                source_body_paid.push(paid);
            }
        }
        let source_body_paid = source_body_paid.into_boxed_slice();
        self.match_local_rows(row_backings, &mut shared)?;
        if self.import_visits != 0 || self.keep_region_row_backing_index {
            for id in name_rows {
                self.charge_visit()?;
                let (key, facts, bytes) = name_tables::name_backing(self.node(*id)?)
                    .ok_or(PublishedValueError::Invalid("local name backing proof"))?;
                self.admit_backing(
                    &mut shared,
                    Backing::NameTable(key),
                    facts,
                    bytes,
                    BackingRoute::Arena,
                )?;
            }
        }
        if self.feature_atoms.len() <= 1
            && self.import_visits == 0
            && !self.keep_region_row_backing_index
        {
            return Ok((shared, source_body_paid));
        }
        let atoms = std::mem::take(&mut self.feature_atoms);
        let result = (|| {
            for id in &atoms {
                self.charge_visit()?;
                let (backing, facts) = feature_backing(self.node(*id)?)?;
                self.charge_visit()?;
                self.admit_backing(&mut shared, backing, facts, 0, BackingRoute::Arena)?;
            }
            Ok((shared, source_body_paid))
        })();
        self.feature_atoms = atoms;
        result
    }

    fn count_source_backing_reuse(
        &mut self,
        source: &CallableSourceAuthority,
        paid: bool,
        shared: &mut SharedBackingReuse,
    ) -> Result<(), PublishedValueError> {
        let identity = source.storage_identity();
        let previous = self
            .source_seen
            .get(&identity)
            .ok_or(PublishedValueError::Invalid(
                "source mapping authority guard",
            ))?
            .mappings();
        if let Some(previous) = previous {
            // The exact authority guard owns these descriptors. Mapping rows
            // have a separate ledger, including aliases between authorities.
            shared.source_body_facts = source
                .fact_count()
                .checked_sub(previous.rows as usize)
                .and_then(|facts| shared.source_body_facts.checked_add(facts))
                .ok_or(PublishedValueError::Invalid("source body reuse proof"))?;
            if !paid || previous.all_paid {
                // The caller paid this encounter. Every mapping occurrence
                // now repeats, including aliases within this authority.
                return shared.repeat_mapping_authority(previous.rows, paid);
            }
        } else {
            let data = source.data();
            for (backing, facts) in [
                (
                    Backing::SourceChildren(data.direct_children.as_ptr() as usize),
                    data.direct_children.len(),
                ),
                (
                    Backing::SourceBindings(data.environment_bindings.as_ptr() as usize),
                    3 * data.environment_bindings.len(),
                ),
                (
                    Backing::SourceReachable(data.reachable.as_ptr() as usize),
                    data.reachable.len(),
                ),
            ] {
                if facts != 0 {
                    self.charge_visit()?;
                    self.admit_backing(shared, backing, facts, 0, BackingRoute::Arena)?;
                }
            }
        }
        let internal_repeats = source.repeated_mapping_rows();
        let mut rows = internal_repeats as usize;
        for mapping in source.mapping_backings() {
            self.charge_visit()?;
            let backing = Backing::Mapping(Arc::as_ptr(mapping).cast::<()>() as usize);
            // Both source constructors include this fixed slice body in every
            // module's byte forecast. Leave its strings and header charged.
            let bytes = if paid {
                std::mem::size_of_val(mapping.as_ref())
            } else {
                0
            };
            self.admit_backing(shared, backing, mapping.len(), bytes, BackingRoute::Arena)?;
            rows += mapping.len();
        }
        shared.repeat_mapping_authority(internal_repeats, paid)?;
        self.source_seen
            .get_mut(&identity)
            .unwrap()
            .remember_mappings(rows, paid);
        Ok(())
    }

    fn count_imported_rows(
        &mut self,
        rows: &RowBackings,
        shared: &mut SharedBackingReuse,
    ) -> Result<(), PublishedValueError> {
        self.count_repeated_rows(rows, shared)?;
        for row in &rows.entries {
            self.charge_visit()?;
            self.admit_backing(
                shared,
                Backing::from(row),
                row.body.visits as usize,
                0,
                BackingRoute::Arena,
            )?;
        }
        Ok(())
    }

    fn match_local_rows(
        &mut self,
        rows: &RowBackings,
        shared: &mut SharedBackingReuse,
    ) -> Result<(), PublishedValueError> {
        self.count_repeated_rows(rows, shared)?;
        if let Some(index) = self.take_local_backing_word_index(rows) {
            self.retained_backings.local_backing_words = Some(index);
        } else if self.keep_region_row_backing_index
            || !self.retained_backings.backing_words.is_empty()
            || self
                .retained_backings
                .first_row_index
                .as_ref()
                .is_some_and(|seed| seed.full_closure)
        {
            self.count_backing_word_reuse(
                rows.backing_words.iter().copied(),
                shared,
                BackingRoute::Arena,
            )?;
        }
        if let Some(overlaps) = self.retained_backings.regional_row_overlaps {
            shared.row_backing_visits = shared
                .row_backing_visits
                .checked_add(overlaps)
                .ok_or(PublishedValueError::Limit("shared row backing visits"))?;
            return Ok(());
        }
        // The consuming seal owns a unique packed proof for each local body.
        // Only earlier owner/import proofs can overlap this list. Its unmatched
        // entries are already retained in the packed list for future consumers.
        if self.retained_backings.has_row_proofs {
            for row in &rows.entries {
                self.charge_visit()?;
                if row.body.visits != 0 {
                    self.reuse_backing(
                        shared,
                        Backing::from(row),
                        row.body.visits as usize,
                        0,
                        BackingRoute::Arena,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn count_backing_word_reuse(
        &mut self,
        words: impl IntoIterator<Item = BackingWord>,
        shared: &mut SharedBackingReuse,
        route: BackingRoute,
    ) -> Result<(), PublishedValueError> {
        let mut words = words.into_iter().peekable();
        if words.peek().is_none() {
            return Ok(());
        }
        let mut admitted = std::mem::take(&mut self.retained_backings.backing_words);
        let visits = match route {
            BackingRoute::Arena => &mut shared.row_backing_visits,
            BackingRoute::Owner => &mut shared.owner_body_visits,
            BackingRoute::RootOwner => &mut shared.root_owner_body_visits,
        };
        let result = (|| {
            for (key, bits) in words {
                let repeated = self.merge_imported_word(&mut admitted, key, bits)?;
                if repeated != bits.count_ones()
                    && self.retained_backings.added_word_partitions != u64::MAX
                {
                    self.retained_backings.added_word_partitions |=
                        1 << word_partition(fxhash::hash64(&key));
                }
                *visits = visits
                    .checked_add((repeated * key.visits()) as usize)
                    .ok_or(PublishedValueError::Limit("packed backing facts"))?;
            }
            Ok(())
        })();
        self.retained_backings.backing_words = admitted;
        result
    }

    pub(super) fn merge_imported_word(
        &mut self,
        words: &mut BackingWords,
        key: BackingWordKey,
        bits: u64,
    ) -> Result<u32, PublishedValueError> {
        if !self.failed_budget
            && self
                .retained_backings
                .recent_imported_words
                .covers(key, bits)
        {
            return Ok(bits.count_ones());
        }
        let (repeated, covered) = self.admit_backing_word(words, key, bits)?;
        self.retained_backings
            .recent_imported_words
            .remember(key, covered);
        Ok(repeated)
    }

    fn admit_backing_word(
        &mut self,
        words: &mut BackingWords,
        key: BackingWordKey,
        bits: u64,
    ) -> Result<(u32, u64), PublishedValueError> {
        self.charge_visit()?;
        if words.len() == words.capacity() {
            let has_entries = !words.is_empty();
            if has_entries && let Some(word) = words.get_mut(&key) {
                return Ok((merge_backing_word(word, bits), *word));
            }
            let mut word = self.inherited_backing_word(key)?;
            let new_key = word == 0;
            let repeated = merge_backing_word(&mut word, bits);
            if repeated != bits.count_ones() {
                if has_entries {
                    self.charge_visit()?;
                }
                let growth = table_storage_bytes::<BackingWord>((words.len() + 1) * 4);
                self.producer_scratch().charge_bytes(growth)?;
                if new_key {
                    self.record_backing_presence(|| RowFingerprint::backing_word(key))?;
                }
                words.insert(key, word);
            }
            return Ok((repeated, word));
        }
        match words.entry(key) {
            Entry::Occupied(mut entry) => {
                let word = entry.get_mut();
                Ok((merge_backing_word(word, bits), *word))
            }
            Entry::Vacant(entry) => {
                let mut word = self.inherited_backing_word(key)?;
                if word == 0 {
                    self.record_backing_presence(|| RowFingerprint::backing_word(key))?;
                }
                let repeated = merge_backing_word(&mut word, bits);
                // Admitted capacity can memoize the complete inherited word.
                entry.insert(word);
                Ok((repeated, word))
            }
        }
    }

    fn inherited_backing_word(&mut self, key: BackingWordKey) -> Result<u64, PublishedValueError> {
        if !self
            .retained_backings
            .first_row_index
            .as_ref()
            .is_some_and(|index| index.full_closure)
        {
            return Ok(0);
        }
        // Each recorded word includes its inherited bits. The first word in
        // the chain supplies the union even when several predecessors own bits.
        let hash = fxhash::hash64(&key);
        let partition = word_partition(hash);
        let fingerprint = RowFingerprint::from_hash(hash);
        Ok(self
            .inherited_proof(
                |index| ClosureBackingWords::routed_index(index, partition),
                |index| index.full_closure && index.lookup.might_contain_backing(fingerprint),
                |index| {
                    index
                        .lookup
                        .closure
                        .as_ref()?
                        .backing_words
                        .find(key, index.arena.as_ref())
                },
            )?
            .unwrap_or_default())
    }

    fn count_repeated_rows(
        &mut self,
        rows: &RowBackings,
        shared: &mut SharedBackingReuse,
    ) -> Result<(), PublishedValueError> {
        if rows.repeated_visits != 0 {
            self.charge_visit()?;
            shared.row_backing_visits = shared
                .row_backing_visits
                .checked_add(rows.repeated_visits)
                .ok_or(PublishedValueError::Limit("shared row backing visits"))?;
        }
        Ok(())
    }

    fn admit_backing(
        &mut self,
        shared: &mut SharedBackingReuse,
        backing: Backing,
        facts: usize,
        backing_bytes: usize,
        route: BackingRoute,
    ) -> Result<(), PublishedValueError> {
        if facts == 0 {
            return Ok(());
        }
        let mut other_kind = None;
        if self.retained_backings.regional_row_overlaps.is_some()
            && let Backing::Row(kind, key) = backing
        {
            let visits = u32::try_from(facts)
                .map_err(|_| PublishedValueError::Limit("shared backing visits"))?;
            let row = RowBacking::new(key, kind, visits);
            match self.register_regional_import_row(&row)? {
                Some(RegionalImportRow::First) => {
                    self.retained_backings.has_row_proofs = true;
                    return Ok(());
                }
                Some(RegionalImportRow::Repeated) => return shared.repeat(backing, facts, route),
                Some(RegionalImportRow::OtherKind) => {
                    self.retained_backings.alternate_row_kinds = true;
                    other_kind = Some(row);
                }
                None => return Err(PublishedValueError::Invalid("regional row proof index")),
            }
        } else if self.reuse_borrowed_row(shared, backing, facts, route)? {
            return Ok(());
        }
        if !matches!(backing, Backing::Row(..))
            && self
                .retained_backings
                .first_row_index
                .as_ref()
                .is_some_and(|seed| seed.full_closure)
            && !self.retained_backings.seen.contains_key(&backing)
            && let Some(mut prior) = {
                let fingerprint = RowFingerprint::from_hash(fxhash::hash64(&backing));
                self.inherited_proof(
                    |index| Some(index),
                    |index| {
                        index.full_closure
                            && index.lookup.allocation_presence.might_contain(fingerprint)
                    },
                    |index| index.lookup.closure.as_ref()?.seen.get(&backing).copied(),
                )?
            }
        {
            let store_paid = !prior.bytes_paid && backing_bytes != 0;
            prior.repeat(shared, backing, facts, backing_bytes, route)?;
            if !store_paid {
                let seen = &mut self.retained_backings.seen;
                // Reuse the paid bucket only. The inherited scope owns the
                // exact backing and the memo carries its current payment flag.
                if seen.len() < seen.capacity() {
                    seen.insert(backing, prior);
                }
                return Ok(());
            }
            // This occurrence paid a previously borrowed but unpaid mapping.
            // Install one local payment flag after recording the repeat.
        }
        let map = &mut self.retained_backings.seen;
        if map.len() == map.capacity() {
            let has_entries = !map.is_empty();
            if has_entries && let Some(prior) = map.get_mut(&backing) {
                return prior.repeat(shared, backing, facts, backing_bytes, route);
            }
            // The first bucket needs storage. A populated full table also
            // pays for the probe that distinguished misses from hits.
            let scratch = backing_table_growth_bytes(map);
            if has_entries {
                self.charge_visit()?;
            }
            self.producer_scratch().charge_bytes(scratch)?;
            self.retained_backings.scratch_bytes += scratch;
            self.retained_backings.seen.reserve(1);
        }
        // The caller paid for this backing encounter. Within paid capacity,
        // matching and installing share one probe of the producer memo.
        match self.retained_backings.seen.entry(backing) {
            Entry::Occupied(mut prior) => {
                prior
                    .get_mut()
                    .repeat(shared, backing, facts, backing_bytes, route)
            }
            Entry::Vacant(slot) => {
                slot.insert(BackingProof {
                    visits: u32::try_from(facts)
                        .map_err(|_| PublishedValueError::Limit("shared backing visits"))?,
                    bytes_paid: backing_bytes != 0,
                });
                if let Some(row) = other_kind {
                    self.match_regional_local_row(&row)?;
                }
                if self.keep_region_row_backing_index && !matches!(backing, Backing::Row(..)) {
                    let mut presence =
                        std::mem::take(&mut self.retained_backings.allocation_presence);
                    self.record_proof_presence(&mut presence, || {
                        RowFingerprint::from_hash(fxhash::hash64(&backing))
                    })?;
                    self.retained_backings.allocation_presence = presence;
                }
                self.retained_backings.has_row_proofs |= matches!(backing, Backing::Row(..));
                Ok(())
            }
        }
    }

    fn reuse_backing(
        &mut self,
        shared: &mut SharedBackingReuse,
        backing: Backing,
        facts: usize,
        backing_bytes: usize,
        route: BackingRoute,
    ) -> Result<bool, PublishedValueError> {
        let Some(prior) = self.retained_backings.seen.get_mut(&backing) else {
            return self.reuse_borrowed_row(shared, backing, facts, route);
        };
        prior.repeat(shared, backing, facts, backing_bytes, route)?;
        Ok(true)
    }

    fn reuse_borrowed_row(
        &mut self,
        shared: &mut SharedBackingReuse,
        backing: Backing,
        facts: usize,
        route: BackingRoute,
    ) -> Result<bool, PublishedValueError> {
        let Backing::Row(kind, key) = backing else {
            return Ok(false);
        };
        if self.retained_backings.first_row_index.is_none() {
            return Ok(false);
        }
        let fingerprint = RowFingerprint::new(key, kind);
        let Some(prior) = self.inherited_proof(
            |index| Some(index),
            |index| index.lookup.might_contain_backing(fingerprint),
            |index| {
                let rows = index.arena.as_ref().map(|arena| &arena.0.row_backings);
                index.lookup.lookup_row(rows, key, kind, index.full_closure)
            },
        )?
        else {
            return Ok(false);
        };
        if prior.visits as usize != facts {
            return Err(PublishedValueError::Invalid("shared backing visit proof"));
        }
        shared.repeat(backing, facts, route)?;
        Ok(true)
    }

    fn inherited_proof<T>(
        &mut self,
        select: impl Fn(&ImportedRowIndex) -> Option<&ImportedRowIndex>,
        might_match: impl Fn(&ImportedRowIndex) -> bool,
        mut find: impl FnMut(&ImportedRowIndex) -> Option<T>,
    ) -> Result<Option<T>, PublishedValueError> {
        let Some(mut index) = self
            .retained_backings
            .first_row_index
            .as_ref()
            .and_then(&select)
        else {
            return Ok(None);
        };
        if !might_match(index) {
            return Ok(None);
        }
        // The encounter includes the first probe. Meter inherited tables
        // before each additional probe and commit the spent work.
        let mut extra = 0;
        let available = self.remaining_producer_work();
        let result = loop {
            if let Some(found) = find(index) {
                break Ok(Some(found));
            }
            let Some(previous) = index
                .lookup
                .previous
                .as_ref()
                .filter(|_| index.full_closure)
                .and_then(&select)
            else {
                break Ok(None);
            };
            // Each filter describes the entire suffix starting at its index.
            // A negative excludes that suffix without probing another table.
            if !might_match(previous) {
                break Ok(None);
            }
            if extra == available {
                break Err(PublishedValueError::Limit("visits"));
            }
            extra += 1;
            index = previous;
        };
        for _ in 0..extra {
            self.charge_visit()?;
        }
        result.map_err(|_| self.refuse_producer_visit())
    }
}

fn merge_backing_word(word: &mut u64, bits: u64) -> u32 {
    let repeated = (*word & bits).count_ones();
    *word |= bits;
    repeated
}

fn backing_table_growth_bytes(map: &fxhash::FxHashMap<Backing, BackingProof>) -> usize {
    if map.len() < map.capacity() {
        return 0;
    }
    let buckets = ((map.len() + 1) * 4).next_power_of_two().max(4);
    buckets * (size_of::<(Backing, BackingProof)>() + 1) + 32
}

fn feature_backing(row: &PublishedNode) -> Result<(Backing, usize), PublishedValueError> {
    let PublishedNode::Native(atom) = row else {
        return Err(PublishedValueError::Invalid("feature atom index"));
    };
    let (model, visits) = atom
        .feature_model_backing()
        .ok_or(PublishedValueError::Invalid("feature atom proof"))?;
    Ok((Backing::FeatureModel(Arc::as_ptr(model) as usize), visits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_closure_keeps_its_packed_word_index_without_another_walk() {
        let scope = crate::SourceArtifactOrdinals::default();
        let file = crate::AnalysisValue::native_source_artifact(
            slug_identity_v2::CanonicalLabel::parse("@@//pkg:file").unwrap(),
            Some(&scope),
        );
        let mut draft = PublishedValueArenaBuilder::new();
        draft.track_regional_row_overlaps();
        draft.keep_region_row_backing_index = true;
        let node = draft.reserve().unwrap();
        draft.set_source_artifact(node, &file).unwrap();
        let rows = draft.finish_row_backings();
        let (key, bits) = RowBacking::source_artifact(&file)
            .unwrap()
            .2
            .artifact
            .unwrap();
        // This seal can transfer the paid index with no repeat records to add.
        draft.visits = NODE_LIMIT;
        let mut shared = SharedBackingReuse::default();
        draft.match_local_rows(&rows, &mut shared).unwrap();
        assert_eq!(rows.repeated_visits, 0);
        assert_eq!(shared.row_backing_visits, 0);
        assert_eq!(draft.charged_visits(), NODE_LIMIT);
        let ClosureBackingWords::Local(index) =
            draft.freeze_region_closure_index(None).backing_words
        else {
            panic!("expected the original packed backing index");
        };
        assert_eq!(index.find(&rows, key), Some(bits));
    }

    #[test]
    fn inherited_words_jump_empty_scopes_and_pay_for_nonempty_probes() {
        let word =
            |ordinal| RowBacking::file_store_word(std::num::NonZeroU32::new(ordinal).unwrap(), 1);
        let (key, bit) = word(1);
        let seal = |local, previous| {
            let mut draft = PublishedValueArenaBuilder::new();
            draft.keep_region_row_backing_index = true;
            draft.track_regional_row_overlaps();
            draft.retained_backings.first_row_index = previous;
            draft
                .count_backing_word_reuse(
                    local,
                    &mut SharedBackingReuse::default(),
                    BackingRoute::Arena,
                )
                .unwrap();
            ImportedRowIndex {
                arena: None,
                lookup: draft.finish_regional_import_seed().unwrap().unwrap(),
                full_closure: true,
            }
        };
        let partition = |key| word_partition(fxhash::hash64(&key));
        let other_words = || (1..512).map(|index| word(64 * index + 1));
        let bottom = seal(Some((key, bit)), None);
        let disjoint_word = other_words()
            .find(|(other, _)| {
                let other = partition(*other);
                let partition = partition(key);
                // The low three bits alone could not exclude this scope.
                other != partition && other % 8 == partition % 8
            })
            .unwrap();
        let disjoint = seal(Some(disjoint_word), Some(bottom.clone()));
        let mut reader = PublishedValueArenaBuilder::new();
        reader.retained_backings.first_row_index = Some(disjoint);
        reader.visits = NODE_LIMIT - 1;
        assert_eq!(
            reader
                .merge_imported_word(&mut BackingWords::default(), key, bit)
                .unwrap(),
            1,
        );
        assert_eq!(reader.charged_visits(), NODE_LIMIT);

        let gap = seal(None, Some(seal(None, Some(bottom))));
        let same_partition = other_words()
            .find(|(other, _)| partition(*other) == partition(key))
            .unwrap();
        let overlay = seal(Some(same_partition), Some(gap));
        let head = seal(None, Some(overlay));

        for visits in [2, 1] {
            let mut reader = PublishedValueArenaBuilder::new();
            reader.retained_backings.first_row_index = Some(head.clone());
            reader.visits = NODE_LIMIT - visits;
            let repeated = reader.merge_imported_word(&mut BackingWords::default(), key, bit);
            if visits == 2 {
                assert_eq!(repeated.unwrap(), 1);
            } else {
                assert!(matches!(
                    repeated,
                    Err(PublishedValueError::Limit("visits"))
                ));
            }
            assert_eq!(reader.charged_visits(), NODE_LIMIT);
        }

        let new_bit = word(2).1;
        let combined = seal(Some((key, new_bit)), Some(head));
        let mut reader = PublishedValueArenaBuilder::new();
        reader.retained_backings.first_row_index = Some(seal(None, Some(combined)));
        reader.visits = NODE_LIMIT - 1;
        assert_eq!(
            reader
                .merge_imported_word(&mut BackingWords::default(), key, bit | new_bit)
                .unwrap(),
            2,
        );
        assert_eq!(reader.charged_visits(), NODE_LIMIT);
    }

    #[test]
    fn recent_imported_words_cover_only_admitted_bits_in_the_active_union() {
        let word =
            |ordinal| RowBacking::file_store_word(std::num::NonZeroU32::new(ordinal).unwrap(), 1);
        let (key, bit) = word(1);
        let (_, second_bit) = word(2);
        let mut draft = PublishedValueArenaBuilder::new();
        let mut shared = SharedBackingReuse::default();
        let mut count = |draft: &mut PublishedValueArenaBuilder, bits| {
            draft.count_backing_word_reuse([(key, bits)], &mut shared, BackingRoute::Arena)
        };
        count(&mut draft, bit).unwrap();
        let work = draft.charged_visits();
        count(&mut draft, bit).unwrap();
        assert_eq!(draft.charged_visits(), work);

        count(&mut draft, second_bit).unwrap();
        assert!(draft.charged_visits() > work);
        draft.visits = NODE_LIMIT;
        count(&mut draft, bit | second_bit).unwrap();
        assert_eq!(draft.charged_visits(), NODE_LIMIT);
        assert_eq!(shared.row_backing_visits, 3);

        draft.freeze_region_closure_index(None);
        assert!(matches!(
            draft.count_backing_word_reuse([(key, bit)], &mut shared, BackingRoute::Arena),
            Err(PublishedValueError::Limit("visits"))
        ));
    }

    #[test]
    fn allocation_membership_preserves_guarded_hits_across_merged_scopes() {
        let first = Box::new(1u64);
        let second = Box::new(2u64);
        let first = Backing::NameTable(std::ptr::from_ref(first.as_ref()) as usize);
        let second = Backing::PackedEdges(std::ptr::from_ref(second.as_ref()) as usize);
        let make_index = |backing, previous| {
            use super::super::import_accounting::tests::leaf;

            let mut draft = PublishedValueArenaBuilder::new();
            draft.keep_region_row_backing_index = true;
            draft.track_regional_row_overlaps();
            draft.retained_backings.first_row_index = previous;
            for _ in 0..4 {
                draft.record_admitted_arena(leaf(4).identity());
            }
            draft
                .admit_backing(
                    &mut SharedBackingReuse::default(),
                    backing,
                    2,
                    16,
                    BackingRoute::Arena,
                )
                .unwrap();
            let mut lookup = draft
                .take_region_row_backing_index(&Default::default())
                .unwrap()
                .unwrap();
            draft.bind_region_closure_index(&mut lookup);
            ImportedRowIndex {
                arena: None,
                lookup,
                full_closure: true,
            }
        };
        let index = make_index(second, Some(make_index(first, None)));
        assert!(matches!(
            index.lookup.allocation_presence,
            ProofMembership::Union(_)
        ));
        for backing in [first, second] {
            assert!(
                index
                    .lookup
                    .allocation_presence
                    .might_contain(RowFingerprint::from_hash(fxhash::hash64(&backing)))
            );
        }
        let mut child = PublishedValueArenaBuilder::new();
        child.retained_backings.first_row_index = Some(index);
        let mut shared = SharedBackingReuse::default();
        for backing in [first, second] {
            child
                .admit_backing(&mut shared, backing, 2, 16, BackingRoute::Arena)
                .unwrap();
        }
        assert_eq!(shared.remove_from(4), Some(0));
        assert_eq!(shared.backing_bytes, 32);
        assert!(child.retained_backings.seen.is_empty());
    }

    #[test]
    fn sealed_arena_ordinals_reject_newer_guards_even_when_the_filter_matches() {
        use super::super::import_accounting::tests::leaf;

        let local = leaf(4);
        let inherited = leaf(4);
        let anchor = leaf(4);
        let newer = leaf(4);
        let seal = |arena: &PublishedValueArena, previous, anchor| {
            let mut draft = PublishedValueArenaBuilder::new();
            draft.track_regional_row_overlaps();
            draft.keep_region_row_backing_index = true;
            draft.retained_backings.first_row_index = previous;
            draft.record_admitted_arena(arena.identity());
            let mut lookup = draft
                .take_region_row_backing_index(&Default::default())
                .unwrap()
                .unwrap();
            let presence = Arc::get_mut(&mut lookup)
                .unwrap()
                .closure_presence
                .as_mut()
                .unwrap();
            presence.words.fill(u64::MAX);
            presence.occupied = u16::MAX;
            draft.bind_region_closure_index(&mut lookup);
            ImportedRowIndex {
                arena: anchor,
                lookup,
                full_closure: true,
            }
        };
        let previous = seal(&inherited, None, Some(anchor.clone()));
        let mut draft = PublishedValueArenaBuilder::new();
        draft.retained_backings.first_row_index = Some(seal(&local, Some(previous), None));
        for arena in [&local, &inherited, &anchor] {
            assert!(
                draft
                    .inherited_guard(ClosureKey::Arena(&arena.identity()))
                    .unwrap()
            );
        }
        draft.visits = NODE_LIMIT;
        assert!(
            !draft
                .inherited_guard(ClosureKey::Arena(&newer.identity()))
                .unwrap()
        );
        assert_eq!(draft.charged_visits(), NODE_LIMIT);
        assert!(!draft.failed_budget);
    }

    #[test]
    fn mapping_authority_reuses_repeats_and_checks_the_first_paid_occurrence() {
        let source = retained_facts::tests::source(16);
        let mapping = &source.data().root.repository_mapping;
        let backing_bytes = std::mem::size_of_val(mapping.as_ref());
        let mut draft = PublishedValueArenaBuilder::new();
        retained_facts::tests::code(&mut draft, source.clone());
        let mut shared = SharedBackingReuse::default();
        let count =
            |draft: &mut PublishedValueArenaBuilder, shared: &mut SharedBackingReuse, paid| {
                let visits = draft.charged_visits();
                let rows = shared.mapping_rows;
                let bytes = shared.backing_bytes;
                draft
                    .count_source_backing_reuse(&source, paid, shared)
                    .unwrap();
                (
                    draft.charged_visits() - visits,
                    shared.mapping_rows - rows,
                    shared.backing_bytes - bytes,
                )
            };
        let (initial, rows, bytes) = count(&mut draft, &mut shared, false);
        assert!(initial >= 2);
        assert_eq!((rows, bytes), (16, 0));
        assert_eq!(count(&mut draft, &mut shared, false), (0, 32, 0));
        assert_eq!(count(&mut draft, &mut shared, true), (1, 32, backing_bytes));
        assert_eq!(
            count(&mut draft, &mut shared, true),
            (0, 32, 2 * backing_bytes)
        );

        let distinct = CallableSourceAuthority::new(source.data().clone()).unwrap();
        assert!(!distinct.shares_storage_with(&source));
        retained_facts::tests::code(&mut draft, distinct.clone());
        let visits = draft.charged_visits();
        draft
            .count_source_backing_reuse(&distinct, true, &mut shared)
            .unwrap();
        assert_eq!(draft.charged_visits() - visits, 2);
    }
}
