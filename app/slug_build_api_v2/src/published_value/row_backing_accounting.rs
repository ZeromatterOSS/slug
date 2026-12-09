//! A dense list of immutable allocations guarded by checked rows of one arena.
use std::collections::hash_map::Entry;
use std::mem::size_of;
use std::num::NonZeroU32;

use starlark_map::StarlarkHashValue;

use super::backing_accounting::ClosurePresence;
use super::backing_accounting::ImportedRowIndex;
use super::backing_accounting::RegionClosureIndex;
use super::backing_accounting::table_storage_bytes;
use super::owner_file_stores::FileStore;
use super::owner_file_stores::FileStoreBackingProof;
use super::*;
use crate::AnalysisArtifact;
use crate::AnalysisValue;
use crate::AnalysisValueKind;
use crate::CcHeaderInfo;
use crate::FilesToRunProvider;
use crate::ProviderValue;
use crate::RetainedRunfiles;

#[derive(Debug, Default)]
pub(super) struct LocalRowBackings {
    index: RowBackingIndex,
    proofs: RowBackings,
    backing_word_index: LocalBackingWordIndex,
    backing_word_fingerprints: usize,
    presence: ProofMembership,
    inherited_memo_rows: usize,
    recent_rows: [RecentBackingIndices<4>; RowBackingKind::COUNT],
    recent_words: [RecentBackingIndices<8>; BackingWordKind::COUNT],
    header_dependencies: HeaderDependencyWalk,
}

#[derive(Debug, Default)]
struct HeaderDependencyWalk {
    // Only entries in the active row's epoch can suppress a slice encounter.
    seen: fxhash::FxHashMap<usize, u32>,
    epoch: u32,
    pending: Vec<CcHeaderInfo>,
}

#[derive(Debug, Clone, Copy, Allocative)]
struct LocalBackingIndex(NonZeroU32);

impl LocalBackingIndex {
    fn new(index: usize) -> Result<Self, PublishedValueError> {
        u32::try_from(index + 1)
            .ok()
            .and_then(NonZeroU32::new)
            .map(Self)
            .ok_or(PublishedValueError::Limit("local row backing index"))
    }

    fn index(self) -> usize {
        (self.0.get() - 1) as usize
    }
}

#[derive(Debug, Default, Allocative)]
pub(super) struct LocalBackingWordIndex(fxhash::FxHashMap<BackingWordKey, LocalBackingIndex>);

impl LocalBackingWordIndex {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn find(&self, rows: &RowBackings, key: BackingWordKey) -> Option<u64> {
        let entry = self.0.get(&key)?;
        let (stored, bits) = rows.backing_words.get(entry.index())?;
        (*stored == key).then_some(*bits)
    }

    pub(super) fn storage_bytes(&self) -> usize {
        table_storage_bytes::<(BackingWordKey, LocalBackingIndex)>(self.0.capacity())
    }
}

// Ordinals into the guarded dense list. Recently admitted proofs share this
// direct lookup path.
#[derive(Debug)]
struct RecentBackingIndices<const CAPACITY: usize>([Option<LocalBackingIndex>; CAPACITY]);

impl<const CAPACITY: usize> Default for RecentBackingIndices<CAPACITY> {
    fn default() -> Self {
        Self([None; CAPACITY])
    }
}

impl<const CAPACITY: usize> RecentBackingIndices<CAPACITY> {
    fn find(
        &self,
        mut matches: impl FnMut(LocalBackingIndex) -> bool,
    ) -> Option<(usize, LocalBackingIndex)> {
        self.0
            .iter()
            .copied()
            .enumerate()
            .find_map(|(position, entry)| {
                let entry = entry?;
                matches(entry).then_some((position, entry))
            })
    }

    fn use_recent(
        &mut self,
        matches: impl FnMut(LocalBackingIndex) -> bool,
    ) -> Option<LocalBackingIndex> {
        let (position, entry) = self.find(matches)?;
        self.0[..=position].rotate_right(1);
        Some(entry)
    }

    fn remember(&mut self, entry: LocalBackingIndex) {
        self.0.rotate_right(1);
        self.0[0] = Some(entry);
    }
}

#[derive(Debug, Default, Allocative)]
struct RegionalBackingEntry {
    local: Option<LocalBackingIndex>,
    imported: Option<RowBackingBody>,
}

#[derive(Debug, Allocative)]
enum RowBackingIndex {
    Local(fxhash::FxHashMap<usize, LocalBackingIndex>),
    Regional(fxhash::FxHashMap<usize, RegionalBackingEntry>),
}

impl Default for RowBackingIndex {
    fn default() -> Self {
        Self::Local(fxhash::FxHashMap::default())
    }
}

impl RowBackingIndex {
    fn local(&self, key: usize) -> Option<LocalBackingIndex> {
        self.proofs(key).0
    }

    fn proofs(&self, key: usize) -> (Option<LocalBackingIndex>, Option<RowBackingBody>) {
        match self {
            Self::Local(entries) => (entries.get(&key).copied(), None),
            Self::Regional(entries) => entries
                .get(&key)
                .map_or((None, None), |entry| (entry.local, entry.imported)),
        }
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn len(&self) -> usize {
        match self {
            Self::Local(entries) => entries.len(),
            Self::Regional(entries) => entries.len(),
        }
    }
}

#[derive(Debug, Allocative)]
pub(in crate::published_value) struct RegionRowBackingIndex {
    index: RowBackingIndex,
    pub(super) closure: Option<RegionClosureIndex>,
    pub(super) previous: Option<ImportedRowIndex>,
    coverage: usize,
    paid_prefix_bytes: usize,
    presence: ProofMembership,
    pub(super) allocation_presence: ProofMembership,
    pub(super) closure_presence: Option<ClosurePresence>,
}

// The arena's immutable proof owns some of its imported arenas. Keep the
// Send/Sync boundary here so consumers needn't expand that recursive type.
pub(in crate::published_value) trait SealedRowIndex:
    fmt::Debug + Allocative + Send + Sync
{
    fn proof(&self) -> &RegionRowBackingIndex;
    fn owned_proof(self: Arc<Self>) -> Arc<RegionRowBackingIndex>;
}

impl SealedRowIndex for RegionRowBackingIndex {
    fn proof(&self) -> &RegionRowBackingIndex {
        self
    }

    fn owned_proof(self: Arc<Self>) -> Arc<RegionRowBackingIndex> {
        self
    }
}

const PRESENCE_WORDS: usize = 256;

#[derive(Clone, Debug, Default, Allocative)]
pub(super) enum ProofMembership {
    #[default]
    Empty,
    Filter(Arc<ProofPresence>),
    Union([Arc<ProofPresence>; 2]),
    Unavailable,
}

#[derive(Debug, Allocative)]
pub(super) struct ProofPresence {
    words: [u64; PRESENCE_WORDS],
    occupied: [u64; PRESENCE_WORDS / 64],
}

impl Default for ProofPresence {
    fn default() -> Self {
        Self {
            words: [0; PRESENCE_WORDS],
            occupied: [0; PRESENCE_WORDS / 64],
        }
    }
}

impl ProofMembership {
    fn filters(&self) -> &[Arc<ProofPresence>] {
        match self {
            Self::Filter(mask) => std::slice::from_ref(mask),
            Self::Union(masks) => masks,
            Self::Empty | Self::Unavailable => &[],
        }
    }

    fn new_bytes(&self, prior: Option<&Self>) -> usize {
        let inherited = prior.map_or(&[][..], ProofMembership::filters);
        let new = self
            .filters()
            .iter()
            .filter(|filter| !inherited.iter().any(|old| Arc::ptr_eq(filter, old)))
            .count();
        new * (size_of::<ProofPresence>() + 2 * size_of::<usize>())
    }

    pub(super) fn might_contain(&self, fingerprint: RowFingerprint) -> bool {
        match self {
            Self::Unavailable => true,
            _ => self
                .filters()
                .iter()
                .any(|mask| mask.might_contain(fingerprint)),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct RowFingerprint([(usize, u64); 2]);

impl RowFingerprint {
    pub(super) fn new(key: usize, kind: RowBackingKind) -> Self {
        Self::from_hash(fxhash::hash64(&(kind, key)))
    }

    pub(super) fn backing_word(key: BackingWordKey) -> Self {
        Self::from_hash(fxhash::hash64(&key))
    }

    pub(super) fn from_hash(hash: u64) -> Self {
        // Mix the aligned address bits before selecting the two filter lanes.
        // FxHash's low bits alone cluster allocations with the same alignment.
        let hash = StarlarkHashValue::hash_64(hash).get();
        Self([hash, hash >> 16].map(|part| {
            let bit = part as usize % (PRESENCE_WORDS * u64::BITS as usize);
            (bit / u64::BITS as usize, 1 << (bit % u64::BITS as usize))
        }))
    }
}

impl ProofPresence {
    fn add(&mut self, fingerprint: RowFingerprint) {
        for (word, bit) in fingerprint.0 {
            self.words[word] |= bit;
            self.occupied[word / 64] |= 1 << (word % 64);
        }
    }

    fn might_contain(&self, fingerprint: RowFingerprint) -> bool {
        fingerprint
            .0
            .into_iter()
            .all(|(word, bit)| self.words[word] & bit != 0)
    }
}

impl RegionRowBackingIndex {
    pub(super) fn sealed_storage_bytes(&self) -> Option<(usize, usize)> {
        let closure = self.closure.as_ref()?;
        if self.coverage == 0 {
            return None;
        }
        let (previous_index, prefix_bytes) = if let Some(previous) = &self.previous {
            if !previous.full_closure {
                return None;
            }
            // A named arena already pays for its own sealed index. A
            // pre-audited draft prefix can also move into the retained
            // certificate after its full storage has been paid.
            let named = previous
                .arena
                .as_ref()
                .and_then(|arena| arena.0.sealed_row_index.as_ref())
                .is_some_and(|sealed| std::ptr::eq(sealed.proof(), previous.lookup.as_ref()));
            let bytes = if named {
                0
            } else {
                previous.lookup.paid_prefix_bytes
            };
            if !named && bytes == 0 {
                return None;
            }
            (Some(previous.lookup.as_ref()), bytes)
        } else {
            (None, 0)
        };
        let presence_bytes = self
            .presence
            .new_bytes(previous_index.map(|index| &index.presence))
            + self
                .allocation_presence
                .new_bytes(previous_index.map(|index| &index.allocation_presence));
        let rows = match &self.index {
            RowBackingIndex::Local(entries) => {
                table_storage_bytes::<(usize, LocalBackingIndex)>(entries.capacity())
            }
            RowBackingIndex::Regional(entries) => {
                table_storage_bytes::<(usize, RegionalBackingEntry)>(entries.capacity())
            }
        };
        let (backing_scratch, guards) = closure.storage_bytes();
        let scratch =
            size_of::<Self>() + 2 * size_of::<usize>() + rows + backing_scratch + presence_bytes;
        Some((scratch + prefix_bytes, guards))
    }

    pub(super) fn merge_coverage(&self) -> Option<usize> {
        // Optional row and allocation filters can be dropped on composition.
        // Their cost should not prevent borrowing the exact sealed proof.
        (self.coverage > self.closure_merge_work()).then_some(self.coverage)
    }

    fn closure_merge_work(&self) -> usize {
        self.closure_presence
            .as_ref()
            .map_or(0, ClosurePresence::merge_work)
    }

    pub(super) fn coverage(&self) -> usize {
        self.coverage
    }

    pub(super) fn might_contain_backing(&self, fingerprint: RowFingerprint) -> bool {
        self.presence.might_contain(fingerprint)
    }

    pub(super) fn lookup_row(
        &self,
        rows: Option<&RowBackings>,
        key: usize,
        kind: RowBackingKind,
        full_closure: bool,
    ) -> Option<RowBackingBody> {
        let (local, imported) = self.index.proofs(key);
        if full_closure && imported.is_some_and(|body| body.kind == kind) {
            return imported;
        }
        let row = rows?.entries.get(local?.index())?;
        (row.key == key && row.body.kind == kind && (!full_closure || row.body.visits != 0))
            .then_some(row.body)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, allocative::Allocative)]
pub(super) enum RowBackingKind {
    FileStore,
    CanonicalLabel,
    ArtifactOutput,
    SourceArtifact,
    HeaderDependencies,
    ProviderIdentity,
    RepositoryName,
    PackagePath,
}

impl RowBackingKind {
    const COUNT: usize = Self::PackagePath as usize + 1;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, allocative::Allocative)]
pub(super) struct RowBackingBody {
    pub(super) visits: u32,
    pub(super) kind: RowBackingKind,
}

#[derive(Clone, Copy)]
pub(super) enum RegionalImportRow {
    First,
    Repeated,
    OtherKind,
}

#[derive(Debug, allocative::Allocative)]
pub(super) struct RowBacking {
    // The arena's checked rows keep the addressed allocation alive.
    pub(super) key: usize,
    pub(super) body: RowBackingBody,
}

#[derive(Debug, Default, allocative::Allocative)]
pub(in crate::published_value) struct RowBackings {
    pub(super) entries: Vec<RowBacking>,
    pub(super) repeated_visits: usize,
    pub(super) backing_words: Vec<BackingWord>,
}

impl RowBackings {
    pub(in crate::published_value) fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.backing_words.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len() + self.backing_words.len()
    }
}

/// The owning value guards each backing identified by a scope and ordinal.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Allocative)]
pub(super) struct BackingWordKey {
    scope: usize,
    word: u32,
    visits: u8,
    kind: BackingWordKind,
}

impl BackingWordKey {
    pub(super) fn visits(self) -> u32 {
        u32::from(self.visits)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Allocative)]
enum BackingWordKind {
    SourceArtifact,
    TargetName,
    ArtifactOutput,
    FileStore,
    ProviderIdentity,
    HeaderDependencies,
    DerivedArtifactValue,
}

impl BackingWordKind {
    const COUNT: usize = Self::DerivedArtifactValue as usize + 1;
}

pub(super) type BackingWord = (BackingWordKey, u64);
pub(super) type BackingWords = fxhash::FxHashMap<BackingWordKey, u64>;

/// Recent complete words in the current import union, including its seed.
#[derive(Debug, Default)]
pub(super) struct RecentImportedWords([Option<BackingWord>; BackingWordKind::COUNT]);

impl RecentImportedWords {
    pub(super) fn covers(&self, key: BackingWordKey, bits: u64) -> bool {
        self.0[key.kind as usize]
            .is_some_and(|(stored, covered)| stored == key && bits & !covered == 0)
    }

    pub(super) fn remember(&mut self, key: BackingWordKey, covered: u64) {
        self.0[key.kind as usize] = Some((key, covered));
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct ArtifactBackingBits {
    pub(super) artifact: Option<BackingWord>,
    pub(super) derived_value: Option<BackingWord>,
    target: Option<BackingWord>,
}

impl ArtifactBackingBits {
    pub(super) fn words(self, include_source_names: bool) -> [Option<BackingWord>; 3] {
        [
            self.artifact,
            self.derived_value,
            self.target.filter(|_| include_source_names),
        ]
    }

    pub(super) fn visits(self) -> u32 {
        self.words(true)
            .into_iter()
            .flatten()
            .map(|(key, _)| key.visits())
            .sum()
    }
}

fn backing_bit((scope, ordinal): (usize, u32), kind: BackingWordKind, visits: u8) -> BackingWord {
    (
        BackingWordKey {
            scope,
            word: ordinal / u64::BITS,
            visits,
            kind,
        },
        1 << (ordinal % u64::BITS),
    )
}

impl RowBacking {
    pub(super) fn new(key: usize, kind: RowBackingKind, visits: u32) -> Self {
        Self {
            key,
            body: RowBackingBody { kind, visits },
        }
    }

    pub(super) fn file_store_word(ordinal: NonZeroU32, visits: u8) -> BackingWord {
        backing_bit((0, ordinal.get()), BackingWordKind::FileStore, visits)
    }

    pub(super) fn derived_value_word(value: &AnalysisValue) -> Option<BackingWord> {
        // The native wrapper and artifact record own the same allocation.
        value
            .derived_artifact_ordinal()
            .map(|ordinal| backing_bit((0, ordinal), BackingWordKind::DerivedArtifactValue, 2))
    }

    fn label_text(
        label: &slug_identity_v2::CanonicalLabel,
    ) -> ([Option<Self>; 2], Option<BackingWord>) {
        let repository = label
            .package()
            .repo()
            .storage_identity()
            .map(|key| Self::new(key, RowBackingKind::RepositoryName, 1));
        let package = label
            .package()
            .package()
            .storage_identity()
            .map(|key| Self::new(key, RowBackingKind::PackagePath, 1));
        let target = label
            .target()
            .source_name_slot()
            .map(|slot| backing_bit(slot, BackingWordKind::TargetName, 1));
        ([repository, package], target)
    }

    pub(super) fn source_artifact(
        value: &AnalysisValue,
    ) -> Option<(Self, [Option<Self>; 2], ArtifactBackingBits)> {
        let (key, label) = value.source_artifact_backing()?;
        let ([repository, package], target) = Self::label_text(label);
        let artifact = Self::new(
            key,
            RowBackingKind::SourceArtifact,
            source_artifact_visits(label)
                - u32::from(repository.is_some())
                - u32::from(package.is_some())
                - u32::from(target.is_some()),
        );
        let bits = ArtifactBackingBits {
            artifact: value.source_artifact_ordinal().map(|slot| {
                // A source label has at most four text slots alongside the
                // artifact and its wrapper.
                debug_assert!(artifact.body.visits <= 6);
                backing_bit(
                    slot,
                    BackingWordKind::SourceArtifact,
                    artifact.body.visits as u8,
                )
            }),
            derived_value: None,
            target,
        };
        Some((artifact, [repository, package], bits))
    }

    pub(super) fn artifact(
        value: &AnalysisValue,
    ) -> Result<([Option<Self>; 3], ArtifactBackingBits), PublishedValueError> {
        match value.kind() {
            AnalysisValueKind::Artifact(AnalysisArtifact::Derived { owner, output }) => {
                // Output ordinals share one domain for the process. The kind
                // distinguishes these words from workspace-scoped source Files.
                let word = output.backing_ordinal().map(|ordinal| {
                    backing_bit((0, ordinal.get()), BackingWordKind::ArtifactOutput, 1)
                });
                Ok((
                    [
                        Some(Self::canonical_label(owner.label_owner())),
                        owner
                            .toolchain_execution_platform()
                            .map(Self::canonical_label),
                        word.is_none().then(|| {
                            Self::new(output.storage_identity(), RowBackingKind::ArtifactOutput, 1)
                        }),
                    ],
                    ArtifactBackingBits {
                        artifact: word,
                        derived_value: Self::derived_value_word(value),
                        target: None,
                    },
                ))
            }
            AnalysisValueKind::Artifact(AnalysisArtifact::Source(_)) => {
                let (artifact, [repository, package], bits) = Self::source_artifact(value)
                    .ok_or(PublishedValueError::Invalid("source artifact backing"))?;
                Ok((
                    [
                        bits.artifact.is_none().then_some(artifact),
                        repository,
                        package,
                    ],
                    bits,
                ))
            }
            _ => Ok(([None, None, None], ArtifactBackingBits::default())),
        }
    }

    pub(super) fn canonical_label(label: &Arc<slug_identity_v2::CanonicalLabel>) -> Self {
        Self::new(
            Arc::as_ptr(label) as usize,
            RowBackingKind::CanonicalLabel,
            super::super::native::label_visits(label),
        )
    }
}

pub(super) fn source_artifact_visits(label: &slug_identity_v2::CanonicalLabel) -> u32 {
    2 + super::super::native::label_visits(label)
}

#[derive(Clone, Copy)]
enum RowBackingPass {
    Validate,
    Collect,
    Both,
}

impl PublishedValueArenaBuilder {
    pub(super) fn track_regional_row_overlaps(&mut self) {
        self.local_row_backings.index = RowBackingIndex::Regional(fxhash::FxHashMap::default());
        self.local_row_backings.recent_rows = Default::default();
        self.retained_backings.regional_row_overlaps = Some(0);
    }

    pub(super) fn register_regional_import_row(
        &mut self,
        row: &RowBacking,
    ) -> Result<Option<RegionalImportRow>, PublishedValueError> {
        let RowBackingIndex::Regional(entries) = &self.local_row_backings.index else {
            return Ok(None);
        };
        let has_entries = !entries.is_empty();
        let entry = if has_entries {
            entries.get(&row.key)
        } else {
            None
        };
        let imported = entry.and_then(|entry| entry.imported);
        if let Some(imported) = imported.filter(|body| body.kind == row.body.kind) {
            if imported.visits != row.body.visits {
                return Err(PublishedValueError::Invalid("shared backing visit proof"));
            }
            return Ok(Some(RegionalImportRow::Repeated));
        }
        let local = entry.and_then(|entry| entry.local);
        let needs_growth = entries.len() == entries.capacity() && entry.is_none();
        let inherited = self.matches_previous_regional_row(row, imported.is_some())?;
        if imported.is_some() {
            return Ok(Some(if inherited {
                RegionalImportRow::Repeated
            } else {
                RegionalImportRow::OtherKind
            }));
        }
        if inherited
            && (needs_growth
                || !self
                    .retained_backings
                    .first_row_index
                    .as_ref()
                    .is_some_and(|index| index.full_closure))
        {
            // An exact hit does not require another allocation. Only keep a
            // memo when the admitted table already has room and its owning
            // closure keeps the proof alive.
            return Ok(Some(RegionalImportRow::Repeated));
        }
        if needs_growth {
            if has_entries {
                self.charge_visit()?;
            }
            self.charge_backing_growth::<usize, RegionalBackingEntry>(
                self.local_row_backings.index.len(),
            )?;
        }
        let RowBackingIndex::Regional(entries) = &mut self.local_row_backings.index else {
            unreachable!("regional backing index");
        };
        entries.entry(row.key).or_default().imported = Some(row.body);
        if inherited {
            self.local_row_backings.inherited_memo_rows += usize::from(local.is_none());
            // A local row has already checked this exact inherited scope.
            return Ok(Some(RegionalImportRow::Repeated));
        }
        self.record_regional_row_presence(row)?;
        if let Some(local) = local {
            self.match_local_backing_index(row, local)?;
        }
        Ok(Some(RegionalImportRow::First))
    }

    pub(super) fn match_regional_local_row(
        &mut self,
        import: &RowBacking,
    ) -> Result<(), PublishedValueError> {
        let Some(index) = self.local_row_backings.index.local(import.key) else {
            return Ok(());
        };
        self.match_local_backing_index(import, index)
    }

    fn match_local_backing_index(
        &mut self,
        import: &RowBacking,
        index: LocalBackingIndex,
    ) -> Result<(), PublishedValueError> {
        let row = &self.local_row_backings.proofs.entries[index.index()];
        if row.body.visits != 0 && row.body.kind == import.body.kind {
            if row.body.visits != import.body.visits {
                return Err(PublishedValueError::Invalid("shared backing visit proof"));
            }
            self.record_regional_row_overlap(import.body.visits)?;
        }
        Ok(())
    }

    fn match_regional_import_row(
        &mut self,
        row: &RowBacking,
        prior: Option<RowBackingBody>,
    ) -> Result<(), PublishedValueError> {
        if row.body.visits != 0 {
            let matched = match prior {
                Some(prior) if prior.kind == row.body.kind => {
                    if prior.visits != row.body.visits {
                        return Err(PublishedValueError::Invalid("shared backing visit proof"));
                    }
                    true
                }
                _ => self.matches_previous_regional_row(row, prior.is_some())?,
            };
            if matched {
                self.record_regional_row_overlap(row.body.visits)?;
            }
        }
        Ok(())
    }

    pub(super) fn index_row_backings(
        &mut self,
        row: &PublishedNode,
    ) -> Result<Option<retained_facts::RowFacts>, PublishedValueError> {
        // The checked capture still verifies row dependencies. Only the
        // destination can deduplicate the backings that its rows retain.
        let pass = if self.capture_regions.is_some() {
            RowBackingPass::Validate
        } else {
            RowBackingPass::Both
        };
        self.inspect_row_backings(row, pass)
    }

    pub(super) fn complete_deferred_rows(&mut self) -> Result<(), PublishedValueError> {
        // An aggregate seal can consume a tracked draft too. Collect the
        // backings into that destination before computing its certificate.
        if self.capture_regions.is_some() {
            for index in 0..self.rows.len() {
                self.charge_visit()?;
                let row = self.rows[index]
                    .take()
                    .ok_or(PublishedValueError::Invalid("incomplete row"))?;
                let result = (|| {
                    if let PublishedNode::Function(function) = &row {
                        self.admit_deferred_function_owner(function.symbol.owner())?;
                    }
                    self.inspect_row_backings(&row, RowBackingPass::Collect)
                })();
                self.rows[index] = Some(row);
                result?;
            }
        }
        Ok(())
    }

    fn inspect_row_backings(
        &mut self,
        row: &PublishedNode,
        pass: RowBackingPass,
    ) -> Result<Option<retained_facts::RowFacts>, PublishedValueError> {
        let validate = !matches!(pass, RowBackingPass::Collect);
        let collect = !matches!(pass, RowBackingPass::Validate);
        match row {
            PublishedNode::SourceArtifact(file) => match &file.0 {
                SourceArtifactStorage::Anchor { value, .. } if collect => {
                    let (backing, texts, bits) = RowBacking::source_artifact(value)
                        .ok_or(PublishedValueError::Invalid("source artifact backing"))?;
                    if bits.artifact.is_none() {
                        self.index_row_backing(backing)?;
                    }
                    for text in texts.into_iter().flatten() {
                        self.index_row_backing(text)?;
                    }
                    self.index_backing_words(bits)?;
                }
                SourceArtifactStorage::Local(id) if validate => {
                    if !matches!(
                        self.node(*id)?,
                        PublishedNode::SourceArtifact(PublishedSourceArtifact(
                            SourceArtifactStorage::Anchor { .. }
                        ))
                    ) {
                        return Err(PublishedValueError::Invalid("source artifact anchor"));
                    }
                }
                _ => {}
            },
            PublishedNode::Native(atom) if collect => match atom.value().kind() {
                AnalysisValueKind::Label(label) => {
                    let (texts, target) = RowBacking::label_text(label);
                    for text in texts.into_iter().flatten() {
                        self.index_row_backing(text)?;
                    }
                    if let Some(target) = target {
                        self.index_backing_word(target)?;
                    }
                }
                AnalysisValueKind::Depset(files) => {
                    self.index_file_store(FileStore::Files(files))?
                }
                AnalysisValueKind::Runfiles(runfiles) if !runfiles.uses_canonical_empty() => {
                    self.index_runfiles(runfiles.retained())?
                }
                AnalysisValueKind::Artifact(_) => {
                    let (backings, bits) = RowBacking::artifact(atom.value())?;
                    for backing in backings.into_iter().flatten() {
                        self.index_row_backing(backing)?;
                    }
                    self.index_backing_words(bits)?;
                }
                AnalysisValueKind::CcHeaderInfo(headers) => {
                    let slots = self.index_header_dependencies(headers)?;
                    // The wrapper and root body are separate facts from the
                    // slots in its physical closure's dependency slices.
                    if slots
                        .checked_add(2)
                        .is_none_or(|visits| visits > atom.retained_visits())
                    {
                        return Err(PublishedValueError::Invalid("header dependency facts"));
                    }
                }
                _ => {}
            },
            PublishedNode::Provider(provider) if collect => {
                if let Some(identity) = provider.identity.as_ref().user_id() {
                    self.index_provider_identity(identity)?;
                }
                if let Some(files) = &provider.files_to_run {
                    self.index_files_to_run(&files.0)?;
                }
            }
            PublishedNode::ProviderConstructor(constructor) if collect => {
                self.index_provider_identity(&constructor.id)?;
            }
            PublishedNode::FileTarget(target) => match &target.default {
                FileTargetDefault::View(default) if validate => {
                    self.charge_visit()?;
                    let files = self
                        .retained_file_default_view(*default)
                        .ok_or(PublishedValueError::Invalid("file target default view"))?;
                    if target.identity.is_none()
                        && PublishedFileTarget::source_label(files).is_none()
                    {
                        return Err(PublishedValueError::Invalid("file target source identity"));
                    }
                }
                FileTargetDefault::Source(files) if collect => {
                    if let Some(ordinal) = files.packed_store() {
                        let leaf = files
                            .value()
                            .inline_leaf()
                            .ok_or(PublishedValueError::Invalid("prepared source file store"))?;
                        let (rows, bits) = RowBacking::artifact(leaf)?;
                        self.index_file_backings(
                            rows.into_iter().flatten(),
                            bits,
                            Some(RowBacking::file_store_word(ordinal, 1)),
                        )?;
                    } else {
                        self.index_file_store(FileStore::Files(files.value()))?;
                    }
                }
                _ => {}
            },
            PublishedNode::ConfiguredTarget {
                identity,
                providers,
            } => {
                let mut facts = validate.then(|| {
                    retained_facts::RowFacts::configured_target(identity, providers.len())
                });
                for provider in &**providers {
                    self.charge_visit()?;
                    if validate
                        && let PublishedTargetProvider::FileDefault(default) = provider
                        && self.retained_file_default_view(*default).is_none()
                    {
                        return Err(PublishedValueError::Invalid("file default view"));
                    }
                    let PublishedTargetProvider::Native { provider, .. } = provider else {
                        continue;
                    };
                    if let Some(facts) = &mut facts {
                        facts.add_native_provider(provider.retained_visits());
                    }
                    if !collect {
                        continue;
                    }
                    match provider.value() {
                        ProviderValue::DefaultInfo(default) => {
                            if default.has_details() {
                                self.index_file_store(FileStore::Files(default.files()))?;
                                self.index_runfiles(default.default_runfiles())?;
                                self.index_runfiles(default.data_runfiles())?;
                            }
                            self.index_files_to_run(default.files_to_run())?;
                        }
                        ProviderValue::FilesToRunProvider(files) => {
                            self.index_files_to_run(files)?
                        }
                        ProviderValue::OutputGroupInfo(groups) => {
                            for (_, files) in groups.groups() {
                                self.index_file_store(FileStore::Files(files))?;
                            }
                        }
                        _ => {}
                    }
                }
                return Ok(facts);
            }
            _ => {}
        }
        Ok(None)
    }

    fn index_files_to_run(
        &mut self,
        files: &FilesToRunProvider,
    ) -> Result<(), PublishedValueError> {
        self.index_file_store(FileStore::Files(files.files()))?;
        if let Some(support) = &files.support {
            self.index_runfiles(&support.runfiles)?;
        }
        Ok(())
    }

    fn index_provider_identity(
        &mut self,
        identity: &crate::ProviderId,
    ) -> Result<(), PublishedValueError> {
        let bytes = identity.retained_identity_bytes();
        if let Some(ordinal) = identity.backing_ordinal() {
            let word = backing_bit((0, ordinal.get()), BackingWordKind::ProviderIdentity, 1);
            self.index_backing_word_with_bytes(word, bytes)
        } else {
            self.index_row_backing_and_bytes(
                RowBacking::new(
                    identity.storage_identity(),
                    RowBackingKind::ProviderIdentity,
                    1,
                ),
                bytes,
            )
        }
    }

    fn index_runfiles(&mut self, runfiles: &RetainedRunfiles) -> Result<(), PublishedValueError> {
        for store in [
            FileStore::Files(&runfiles.files),
            FileStore::Symlinks(&runfiles.symlinks),
            FileStore::Symlinks(&runfiles.root_symlinks),
            FileStore::Names(&runfiles.empty_filenames),
        ] {
            self.index_file_store(store)?;
        }
        Ok(())
    }

    fn index_file_store(&mut self, store: FileStore<'_>) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        let visits = store.body_visits();
        if visits != 0 {
            store.visit_backings(visits, true, |proof| match proof {
                FileStoreBackingProof::LeafReads(reads) => self.charge_file_store_leaf_reads(reads),
                FileStoreBackingProof::Row(row) => self.index_row_backing(row),
                FileStoreBackingProof::Word(word) => self.index_backing_word(word),
            })?;
        }
        Ok(())
    }

    fn index_file_backings(
        &mut self,
        rows: impl Iterator<Item = RowBacking>,
        bits: ArtifactBackingBits,
        body: Option<BackingWord>,
    ) -> Result<(), PublishedValueError> {
        for row in rows {
            self.index_row_backing(row)?;
        }
        self.index_backing_words(bits)?;
        if let Some(word) = body {
            self.index_backing_word(word)?;
        }
        Ok(())
    }

    fn index_backing_words(
        &mut self,
        bits: ArtifactBackingBits,
    ) -> Result<(), PublishedValueError> {
        for word in bits.words(true).into_iter().flatten() {
            self.index_backing_word(word)?;
        }
        Ok(())
    }

    fn index_backing_word(&mut self, word: BackingWord) -> Result<(), PublishedValueError> {
        self.index_backing_word_with_bytes(word, 0)
    }

    fn index_backing_word_with_bytes(
        &mut self,
        word: BackingWord,
        bytes_per_bit: usize,
    ) -> Result<(), PublishedValueError> {
        self.index_backing_word_with_repeat(word, bytes_per_bit, word.0.visits())
            .map(|_| ())
    }

    fn index_backing_word_with_repeat(
        &mut self,
        (key, bits): BackingWord,
        bytes_per_bit: usize,
        repeat_visits_per_bit: u32,
    ) -> Result<bool, PublishedValueError> {
        let kind = key.kind as usize;
        let backings = &mut self.local_row_backings;
        let words = &backings.proofs.backing_words;
        if !self.failed_budget
            && let Some(entry) = backings.recent_words[kind].use_recent(|entry| {
                words
                    .get(entry.index())
                    .is_some_and(|(stored, _)| *stored == key)
            })
        {
            return self.merge_local_backing_word(
                entry,
                bits,
                bytes_per_bit,
                repeat_visits_per_bit,
            );
        }
        let mut index = std::mem::take(&mut self.local_row_backings.backing_word_index);
        let mut new_bits = true;
        let result = self.update_backing_entry(&mut index.0, key, |this, entry| {
            if let Some(&entry) = entry {
                new_bits = this.merge_local_backing_word(
                    entry,
                    bits,
                    bytes_per_bit,
                    repeat_visits_per_bit,
                )?;
                this.local_row_backings.recent_words[kind].remember(entry);
                return Ok(None);
            }
            this.charge_local_backing_bits(bits, bytes_per_bit)?;
            if this.can_keep_local_backing_words() {
                this.record_backing_presence(|| RowFingerprint::backing_word(key))?;
                this.local_row_backings.backing_word_fingerprints += 1;
            }
            let words = &this.local_row_backings.proofs.backing_words;
            let entry = LocalBackingIndex::new(words.len())?;
            let capacity = words.capacity();
            if words.len() == capacity {
                let next = (capacity * 2).max(1);
                let bytes = size_of::<BackingWord>();
                this.producer_scratch()
                    .charge_parts((next - capacity) * bytes, capacity * bytes)?;
                this.local_row_backings
                    .proofs
                    .backing_words
                    .reserve_exact(next - capacity);
            }
            this.local_row_backings
                .proofs
                .backing_words
                .push((key, bits));
            this.local_row_backings.recent_words[kind].remember(entry);
            Ok(Some(entry))
        });
        self.local_row_backings.backing_word_index = index;
        result.map(|_| new_bits)
    }

    fn merge_local_backing_word(
        &mut self,
        entry: LocalBackingIndex,
        bits: u64,
        bytes_per_bit: usize,
        repeat_visits_per_bit: u32,
    ) -> Result<bool, PublishedValueError> {
        let (_, mask) = self.local_row_backings.proofs.backing_words[entry.index()];
        let new_bits = bits & !mask;
        self.charge_local_backing_bits(new_bits, bytes_per_bit)?;
        let repeated = (mask & bits)
            .count_ones()
            .checked_mul(repeat_visits_per_bit)
            .ok_or(PublishedValueError::Limit("local row backing visits"))?;
        self.repeat_row_backing_facts(repeated)?;
        self.local_row_backings.proofs.backing_words[entry.index()].1 = mask | bits;
        Ok(new_bits != 0)
    }

    fn charge_local_backing_bits(
        &mut self,
        new_bits: u64,
        bytes_per_bit: usize,
    ) -> Result<(), PublishedValueError> {
        if new_bits != 0 && bytes_per_bit != 0 {
            self.charge_bytes(bytes_per_bit.saturating_mul(new_bits.count_ones() as usize))?;
        }
        Ok(())
    }

    pub(super) fn index_row_backing(&mut self, row: RowBacking) -> Result<(), PublishedValueError> {
        self.index_row_backing_and_bytes(row, 0)
    }

    fn index_row_backing_and_bytes(
        &mut self,
        row: RowBacking,
        bytes: usize,
    ) -> Result<(), PublishedValueError> {
        let visits = row.body.visits;
        self.index_local_backing(row, bytes, visits)?;
        Ok(())
    }

    fn index_local_backing(
        &mut self,
        row: RowBacking,
        bytes: usize,
        repeat_visits: u32,
    ) -> Result<bool, PublishedValueError> {
        let backings = &self.local_row_backings;
        if !self.failed_budget
            && backings.recent_rows[row.body.kind as usize]
                .find(|entry| {
                    backings
                        .proofs
                        .entries
                        .get(entry.index())
                        .is_some_and(|prior| prior.key == row.key && prior.body == row.body)
                })
                .is_some()
        {
            self.repeat_row_backing_facts(repeat_visits)?;
            return Ok(false);
        }
        // The table lends its slot while admission updates the budget and
        // dense proof list. Those updates never access the local table.
        let mut index = std::mem::take(&mut self.local_row_backings.index);
        let result = match &mut index {
            RowBackingIndex::Local(entries) => {
                self.update_backing_entry(entries, row.key, |this, local| {
                    this.record_local_backing(row, bytes, repeat_visits, local.copied())
                })
            }
            RowBackingIndex::Regional(entries) => {
                self.update_backing_entry(entries, row.key, |this, entry| {
                    let imported = entry.and_then(|entry| entry.imported);
                    let local = entry.and_then(|entry| entry.local);
                    if local.is_none() {
                        this.match_regional_import_row(&row, imported)?;
                    }
                    Ok(this
                        .record_local_backing(row, bytes, repeat_visits, local)?
                        .map(|local| RegionalBackingEntry {
                            local: Some(local),
                            imported,
                        }))
                })
            }
        };
        self.local_row_backings.index = index;
        result
    }

    fn record_local_backing(
        &mut self,
        row: RowBacking,
        bytes: usize,
        repeat_visits: u32,
        local: Option<LocalBackingIndex>,
    ) -> Result<Option<LocalBackingIndex>, PublishedValueError> {
        let kind = row.body.kind as usize;
        if let Some(entry) = local {
            if !self
                .local_row_backings
                .proofs
                .entries
                .get(entry.index())
                .is_some_and(|prior| prior.key == row.key && prior.body == row.body)
            {
                return Err(PublishedValueError::Invalid(
                    "local row backing certificate",
                ));
            }
            self.repeat_row_backing_facts(repeat_visits)?;
            self.local_row_backings.recent_rows[kind].remember(entry);
            return Ok(None);
        }
        self.charge_bytes(bytes)?;
        let entry = self.append_row_backing(row)?;
        self.local_row_backings.recent_rows[kind].remember(entry);
        Ok(Some(entry))
    }

    fn index_header_dependencies(
        &mut self,
        headers: &CcHeaderInfo,
    ) -> Result<usize, PublishedValueError> {
        let direct = headers.model().deps.len();
        if direct == 0 {
            self.charge_visit()?;
            return Ok(0);
        }
        let direct = u32::try_from(direct)
            .map_err(|_| PublishedValueError::Limit("header dependency facts"))?;
        // This cached equality proves there is no descendant slice to index.
        if direct != u32::MAX && headers.dependency_references() == direct {
            self.index_header_dependency_slice(headers, direct)?;
            return Ok(direct as usize);
        }
        let mut walk = std::mem::take(&mut self.local_row_backings.header_dependencies);
        let result = self.walk_header_dependencies(headers, &mut walk);
        walk.pending.clear();
        self.local_row_backings.header_dependencies = walk;
        result
    }

    fn walk_header_dependencies(
        &mut self,
        headers: &CcHeaderInfo,
        walk: &mut HeaderDependencyWalk,
    ) -> Result<usize, PublishedValueError> {
        walk.epoch += 1;
        let epoch = walk.epoch;
        let mut slots = 0usize;
        let mut next = Some(headers.clone());
        while let Some(headers) = next.take().or_else(|| walk.pending.pop()) {
            let key = headers.occurrence().pointer();
            if !self.update_backing_entry(&mut walk.seen, key, |_, prior| {
                Ok((prior != Some(&epoch)).then_some(epoch))
            })? {
                continue;
            }
            let children = &headers.model().deps;
            slots = slots
                .checked_add(children.len())
                .filter(|&slots| slots <= NODE_LIMIT)
                .ok_or(PublishedValueError::Limit("header dependency facts"))?;
            let direct = children.len() as u32;
            self.index_header_dependency_slice(&headers, direct)?;
            if headers.dependency_references() == direct {
                continue;
            }
            if let Some(mut branches) = headers.dependency_branch_bits() {
                while branches != 0 {
                    let index = branches.trailing_zeros() as usize;
                    branches &= branches - 1;
                    self.charge_visit()?;
                    self.push_header_dependency(&mut walk.pending, &children[index])?;
                }
            } else {
                for child in children {
                    self.charge_visit()?;
                    if !child.model().deps.is_empty() {
                        self.push_header_dependency(&mut walk.pending, child)?;
                    }
                }
            }
        }
        Ok(slots)
    }

    fn push_header_dependency(
        &mut self,
        pending: &mut Vec<CcHeaderInfo>,
        headers: &CcHeaderInfo,
    ) -> Result<(), PublishedValueError> {
        let capacity = pending.capacity();
        if pending.len() == capacity {
            let next = (2 * capacity).max(1).min(NODE_LIMIT);
            if next == capacity {
                return Err(PublishedValueError::Limit("header dependency work"));
            }
            self.producer_scratch()
                .charge_bytes(next * size_of::<CcHeaderInfo>())?;
            pending.reserve_exact(next - capacity);
        }
        pending.push(headers.clone());
        Ok(())
    }

    fn index_header_dependency_slice(
        &mut self,
        headers: &CcHeaderInfo,
        direct: u32,
    ) -> Result<(), PublishedValueError> {
        if let (Some(ordinal), Ok(weight)) = (headers.dependency_ordinal(), u8::try_from(direct)) {
            self.index_backing_word(backing_bit(
                (0, ordinal.get()),
                BackingWordKind::HeaderDependencies,
                weight,
            ))
        } else {
            self.index_row_backing(RowBacking::new(
                headers.occurrence().pointer(),
                RowBackingKind::HeaderDependencies,
                direct,
            ))
        }
    }

    fn repeat_row_backing_facts(&mut self, visits: u32) -> Result<(), PublishedValueError> {
        let repeated = &mut self.local_row_backings.proofs.repeated_visits;
        *repeated = repeated
            .checked_add(visits as usize)
            .ok_or(PublishedValueError::Limit("local row backing visits"))?;
        Ok(())
    }

    fn update_backing_entry<K: Eq + std::hash::Hash, V>(
        &mut self,
        entries: &mut fxhash::FxHashMap<K, V>,
        key: K,
        update: impl FnOnce(&mut Self, Option<&V>) -> Result<Option<V>, PublishedValueError>,
    ) -> Result<bool, PublishedValueError> {
        self.charge_visit()?;
        if entries.len() == entries.capacity() {
            // A populated full table must resolve hits before growing. An
            // empty table can reserve its first bucket without a lookup.
            if !entries.is_empty() {
                if let Some(entry) = entries.get_mut(&key) {
                    return Ok(if let Some(updated) = update(self, Some(entry))? {
                        *entry = updated;
                        true
                    } else {
                        false
                    });
                }
                self.charge_visit()?;
            }
            self.charge_backing_growth::<K, V>(entries.len())?;
        }
        Ok(match entries.entry(key) {
            Entry::Occupied(mut entry) => {
                if let Some(updated) = update(self, Some(entry.get()))? {
                    entry.insert(updated);
                    true
                } else {
                    false
                }
            }
            Entry::Vacant(entry) => {
                if let Some(updated) = update(self, None)? {
                    entry.insert(updated);
                    true
                } else {
                    false
                }
            }
        })
    }

    fn charge_backing_growth<K, V>(&mut self, len: usize) -> Result<(), PublishedValueError> {
        let buckets = ((len + 1) * 4).next_power_of_two().max(4);
        self.producer_scratch()
            .charge_bytes(buckets * (size_of::<(K, V)>() + 1) + 32)
    }

    fn append_row_backing(
        &mut self,
        row: RowBacking,
    ) -> Result<LocalBackingIndex, PublishedValueError> {
        let list = &self.local_row_backings.proofs.entries;
        let index = LocalBackingIndex::new(list.len())?;
        let capacity = list.capacity();
        if list.len() == capacity {
            let next = (capacity * 2).max(2);
            let bytes = size_of::<RowBacking>();
            self.producer_scratch()
                .charge_parts((next - capacity) * bytes, capacity * bytes)?;
            self.local_row_backings
                .proofs
                .entries
                .reserve_exact(next - capacity);
        }
        if self.retained_backings.regional_row_overlaps.is_some() {
            self.record_regional_row_presence(&row)?;
        }
        self.local_row_backings.proofs.entries.push(row);
        Ok(index)
    }

    fn record_regional_row_presence(
        &mut self,
        row: &RowBacking,
    ) -> Result<(), PublishedValueError> {
        self.record_backing_presence(|| RowFingerprint::new(row.key, row.body.kind))
    }

    pub(super) fn record_backing_presence(
        &mut self,
        fingerprint: impl FnOnce() -> RowFingerprint,
    ) -> Result<(), PublishedValueError> {
        if !self.keep_region_row_backing_index {
            return Ok(());
        }
        let mut presence = std::mem::take(&mut self.local_row_backings.presence);
        self.record_proof_presence(&mut presence, fingerprint)?;
        self.local_row_backings.presence = presence;
        Ok(())
    }

    pub(super) fn record_proof_presence(
        &mut self,
        presence: &mut ProofMembership,
        fingerprint: impl FnOnce() -> RowFingerprint,
    ) -> Result<(), PublishedValueError> {
        if matches!(presence, ProofMembership::Empty) {
            let bytes = size_of::<ProofPresence>() + 2 * size_of::<usize>();
            if bytes > BYTE_LIMIT - self.charged_bytes() {
                *presence = ProofMembership::Unavailable;
                return Ok(());
            }
            self.producer_scratch().charge_bytes(bytes)?;
            *presence = ProofMembership::Filter(Arc::new(ProofPresence::default()));
        }
        if let ProofMembership::Filter(filter) = presence {
            Arc::get_mut(filter)
                .expect("unpublished row membership filter")
                .add(fingerprint());
        }
        Ok(())
    }

    pub(super) fn finish_row_backings(&mut self) -> RowBackings {
        // The producer materialized occupied records while admitting them.
        // Keep the ordinal lookup only if it can supply the sealed closure.
        if !self.can_keep_local_backing_words() {
            drop(std::mem::take(
                &mut self.local_row_backings.backing_word_index,
            ));
        }
        self.local_row_backings.recent_rows = Default::default();
        self.local_row_backings.recent_words = Default::default();
        self.local_row_backings.header_dependencies = Default::default();
        std::mem::take(&mut self.local_row_backings.proofs)
    }

    pub(super) fn take_local_backing_word_index(
        &mut self,
        rows: &RowBackings,
    ) -> Option<LocalBackingWordIndex> {
        let index = std::mem::take(&mut self.local_row_backings.backing_word_index);
        (self.can_keep_local_backing_words()
            && !index.is_empty()
            && self.local_row_backings.backing_word_fingerprints == rows.backing_words.len())
        .then_some(index)
    }

    pub(super) fn take_region_row_backing_index(
        &mut self,
        rows: &RowBackings,
    ) -> Result<Option<Arc<RegionRowBackingIndex>>, PublishedValueError> {
        let complete = self.retained_backings.regional_row_overlaps.is_some()
            && !self.retained_backings.alternate_row_kinds;
        let previous = if complete {
            self.retained_backings.recent_imported_words = Default::default();
            self.retained_backings.first_row_index.take()
        } else {
            None
        };
        if !complete && rows.is_empty() {
            return Ok(None);
        }
        self.producer_scratch()
            .charge_bytes(size_of::<RegionRowBackingIndex>() + 2 * size_of::<usize>())?;
        let index = std::mem::take(&mut self.local_row_backings.index);
        let coverage = if complete {
            index.len() - self.local_row_backings.inherited_memo_rows
                + (self.closure_seen.len() - self.retained_backings.inherited_arena_memos)
                + self.owner_seen.len()
                + self.shared_seen.len()
                + self.source_seen.len()
                + previous.as_ref().map_or(0, |link| link.lookup.coverage())
        } else {
            rows.len()
        };
        let presence = if self.retained_backings.regional_row_overlaps.is_some() {
            let local = std::mem::take(&mut self.local_row_backings.presence);
            let prior = previous
                .as_ref()
                .map_or(&ProofMembership::Empty, |link| &link.lookup.presence);
            self.merge_proof_presence(local, prior)?
        } else {
            ProofMembership::Unavailable
        };
        let allocation_presence = if complete {
            let local = std::mem::take(&mut self.retained_backings.allocation_presence);
            let prior = previous.as_ref().map_or(&ProofMembership::Empty, |link| {
                &link.lookup.allocation_presence
            });
            self.merge_proof_presence(local, prior)?
        } else {
            ProofMembership::Unavailable
        };
        let closure_presence = if complete {
            self.take_closure_presence(previous.as_ref())?
        } else {
            None
        };
        Ok(Some(Arc::new(RegionRowBackingIndex {
            index,
            closure: None,
            previous,
            coverage,
            paid_prefix_bytes: 0,
            presence,
            allocation_presence,
            closure_presence,
        })))
    }

    pub(super) fn bind_region_closure_index(&mut self, index: &mut Arc<RegionRowBackingIndex>) {
        if self.retained_backings.regional_row_overlaps.is_some()
            && !self.retained_backings.alternate_row_kinds
        {
            let index = Arc::get_mut(index).expect("unpublished closure index");
            index.closure = Some(self.freeze_region_closure_index(index.previous.as_ref()));
        }
    }

    pub(super) fn finish_regional_import_seed(
        &mut self,
    ) -> Result<Option<Arc<RegionRowBackingIndex>>, PublishedValueError> {
        let Some(mut index) = self.take_region_row_backing_index(&RowBackings::default())? else {
            return Ok(None);
        };
        self.bind_region_closure_index(&mut index);
        if index.closure.is_none() {
            return Ok(None);
        }
        if let Some((scratch, guards)) = index.sealed_storage_bytes()
            && scratch <= self.producer_scratch_bytes
            && guards <= BYTE_LIMIT - self.charged_bytes()
        {
            // Seed tables have already paid scratch while being filled.
            // Pay the remaining guard forecast once under the shared bank.
            self.producer_scratch().charge_bytes(guards)?;
            Arc::get_mut(&mut index)
                .expect("unpublished regional import seed")
                .paid_prefix_bytes = scratch + guards;
        }
        Ok(Some(index))
    }

    fn merge_proof_presence(
        &mut self,
        local: ProofMembership,
        previous: &ProofMembership,
    ) -> Result<ProofMembership, PublishedValueError> {
        use ProofMembership::*;
        match (local, previous) {
            (Unavailable, _) | (_, Unavailable) => Ok(Unavailable),
            (Empty, previous) => Ok(previous.clone()),
            (local, Empty) => Ok(local),
            // Keep at most two bitmaps. Deeper composition borrows the denser
            // prior bitmap and folds only the sparser one into the local mask.
            (Filter(local), Filter(old)) => Ok(Union([local, old.clone()])),
            (Filter(mut local), Union(prior)) => {
                let [first_work, second_work] = prior.each_ref().map(|filter| {
                    filter
                        .occupied
                        .iter()
                        .map(|word| word.count_ones() as usize)
                        .sum::<usize>()
                });
                let (folded, retained, merge_work) = if first_work <= second_work {
                    (&prior[0], &prior[1], first_work)
                } else {
                    (&prior[1], &prior[0], second_work)
                };
                // Optional membership data must leave the exact proof usable.
                if merge_work > self.remaining_producer_work() {
                    return Ok(Unavailable);
                }
                let current = Arc::get_mut(&mut local).expect("unpublished row membership filter");
                for (block, &occupied) in folded.occupied.iter().enumerate() {
                    let mut bits = occupied;
                    while bits != 0 {
                        self.charge_visit()?;
                        let word = block * 64 + bits.trailing_zeros() as usize;
                        current.words[word] |= folded.words[word];
                        bits &= bits - 1;
                    }
                    current.occupied[block] |= occupied;
                }
                Ok(Union([local, retained.clone()]))
            }
            (Union(_), _) => unreachable!("local proof membership uses one bitmap"),
        }
    }
}

#[cfg(test)]
#[path = "row_backing_accounting_tests.rs"]
mod tests;
