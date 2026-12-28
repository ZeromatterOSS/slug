//! An exact pair of ordered CrateInfo File and compact Source Target fields.

use std::num::NonZeroUsize;

use slug_analysis_v2::verified_direct_file_occurrences_with_work;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::published_value::BorrowedFrozenKeyLookup;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::published_value::PreparedFrozenPrefixIndex;
use slug_build_api_v2::published_value::SealedOccurrenceOrdinal;
use slug_build_api_v2::published_value::SealedOccurrenceResolver;
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
use slug_query_v2::receipt::GraphReceiptDigest;
use slug_query_v2::receipt::GraphReceiptLimit;
use starlark_map::Hashed;
use starlark_map::small_map::PreparedReservedAppend;
use starlark_map::small_map::SmallMap;

use super::super::super::PendingProofs;
use super::super::super::selected_pending_blocks;
use super::super::super::artifact_depsets::SOURCE_FILE_BATCH;
use super::super::DepsetOrdinalSuffix;
use super::super::Depsets;
use super::super::LATE_DEPSET_OCCURRENCES;
use super::super::MAX_DEPSET_OCCURRENCES;
use super::super::Originals;
use super::super::order_tag;
use super::super::source_target_parts;
use super::super::source_targets::source_field_root;
use super::{CqueryCommandEvaluation, CrateOverlayLinks, FIELD, GraphReceiptError};
use super::{GraphReceiptWriter, MAX_PROVIDER_SLOT, PreparedCompileData, PreparedFrozenOrdinals};
use super::{ProviderIdentity, ProviderOccurrence, ProviderValue, PublishedNode, PublishedValueError};
use super::{ReceiptDirectFileOccurrences, RequiredCompileDataRoot, SealedCrateFields, SealedSourceArtifacts};
use super::{compile_data_field, spend, write_slot_fields};

const FIELD_PAIR_TAG: u16 = 26;
const MAX_KEYS: usize = SealedOccurrenceResolver::MAX_FROZEN_BATCH;
const TARGET_WORDS: usize = 5;
// The raw File walk and the commit-time alias batches run in disjoint
// phases. The staged raw facts are already part of the pair's row size.
const FILE_PROOF_CONTROL_BYTES: usize = 2 * ReceiptDirectFileOccurrences::WORK_LIMIT;
type FileAliasOrdinals = [Option<u32>; SOURCE_FILE_BATCH];
const FILE_ALIAS_BATCH_BYTES: usize =
    SmallMap::<(), ()>::ordered_hash_batch_control_bytes::<SOURCE_FILE_BATCH>()
        + std::mem::size_of::<[Option<starlark_map::StarlarkHashValue>; SOURCE_FILE_BATCH]>()
        + std::mem::size_of::<[Option<AnalysisDepsetOccurrence>; SOURCE_FILE_BATCH]>()
        + std::mem::size_of::<[Option<AnalysisDepsetNodeIdentity>; SOURCE_FILE_BATCH]>()
        + 3 * std::mem::size_of::<FileAliasOrdinals>()
        + std::mem::size_of::<[[u32; TARGET_WORDS]; SOURCE_FILE_BATCH]>()
        + std::mem::size_of::<[usize; 8]>();
const _: () = assert!(FILE_ALIAS_BATCH_BYTES <= FILE_PROOF_CONTROL_BYTES);
// The last-arena lookup retires before the existing selected File key array
// is created. It fits that disjoint, already-paid local control storage.
const _: () = assert!(BorrowedFrozenKeyLookup::CONTROL_BYTES
    <= std::mem::size_of::<[AnalysisDepsetNodeIdentity; SOURCE_FILE_BATCH]>());

const WORK: PublishedValueError = PublishedValueError::Limit("receipt CrateInfo pair work");

fn writer_headroom(writer: &GraphReceiptWriter) -> Result<(usize, usize), GraphReceiptError> {
    let (visits, bytes) = writer.finished_usage()?;
    let (_, visit_limit) = writer.visit_usage();
    let (_, byte_limit) = writer.encoded_byte_usage();
    Ok((visit_limit - visits, byte_limit - bytes))
}

fn pair_offer(
    budget: (usize, usize),
    writer: (usize, usize),
    completion: (usize, usize),
) -> (usize, usize) {
    (
        budget.0.min(writer.0).saturating_sub(completion.0),
        budget.1.min(writer.1).saturating_sub(completion.1),
    )
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
pub(in crate::runtime::configured_receipt) struct InstalledPairAliasComparison {
    // None selects the scalar reference and its complete committed cohort.
    // The batched lane captures exactly that many rows in its own prefix.
    pub(in crate::runtime::configured_receipt) prefix_limit: Option<usize>,
    pub(in crate::runtime::configured_receipt) before: Option<GraphReceiptDigest>,
    pub(in crate::runtime::configured_receipt) after: Option<GraphReceiptDigest>,
    pub(in crate::runtime::configured_receipt) cohort_rows: usize,
    pub(in crate::runtime::configured_receipt) prefix_rows: usize,
    pub(in crate::runtime::configured_receipt) prefix_visits: usize,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
#[repr(u8)]
enum PairAttemptPhase {
    Quote = 1,
    OriginalState,
    ProviderAndFiles,
    TargetSibling,
    FrozenPrefix,
    OrdinalTrial,
    Wire,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
struct PairAttemptProbe {
    phase: PairAttemptPhase,
    wire: (usize, usize),
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime::configured_receipt) type RefusedCompilePair =
    ([u32; 4], u8, [usize; 2], [usize; 3]);

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime::configured_receipt) type InstalledPairPreparation =
    ([usize; 4], Option<([Option<u32>; 2], u8, [usize; 2])>);

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
struct PairPreparationProbe {
    coordinate: [Option<u32>; 2],
    phase: u8,
    entry: usize,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl PairPreparationProbe {
    fn point(&mut self, phase: u8, work: usize) {
        self.phase = phase;
        self.entry = work;
    }
}

#[derive(Clone, Copy)]
pub(in crate::runtime::configured_receipt) struct CompilePairRow<'a> {
    pub(in crate::runtime::configured_receipt) coordinate: [u32; 4],
    pub(in crate::runtime::configured_receipt) provider: &'a ProviderOccurrence,
}

pub(in crate::runtime::configured_receipt) struct CommittedCompilePair<'a, 'w> {
    row: CompilePairRow<'a>,
    writer: &'w mut GraphReceiptWriter,
    required_digest: [u8; 32],
}

impl<'a, 'w> CommittedCompilePair<'a, 'w> {
    pub(in crate::runtime::configured_receipt) fn row(&self) -> CompilePairRow<'a> {
        self.row
    }

    pub(in crate::runtime::configured_receipt) fn writer_headroom(
        &self,
    ) -> Result<(usize, usize), GraphReceiptError> {
        writer_headroom(self.writer)
    }

    pub(in crate::runtime::configured_receipt) fn into_writer(
        self, row: CompilePairRow<'_>, required_digest: &[u8; 32],
    ) -> Option<&'w mut GraphReceiptWriter> {
        (self.row.coordinate == row.coordinate && std::ptr::eq(self.row.provider, row.provider)
            && self.required_digest == *required_digest).then_some(self.writer)
    }
}

enum CohortSlot<'a> {
    Prepared(PreparedCompileDataPair<'a>),
    Committed(CompilePairRow<'a>),
    Vacant,
}

#[derive(Default)]
pub(in crate::runtime::configured_receipt) struct PreparedCrateCohort<'a> {
    rows: Vec<CohortSlot<'a>>,
}

impl PreparedCrateCohort<'_> {
    pub(in crate::runtime::configured_receipt) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(in crate::runtime::configured_receipt) fn storage_bytes(&self) -> usize {
        self.rows.capacity() * std::mem::size_of::<CohortSlot<'_>>()
    }

    pub(in crate::runtime::configured_receipt) const fn minimum_storage_bytes() -> usize {
        std::mem::size_of::<CohortSlot<'_>>()
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(in crate::runtime::configured_receipt) fn first_coordinate(&self) -> Option<[u32; 4]> {
        let Some(CohortSlot::Prepared(first)) = self.rows.first() else {
            return None;
        };
        Some(first.fields.coordinate)
    }

    pub(in crate::runtime::configured_receipt) fn len(&self) -> usize {
        self.rows.len()
    }
}

pub(in crate::runtime::configured_receipt) struct CommittedCrateCohort<'a, 'w> {
    rows: Vec<CohortSlot<'a>>,
    cursor: usize,
    writer: &'w mut GraphReceiptWriter,
    required_digest: [u8; 32],
}

impl<'a, 'w> CommittedCrateCohort<'a, 'w> {
    pub(in crate::runtime::configured_receipt) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(in crate::runtime::configured_receipt) fn writer_headroom(
        &self,
    ) -> Result<(usize, usize), GraphReceiptError> {
        writer_headroom(self.writer)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(in crate::runtime::configured_receipt) fn current_digest(
        &self,
    ) -> Result<slug_query_v2::receipt::GraphReceiptDigest, GraphReceiptError> {
        self.writer.current_digest()
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(in crate::runtime::configured_receipt) fn finished_usage(
        &self,
    ) -> Result<(usize, usize), GraphReceiptError> {
        self.writer.finished_usage()
    }

    pub(in crate::runtime::configured_receipt) fn next(&mut self) -> Option<CommittedCompilePair<'a, '_>> {
        let slot = self.rows.get_mut(self.cursor)?;
        self.cursor += 1;
        let CohortSlot::Committed(row) = std::mem::replace(slot, CohortSlot::Vacant) else {
            unreachable!("only committed pair rows enter the completion cohort");
        };
        Some(CommittedCompilePair {
            row,
            writer: &mut *self.writer,
            required_digest: self.required_digest,
        })
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(in crate::runtime::configured_receipt) fn first_coordinate(&self) -> Option<[u32; 4]> {
        let Some(CohortSlot::Committed(first)) = self.rows.first() else {
            return None;
        };
        Some(first.coordinate)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(in crate::runtime::configured_receipt) fn committed_coordinates(&self) -> impl Iterator<Item = [u32; 4]> + '_ {
        self.rows.iter().filter_map(|slot| match slot {
            CohortSlot::Committed(row) => Some(row.coordinate),
            _ => None,
        })
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(in crate::runtime::configured_receipt) fn len(&self) -> usize {
        self.rows.len()
    }
}

pub(in crate::runtime::configured_receipt) struct PreparedCompileDataPair<'a> {
    proof: Option<PreparedFrozenOrdinals>,
    fields: PairedFields<'a>,
}

struct PairedFields<'a> {
    coordinate: [u32; 4],
    provider: &'a ProviderOccurrence,
    file_root: [u32; 2],
    raw_files: ReceiptDirectFileOccurrences,
    target_root: [u32; 2],
    target_occurrence: AnalysisDepsetOccurrence,
    prior_sibling: Option<u32>,
    target_files: [Option<AnalysisDepset>; SOURCE_FILE_BATCH],
    selected_ids: [Option<u32>; SOURCE_FILE_BATCH],
    raw_keys: [NonZeroUsize; MAX_KEYS],
    key_len: usize,
}

impl PreparedCompileDataPair<'_> {
    pub(in crate::runtime::configured_receipt) const CONTROL_BYTES: usize =
        2 * std::mem::size_of::<Option<Self>>()
        + PreparedFrozenOrdinals::TRIAL_CONTROL_BYTES
        + FILE_PROOF_CONTROL_BYTES
        + std::mem::size_of::<TargetSibling<'static>>()
        + std::mem::size_of::<PreparedCrateCohort<'static>>()
        + std::mem::size_of::<CommittedCrateCohort<'static, 'static>>()
        + std::mem::size_of::<u8>();
}

fn lookup<K: Eq + std::hash::Hash>(
    map: &SmallMap<K, ()>,
    key: &K,
    work: &mut usize,
) -> Option<Option<u32>> {
    spend(work, 1)?;
    let hash = Hashed::new(key).hash();
    map.find_hashed_bounded(
        hash,
        |candidate| Ok(candidate == key),
        &mut |amount, _| spend(work, amount).ok_or(WORK),
    )
    .ok()
    .map(|row| row.map(|index| index as u32))
}

fn existing_sibling(
    originals: &Originals,
    key: &AnalysisDepsetOccurrence,
    work: &mut usize,
) -> Option<Option<u32>> {
    let found = lookup(&originals.depsets, key, work)?;
    if found.is_some() {
        return Some(found);
    }
    let DepsetOrdinalSuffix::Open(suffix) = &originals.depset_suffix else {
        return Some(None);
    };
    Some(lookup(suffix, key, work)?.map(|row| MAX_DEPSET_OCCURRENCES as u32 + row))
}

fn prefers_file_alias_batch<K: Eq + std::hash::Hash>(map: &SmallMap<K, ()>, active: usize) -> bool {
    if active <= 1 {
        return false;
    }
    let individual = map
        .bounded_lookup_scan_work()
        .and_then(|work| work.checked_add(1))
        .and_then(|work| work.checked_mul(active));
    let batch = map
        .ordered_hash_batch_scan_work::<SOURCE_FILE_BATCH>()
        .and_then(|work| work.checked_add(2 * SOURCE_FILE_BATCH));
    individual
        .zip(batch)
        .is_some_and(|(individual, batch)| batch < individual)
}

fn file_alias_ordinals<K: Eq + std::hash::Hash>(
    map: &SmallMap<K, ()>,
    keys: &[Option<K>; SOURCE_FILE_BATCH],
    work: &mut usize,
) -> Option<FileAliasOrdinals> {
    spend(work, SOURCE_FILE_BATCH)?;
    let active = keys.iter().flatten().count();
    if !prefers_file_alias_batch(map, active) {
        let mut ordinals = [None; SOURCE_FILE_BATCH];
        for (ordinal, key) in ordinals.iter_mut().zip(keys) {
            if let Some(key) = key {
                *ordinal = lookup(map, key, work)?;
            }
        }
        return Some(ordinals);
    }
    // Preparing hashes and converting the ordered result are separate from
    // the map's own group and equality-probe debits.
    spend(work, 2 * SOURCE_FILE_BATCH)?;
    let hashes = keys
        .each_ref()
        .map(|key| key.as_ref().map(|key| Hashed::new(key).hash()));
    map.find_hashed_ordered_batch(
        &hashes,
        |position, candidate| Ok(keys[position].as_ref() == Some(candidate)),
        &mut |amount, _| spend(work, amount).ok_or(WORK),
    )
    .ok()
    .map(|ordinals| ordinals.map(|ordinal| ordinal.map(|ordinal| ordinal as u32)))
}

fn target_file_aliases(
    originals: &Originals,
    files: &[Option<AnalysisDepset>],
    wrapper: &AnalysisDepsetOccurrence,
    work: &mut usize,
) -> Option<(FileAliasOrdinals, FileAliasOrdinals, u8)> {
    let (occurrences, wrapper_aliases) = {
        let mut keys = [const { None }; SOURCE_FILE_BATCH];
        let mut wrapper_aliases = 0u8;
        for (index, (key, files)) in keys.iter_mut().zip(files).enumerate() {
            spend(work, 1)?;
            let occurrence = files.as_ref()?.occurrence();
            if &occurrence == wrapper {
                wrapper_aliases |= 1 << index;
            } else {
                *key = Some(occurrence);
            }
        }
        let mut occurrences = file_alias_ordinals(&originals.depsets, &keys, work)?;
        if let DepsetOrdinalSuffix::Open(suffix) = &originals.depset_suffix {
            spend(work, SOURCE_FILE_BATCH)?;
            let mut missing = false;
            for (key, found) in keys.iter_mut().zip(occurrences) {
                if found.is_some() {
                    *key = None;
                } else {
                    missing |= key.is_some();
                }
            }
            if missing {
                let late = file_alias_ordinals(suffix, &keys, work)?;
                spend(work, SOURCE_FILE_BATCH)?;
                for (ordinal, found) in occurrences.iter_mut().zip(late) {
                    if let Some(found) = found {
                        *ordinal = Some(MAX_DEPSET_OCCURRENCES as u32 + found);
                    }
                }
            }
        }
        (occurrences, wrapper_aliases)
    };

    let mut keys = [const { None }; SOURCE_FILE_BATCH];
    for (key, files) in keys.iter_mut().zip(files) {
        spend(work, 1)?;
        *key = Some(files.as_ref()?.node_identity());
    }
    let backing = file_alias_ordinals(&originals.file_nodes, &keys, work)?;
    Some((occurrences, backing, wrapper_aliases))
}

fn scalar_target_file_rows(
    originals: &Originals,
    fields: &PairedFields<'_>,
    target_rows: &mut [[u32; TARGET_WORDS]],
    work: &mut usize,
) -> Option<u8> {
    let mut target_aliases = 0u8;
    for (index, row) in target_rows.iter_mut().enumerate() {
        let files = fields.target_files[index].as_ref()?;
        spend(work, 1)?;
        let key = files.occurrence();
        let occurrence = if key == fields.target_occurrence {
            target_aliases |= 1 << index;
            None
        } else {
            existing_sibling(originals, &key, work)?
        };
        let backing = lookup(&originals.file_nodes, &files.node_identity(), work)?;
        *row = [
            0,
            fields.selected_ids[index]?,
            occurrence.unwrap_or(u32::MAX),
            backing.unwrap_or(u32::MAX),
            files.depth() as u32,
        ];
    }
    Some(target_aliases)
}

struct TargetSibling<'a> {
    ordinal: u32,
    append: Option<PreparedReservedAppend<'a, AnalysisDepsetOccurrence, ()>>,
}

fn target_sibling<'a>(
    base: &'a mut Depsets,
    suffix: &'a mut DepsetOrdinalSuffix,
    key: &AnalysisDepsetOccurrence,
    prior: Option<u32>,
    work: &mut usize,
) -> Option<TargetSibling<'a>> {
    let existing = |ordinal| TargetSibling {
        ordinal,
        append: None,
    };
    if let Some(id) = prior {
        // Source only appends to these tables. Verify the borrowed coordinate
        // against the live exact occurrence before reusing it.
        spend(work, 1)?;
        let row = id as usize;
        let (found, _) = if row < MAX_DEPSET_OCCURRENCES {
            base.get_index(row)?
        } else if let DepsetOrdinalSuffix::Open(late) = suffix {
            late.get_index(row - MAX_DEPSET_OCCURRENCES)?
        } else {
            return None;
        };
        return (found == key).then(|| existing(id));
    }
    if let Some(id) = lookup(base, key, work)? {
        return Some(existing(id));
    }
    let late = match suffix {
        DepsetOrdinalSuffix::Open(late) => {
            if let Some(id) = lookup(late, key, work)? {
                return Some(existing(MAX_DEPSET_OCCURRENCES as u32 + id));
            }
            Some(late)
        }
        _ => None,
    };
    let (table, offset) = if base.len() < MAX_DEPSET_OCCURRENCES {
        (base, 0)
    } else {
        let late = late?;
        if late.len() == LATE_DEPSET_OCCURRENCES {
            return None;
        }
        (late, MAX_DEPSET_OCCURRENCES)
    };
    spend(work, 1)?;
    let ordinal = (offset + table.len()) as u32;
    // Hold the exact table position until the writer and frozen ordinals commit.
    // The writer only needs the reserved ordinal and never reads the new row.
    let append = table
        .prepare_unique_reserved_append(|amount, _| spend(work, amount).ok_or(WORK))
        .ok()?;
    Some(TargetSibling {
        ordinal,
        append: Some(append),
    })
}

fn write_paired_trial(
    resolver: &mut SealedOccurrenceResolver,
    sibling: TargetSibling<'_>,
    sibling_key: &AnalysisDepsetOccurrence,
    proof: PreparedFrozenOrdinals,
    keys: &[NonZeroUsize],
    work: &mut usize,
    write: impl FnOnce(u32, &[SealedOccurrenceOrdinal]) -> Result<(), GraphReceiptError>,
) -> Result<Result<(), GraphReceiptError>, PublishedValueError> {
    let outcome = resolver.with_prepared_frozen_ordinal_trial(proof, keys, work, |ordinals| {
        write(sibling.ordinal, ordinals)
    });
    if matches!(outcome, Ok(Ok(()))) {
        if let Some(append) = sibling.append {
            append.commit(Hashed::new(sibling_key.clone()), ());
        }
    }
    outcome
}

fn paired_fields<'a>(
    originals: &Originals,
    artifacts: &mut SealedSourceArtifacts,
    coordinate: (usize, usize),
    provider: &'a ProviderOccurrence,
    required: RequiredCompileDataRoot,
    work: &mut usize,
    established: &mut bool,
    missing_siblings: &mut u32,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] probe: &mut PairPreparationProbe,
) -> Option<PairedFields<'a>> {
    let (required_field, required_root) = required.coordinate()?;
    *established = true;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    probe.point(5, *work);
    spend(work, 3 * provider.fields().len() + SOURCE_FILE_BATCH + 2)?;
    *established = false;
    let (field, owner, wrapper) = compile_data_field(provider)?;
    if field != required_field || provider.fields().len() > 32 {
        return None;
    }
    let slug_build_api_v2::AnalysisValueKind::Depset(projected) =
        provider.fields().get_index(field)?.1.kind()
    else {
        return None;
    };
    let file_root = artifacts.committed_root_at(required_root, projected)?;
    let (target_slot, target) = source_field_root(provider).ok()?.ok()?;
    if !provider.fields().get_index(target_slot)?.1.original_origin()?.same_original(&target) {
        return None;
    }
    let PublishedNode::Depset(set) = target.node() else {
        return None;
    };
    let inputs = target.arena().depset_inputs(set).ok()?;
    let file_members = projected.successors().len();
    if set.element_type != AnalysisValueType::ConfiguredTarget
        || !(1..=SOURCE_FILE_BATCH).contains(&inputs.len())
        || file_members == 0
        || file_members + inputs.len() + 2 > MAX_KEYS
    {
        return None;
    }
    *established = true;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    probe.point(6, *work);
    let prior_sibling = existing_sibling(originals, &set.occurrence, work)?;
    if prior_sibling.is_none() {
        spend(work, 1)?;
        *missing_siblings += 1;
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    probe.point(7, *work);
    let raw_files = verified_direct_file_occurrences_with_work(owner, FIELD, &wrapper, projected, work).ok()??;

    let mut raw_keys = [raw_files.frozen_keys()[0]; MAX_KEYS];
    let file_len = raw_files.frozen_keys().len();
    raw_keys[..file_len].copy_from_slice(raw_files.frozen_keys());
    let mut target_files = std::array::from_fn(|_| None);
    {
        let mut lookup = originals.resolver.borrow_frozen_key_lookup();
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        probe.point(8, *work);
        raw_keys[file_len] = lookup.resolved_frozen_key_with_work(&target, work).ok()??;
        for (member, input) in inputs.iter().enumerate() {
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            probe.point(9, *work);
            spend(work, 1)?;
            if input.is_transitive() {
                return None;
            }
            let leaf = target.arena().resolve(input.edge()).ok()?;
            let (_, files) = source_target_parts(&leaf)?;
            raw_keys[file_len + 1 + member] = lookup.resolved_frozen_key_with_work(&leaf, work).ok()??;
            target_files[member] = Some(files.clone());
        }
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    probe.point(10, *work);
    let first = target_files[0].as_ref()?.node_identity();
    let mut keys = std::array::from_fn::<_, SOURCE_FILE_BATCH, _>(|_| first.clone());
    for (key, files) in keys.iter_mut().zip(&target_files[..inputs.len()]) {
        spend(work, 1)?;
        *key = files.as_ref()?.node_identity();
    }
    let selected_ids = artifacts.selected_source_ids_for_pair(&keys[..inputs.len()], work).ok()?;
    if selected_ids[..inputs.len()].iter().any(Option::is_none) {
        return None;
    }
    Some(PairedFields {
        coordinate: [coordinate.0 as u32, coordinate.1 as u32, field as u32, target_slot as u32],
        provider,
        file_root,
        raw_files,
        target_root: [order_tag(set.order), set.depth as u32],
        target_occurrence: set.occurrence.clone(),
        prior_sibling,
        target_files,
        selected_ids,
        raw_keys,
        key_len: file_len + 1 + inputs.len(),
    })
}

impl SealedCrateFields {
    pub(in crate::runtime::configured_receipt) fn prepare_compile_data_pairs<'a>(
        &mut self,
        evaluation: &'a CqueryCommandEvaluation,
        pending: &PendingProofs,
        required: &[CrateOverlayLinks],
        roots: &[RequiredCompileDataRoot],
        identity: &ProviderIdentity,
        artifacts: &mut SealedSourceArtifacts,
        primary: &PreparedCompileData<'_>,
        staged_bytes: usize,
        missing_siblings: &mut u32,
        work: &mut usize,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] report: Option<&mut Option<InstalledPairPreparation>>,
    ) -> PreparedCrateCohort<'a> {
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let offered = *work;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let mut probe = PairPreparationProbe::default();
        let mut cohort = PreparedCrateCohort::default();
        let rows = &mut cohort.rows;
        let Some(originals) = self.0.as_mut() else {
            return cohort;
        };
        let indexed = primary.prefix.is_some();
        let capacity = (staged_bytes / PreparedCrateCohort::minimum_storage_bytes())
            .min(*work)
            .min(if indexed { super::super::super::TOPOLOGY_NODES } else { 1 });
        if capacity == 0 || rows.try_reserve_exact(capacity).is_err() || rows.capacity() != capacity {
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let Some(report) = report {
                *report = Some(([offered, 0, capacity, 0], Some(([None, None], 1, [offered, *work]))));
            }
            return cohort;
        }
        let outcome = (|| {
        for (block, mut members) in selected_pending_blocks(pending, evaluation.analyses().len())
            .iter().copied().enumerate().rev()
        {
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            {
                probe.coordinate = [Some((block * u64::BITS as usize) as u32), None];
                probe.point(2, *work);
            }
            spend(work, 1)?;
            while members != 0 {
                let bit = u64::BITS - 1 - members.leading_zeros();
                let node = block * u64::BITS as usize + bit as usize;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                {
                    probe.coordinate = [Some(node as u32), None];
                    probe.point(3, *work);
                }
                spend(work, 1)?;
                members &= !(1u64 << bit);
                if !required.get(node)?.has_evidence() {
                    continue;
                }
                let required = *roots.get(node)?;
                if required.coordinate().is_none() {
                    continue;
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                probe.point(4, *work);
                let analysis = evaluation.analysis_at(node)?;
                spend(work, analysis.providers().len())?;
                let (slot, (_, ProviderValue::Occurrence(provider))) = analysis.providers()
                    .iter().enumerate().find(|(_, (candidate, _))| *candidate == identity)?
                else {
                    return None;
                };
                if slot > MAX_PROVIDER_SLOT {
                    continue;
                }
                let mut established = false;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                {
                    probe.coordinate[1] = Some(slot as u32);
                }
                let Some(fields) = paired_fields(
                    originals, artifacts, (node, slot), provider, required, work, &mut established,
                    missing_siblings,
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    &mut probe,
                ) else {
                    // Unsupported shapes do not compete. Once the closed shape
                    // reaches the sibling proof, a refusal keeps this coordinate.
                    if established {
                        return None;
                    }
                    continue;
                };
                let proof = if indexed {
                    None
                } else {
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    probe.point(11, *work);
                    Some(originals.resolver.prepare_companion_frozen_ordinals(
                        &primary.proof, &fields.raw_keys[..fields.key_len], work,
                    ).ok()?)
                };
                rows.push(CohortSlot::Prepared(PreparedCompileDataPair { proof, fields }));
                if rows.len() == capacity {
                    break;
                }
            }
            if rows.len() == capacity {
                break;
            }
        }
        Some(())
        })();
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(report) = report {
            let stop = outcome.is_none().then_some((probe.coordinate, probe.phase, [probe.entry, *work]));
            *report = Some(([offered, offered - *work, capacity, rows.len()], stop));
        }
        #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
        let _ = outcome;
        cohort
    }

    pub(in crate::runtime::configured_receipt) fn write_compile_data_cohort<'a, 'w>(
        &mut self,
        evaluation: &CqueryCommandEvaluation,
        writer: &'w mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        digests: [&[u8; 32]; 2],
        cohort: PreparedCrateCohort<'a>,
        prefix: Option<&PreparedFrozenPrefixIndex>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        mut refusal: Option<&mut Option<RefusedCompilePair>>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        mut alias_comparison: Option<&mut InstalledPairAliasComparison>,
    ) -> Result<CommittedCrateCohort<'a, 'w>, GraphReceiptError> {
        let mut rows = cohort.rows;
        let hold = if let Some(CohortSlot::Prepared(first)) = rows.first()
            && prefix.is_some()
            && let Some(definitions) = self.1.as_ref()
        {
            definitions.paired_completion_reserve(first.fields.provider.fields().len())
        } else {
            (0, 0)
        };
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let scalar = if let Some(comparison) = alias_comparison.as_deref_mut() {
            comparison.before = Some(writer.current_digest()?);
            comparison.prefix_limit.is_none()
        } else {
            false
        };
        let mut committed = 0;
        for slot in &mut rows {
            let CohortSlot::Prepared(pair) = std::mem::replace(slot, CohortSlot::Vacant) else {
                unreachable!("prepared cohort contains only staged rows");
            };
            let row = CompilePairRow {
                coordinate: pair.fields.coordinate,
                provider: pair.fields.provider,
            };
            // The first pair establishes a completion ticket. Subsequent
            // pairs may use only work outside the reserved completion slice.
            // This scheduling reserve is not a debit.
            let mut offer = if committed != 0 && hold != (0, 0) {
                pair_offer(*budget, writer_headroom(writer)?, hold)
            } else {
                *budget
            };
            let before = offer;
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            let mut probe = PairAttemptProbe { phase: PairAttemptPhase::Quote, wire: (0, 0) };
            let result = self.write_compile_data_pair(
                evaluation, writer, &mut offer, digests, pair, prefix,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                &mut probe,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                scalar,
            );
            let spent = (before.0 - offer.0, before.1 - offer.1);
            budget.0 -= spent.0;
            budget.1 -= spent.1;
            if !result? {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(refusal) = refusal.as_deref_mut() {
                    debug_assert_eq!(spent.1, probe.wire.1);
                    *refusal = Some((
                        row.coordinate,
                        probe.phase as u8,
                        [before.0, before.1],
                        [spent.0 - probe.wire.0, probe.wire.0, probe.wire.1],
                    ));
                }
                break;
            }
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let Some(comparison) = alias_comparison.as_deref_mut()
                && comparison.prefix_limit.is_none_or(|limit| committed < limit)
            {
                comparison.prefix_rows = committed + 1;
                comparison.prefix_visits += spent.0;
                if comparison.prefix_limit == Some(comparison.prefix_rows) {
                    comparison.after = Some(writer.current_digest()?);
                }
            }
            *slot = CohortSlot::Committed(row);
            committed += 1;
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(comparison) = alias_comparison {
            comparison.cohort_rows = committed;
            if comparison.prefix_limit.is_none() && committed != 0 {
                comparison.after = Some(writer.current_digest()?);
            }
        }
        rows.truncate(committed);
        Ok(CommittedCrateCohort { rows, cursor: 0, writer, required_digest: *digests[0] })
    }

    fn write_compile_data_pair(
        &mut self,
        evaluation: &CqueryCommandEvaluation,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        digests: [&[u8; 32]; 2],
        staged: PreparedCompileDataPair<'_>,
        prefix: Option<&PreparedFrozenPrefixIndex>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] probe: &mut PairAttemptProbe,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] scalar: bool,
    ) -> Result<bool, GraphReceiptError> {
        let PreparedCompileDataPair { proof, fields } = staged;
        let [node, slot, file_field, target_field] = fields.coordinate;
        let file_len = fields.raw_files.frozen_keys().len();
        let target_count = fields.key_len - file_len - 1;
        let (used, limit) = writer.visit_usage();
        let visits = 6 + fields.raw_files.count + target_count;
        let Some(available) = budget.0.min(limit - used).checked_sub(visits) else {
            return Ok(false);
        };
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        {
            probe.phase = PairAttemptPhase::OriginalState;
        }
        let Some(originals) = self.0.as_mut() else {
            return Ok(false);
        };
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        {
            probe.phase = PairAttemptPhase::ProviderAndFiles;
        }
        let mut work = available;
        let mut target_rows = [[0u32; TARGET_WORDS]; SOURCE_FILE_BATCH];
        let ready = (|| {
            spend(&mut work, slot as usize + 1)?;
            let (_, ProviderValue::Occurrence(provider)) =
                evaluation.analysis_at(node as usize)?.providers().iter().nth(slot as usize)?
            else {
                return None;
            };
            if !std::ptr::eq(provider, fields.provider) {
                return None;
            }
            // Every Target member has a File backing key. When that map
            // has no batch opportunity, keep the exact scalar turn and debit.
            let use_scalar = !prefers_file_alias_batch(&originals.file_nodes, target_count);
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            let use_scalar = use_scalar || scalar;
            if use_scalar {
                return scalar_target_file_rows(
                    originals, &fields, &mut target_rows[..target_count], &mut work,
                );
            }
            let (occurrences, backing, target_aliases) = target_file_aliases(
                originals,
                &fields.target_files[..target_count],
                &fields.target_occurrence,
                &mut work,
            )?;
            for (index, row) in target_rows[..target_count].iter_mut().enumerate() {
                spend(&mut work, 1)?;
                let files = fields.target_files[index].as_ref()?;
                *row = [
                    0,
                    fields.selected_ids[index]?,
                    occurrences[index].unwrap_or(u32::MAX),
                    backing[index].unwrap_or(u32::MAX),
                    files.depth() as u32,
                ];
            }
            Some(target_aliases)
        })();
        let Some(target_aliases) = ready else {
            budget.0 -= available - work;
            return Ok(false);
        };

        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        {
            probe.phase = PairAttemptPhase::TargetSibling;
        }
        let Some(sibling) = target_sibling(
            &mut originals.depsets,
            &mut originals.depset_suffix,
            &fields.target_occurrence,
            fields.prior_sibling,
            &mut work,
        ) else {
            budget.0 -= available - work;
            return Ok(false);
        };
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        {
            probe.phase = PairAttemptPhase::FrozenPrefix;
        }
        let proof = match proof {
            Some(legacy) => Some(legacy),
            None => prefix.and_then(|prefix| {
                originals.resolver.prepare_indexed_frozen_companion(
                    prefix, &fields.raw_keys[..fields.key_len], &mut work,
                ).ok()
            }),
        };
        let Some(proof) = proof else {
            budget.0 -= available - work;
            return Ok(false);
        };
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        {
            probe.phase = PairAttemptPhase::OrdinalTrial;
        }
        let mut wire = (visits, budget.1);
        let result = write_paired_trial(
            &mut originals.resolver,
            sibling,
            &fields.target_occurrence,
            proof,
            &fields.raw_keys[..fields.key_len],
            &mut work,
            |sibling_ordinal, ordinals| {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                {
                    probe.phase = PairAttemptPhase::Wire;
                }
                let mut file_rows = [[0; 6]; super::MAX_MEMBERS];
                for (i, row) in file_rows[..fields.raw_files.count].iter_mut().enumerate() {
                    row[..4].copy_from_slice(&ordinals[1 + i].ordinal().to_be_bytes());
                    row[4] = fields.raw_files.slots[i][1];
                    row[5] = fields.raw_files.native_leaders()[i];
                }
                let mut target_bytes = [[[0u8; 4]; TARGET_WORDS]; SOURCE_FILE_BATCH];
                for (i, row) in target_rows[..target_count].iter_mut().enumerate() {
                    row[0] = ordinals[file_len + 1 + i].ordinal();
                    if target_aliases & (1 << i) != 0 {
                        row[2] = sibling_ordinal;
                    }
                    target_bytes[i] = row.map(u32::to_be_bytes);
                }
                let header = [
                    file_field, fields.file_root[0], fields.file_root[1], ordinals[0].ordinal(),
                    fields.raw_files.count as u32, target_field, sibling_ordinal,
                    fields.target_root[0], fields.target_root[1], ordinals[file_len].ordinal(),
                    target_count as u32,
                ].map(u32::to_be_bytes);
                writer.try_supplement_within(FIELD_PAIR_TAG, &mut wire, |row| {
                    row.charge_shape_visits(fields.raw_files.count + target_count)?;
                    write_slot_fields(row, node, slot, |value| {
                        value.bytes_parts([
                            digests[0], digests[1], header.as_flattened(),
                            file_rows[..fields.raw_files.count].as_flattened(),
                            target_bytes[..target_count].as_flattened().as_flattened(),
                        ])
                    })
                })?
            },
        );
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        {
            probe.wire = (visits - wire.0, budget.1 - wire.1);
        }
        budget.0 -= available - work + visits - wire.0;
        budget.1 = wire.1;
        match result {
            Ok(Ok(())) => Ok(true),
            Err(_) | Ok(Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes | GraphReceiptLimit::Visits))) => Ok(false),
            Ok(Err(error)) => Err(error),
        }
    }
}

#[test]
fn extra_pair_offer_preserves_completion_in_both_live_limits() {
    let completion = (15, 56);
    assert_eq!(pair_offer((100, 200), (16, 112), completion), (1, 56));
    assert_eq!(pair_offer((16, 112), (100, 200), completion), (1, 56));
    assert_eq!(pair_offer((15, 55), (100, 200), completion), (0, 0));
    assert_eq!(pair_offer((100, 200), (14, 56), completion), (0, 0));
}

#[test]
fn tag26_file_alias_batches_preserve_source_order_and_exact_identity() {
    use slug_build_api_v2::AnalysisArtifact;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DepsetOrder;
    use slug_identity_v2::CanonicalLabel;

    let file = |occurrence| {
        let label = CanonicalLabel::parse("@@//pkg:one").unwrap();
        AnalysisDepset::new_with_occurrence(
            occurrence,
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(AnalysisArtifact::Source(label))],
            vec![],
        )
        .unwrap()
    };
    let wrapper = file(AnalysisDepsetOccurrence::new());
    let base = file(AnalysisDepsetOccurrence::new());
    let late = file(AnalysisDepsetOccurrence::new());
    let same_occurrence = file(base.occurrence());
    let different_occurrence = file(AnalysisDepsetOccurrence::new());
    assert_eq!(base, same_occurrence);
    assert_ne!(base.node_identity(), same_occurrence.node_identity());
    assert!(
        !base
            .occurrence()
            .shares_with(&different_occurrence.occurrence())
    );

    let mut originals = Originals::new().unwrap();
    let mut suffix = Depsets::with_capacity(512);
    for _ in 0..511 {
        let filler = file(AnalysisDepsetOccurrence::new());
        originals.depsets.insert(filler.occurrence(), ());
        suffix.insert(AnalysisDepsetOccurrence::new(), ());
        originals.file_nodes.insert(filler.node_identity(), ());
    }
    originals.depsets.insert(base.occurrence(), ());
    originals.depsets.insert(wrapper.occurrence(), ());
    suffix.insert(late.occurrence(), ());
    originals.depset_suffix = DepsetOrdinalSuffix::Open(suffix);
    originals.file_nodes.insert(base.node_identity(), ());
    originals.file_nodes.insert(late.node_identity(), ());
    originals.file_nodes.insert(wrapper.node_identity(), ());

    let files = [
        Some(late.clone()),
        Some(base.clone()),
        Some(same_occurrence),
        Some(wrapper.clone()),
        Some(different_occurrence),
        Some(base),
        Some(late.clone()),
        Some(late),
    ];
    assert!(!prefers_file_alias_batch(&originals.file_nodes, 1));
    assert!(prefers_file_alias_batch(&originals.file_nodes, files.len()));
    assert!(!prefers_file_alias_batch(&Originals::new().unwrap().file_nodes, files.len()));
    let (before, wrapper_key) = (originals.ordinal_checkpoint(), wrapper.occurrence());
    let mut available = 1 << 16;
    let got = target_file_aliases(&originals, &files, &wrapper_key, &mut available).unwrap();
    let spent = (1 << 16) - available;
    assert_eq!(got.2, 1 << 3);
    let suffix_id = Some(MAX_DEPSET_OCCURRENCES as u32 + 511);
    assert_eq!(
        got.0,
        [
            suffix_id,
            Some(511),
            Some(511),
            None,
            None,
            Some(511),
            suffix_id,
            suffix_id
        ]
    );
    assert_eq!(
        got.1,
        [
            Some(512),
            Some(511),
            None,
            Some(513),
            None,
            Some(511),
            Some(512),
            Some(512)
        ]
    );

    let mut scalar_work = 1 << 16;
    for (slot, file) in files.iter().enumerate() {
        let file = file.as_ref().unwrap();
        let occurrence = if file.occurrence() == wrapper_key {
            None
        } else {
            existing_sibling(&originals, &file.occurrence(), &mut scalar_work).unwrap()
        };
        let backing = lookup(
            &originals.file_nodes,
            &file.node_identity(),
            &mut scalar_work,
        )
        .unwrap();
        assert_eq!((got.0[slot], got.1[slot]), (occurrence, backing));
    }
    assert!(spent < (1 << 16) - scalar_work);

    let mut exact = spent;
    assert_eq!(
        target_file_aliases(&originals, &files, &wrapper_key, &mut exact),
        Some(got)
    );
    assert_eq!(exact, 0);
    let mut short = spent - 1;
    assert!(target_file_aliases(&originals, &files, &wrapper_key, &mut short).is_none());
    assert_eq!(originals.ordinal_checkpoint(), before);
}

#[test]
fn target_sibling_uses_only_paid_existing_growth_and_rolls_back() {
    let first = AnalysisDepsetOccurrence::new();
    let sibling = AnalysisDepsetOccurrence::new();
    let setup = || {
        let mut base = Depsets::with_capacity(2);
        base.insert(first.clone(), ());
        (base, DepsetOrdinalSuffix::Closed)
    };
    let (mut base, mut suffix) = setup();
    let mut work = 64;
    let trial = target_sibling(&mut base, &mut suffix, &sibling, None, &mut work).unwrap();
    assert_eq!(trial.ordinal, 1);
    assert!(trial.append.is_some());
    drop(trial);
    assert_eq!(base.len(), 1);
    assert_eq!(base.get_index_of(&first), Some(0));
    assert_eq!(base.get_index_of(&sibling), None);
    let exact = 64 - work;

    let (mut base, mut suffix) = setup();
    let mut short = exact - 1;
    assert!(target_sibling(&mut base, &mut suffix, &sibling, None, &mut short).is_none());
    assert_eq!(base.len(), 1);
    assert_eq!(base.capacity(), 2);
    let mut work = exact;
    let trial = target_sibling(&mut base, &mut suffix, &sibling, None, &mut work).unwrap();
    assert_eq!(work, 0);
    assert_eq!(trial.ordinal, 1);
    drop(trial);
    assert_eq!(base.len(), 1);
    let mut work = 1;
    let reused = target_sibling(&mut base, &mut suffix, &first, Some(0), &mut work).unwrap();
    assert_eq!(reused.ordinal, 0);
    assert!(reused.append.is_none());
    drop(reused);
    assert_eq!(base.get_index_of(&first), Some(0));

    let mut work = exact;
    let trial = target_sibling(&mut base, &mut suffix, &sibling, None, &mut work).unwrap();
    trial.append.unwrap().commit(Hashed::new(sibling.clone()), ());
    assert_eq!(base.get_index_of(&sibling), Some(1));
    assert_eq!(base.capacity(), 2);
}
