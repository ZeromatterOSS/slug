//! An exact pair of ordered CrateInfo File and compact Source Target fields.

use std::num::NonZeroUsize;

use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::published_value::PreparedFrozenPrefixIndex;
use slug_build_api_v2::published_value::SealedOccurrenceOrdinal;
use slug_build_api_v2::published_value::SealedOccurrenceResolver;
use slug_query_v2::receipt::GraphReceiptLimit;
use starlark_map::Hashed;
use starlark_map::small_map::PreparedReservedAppend;
use starlark_map::small_map::SmallMap;

use super::super::super::PendingProofs;
use super::super::super::artifact_depsets::SOURCE_FILE_BATCH;
use super::super::DepsetOrdinalSuffix;
use super::super::Depsets;
use super::super::LATE_DEPSET_OCCURRENCES;
use super::super::MAX_DEPSET_OCCURRENCES;
use super::super::Originals;
use super::super::order_tag;
use super::super::source_target_parts;
use super::super::source_targets::source_field_root;
use super::CqueryCommandEvaluation;
use super::CrateOverlayLinks;
use super::FIELD;
use super::GraphReceiptError;
use super::GraphReceiptWriter;
use super::MAX_PROVIDER_SLOT;
use super::PreparedFrozenOrdinals;
use super::ProviderIdentity;
use super::ProviderOccurrence;
use super::ProviderValue;
use super::PublishedNode;
use super::PublishedValueError;
use super::ReceiptDirectFileOccurrences;
use super::RequiredCompileDataRoot;
use super::SealedCrateFields;
use super::SealedSourceArtifacts;
use super::compile_data_field;
use super::spend;
use super::verified_direct_file_occurrences;
use super::write_slot_fields;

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

const WORK: PublishedValueError = PublishedValueError::Limit("receipt CrateInfo pair work");

#[derive(Default)]
pub(in crate::runtime::configured_receipt) struct PreparedCrateCohort<'a> {
    rows: Vec<PreparedCompileDataPair<'a>>,
}

impl PreparedCrateCohort<'_> {
    pub(in crate::runtime::configured_receipt) const fn minimum_storage_bytes() -> usize {
        std::mem::size_of::<PreparedCompileDataPair<'_>>()
    }
}

pub(in crate::runtime::configured_receipt) struct PreparedCompileDataPair<'a> {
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
    pub(in crate::runtime::configured_receipt) const CONTROL_BYTES: usize = 2
        * std::mem::size_of::<Option<Self>>()
        + PreparedFrozenOrdinals::TRIAL_CONTROL_BYTES
        + FILE_PROOF_CONTROL_BYTES
        + std::mem::size_of::<TargetSibling<'static>>()
        + std::mem::size_of::<PreparedCrateCohort<'static>>()
        + std::mem::size_of::<u8>();
}

fn lookup<K: Eq + std::hash::Hash>(
    map: &SmallMap<K, ()>,
    key: &K,
    work: &mut usize,
) -> Option<Option<u32>> {
    spend(work, 1)?;
    let hash = Hashed::new(key).hash();
    map.find_hashed_bounded(hash, |candidate| Ok(candidate == key), &mut |amount, _| {
        spend(work, amount).ok_or(WORK)
    })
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
            // Preserve the exact shared occurrence if the Target
            // wrapper and this File backing acquire its first ordinal.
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
    // The writer only uses the reserved ordinal. Keep both tables unchanged
    // until the fallible writer and frozen-ordinal transaction succeeds.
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

fn write_pair_frame(
    writer: &mut GraphReceiptWriter,
    wire: &mut (usize, usize),
    [node, slot]: [u32; 2],
    digests: [&[u8; 32]; 2],
    header: [[u8; 4]; 11],
    files: &[[u8; 6]],
    targets: &[[[u8; 4]; TARGET_WORDS]],
) -> Result<(), GraphReceiptError> {
    writer.try_supplement_within(FIELD_PAIR_TAG, wire, |row| {
        row.charge_shape_visits(files.len() + targets.len())?;
        write_slot_fields(row, node, slot, |value| {
            value.bytes_parts([
                digests[0],
                digests[1],
                header.as_flattened(),
                files.as_flattened(),
                targets.as_flattened().as_flattened(),
            ])
        })
    })?
}

fn paired_fields<'a>(
    originals: &Originals,
    artifacts: &mut SealedSourceArtifacts,
    coordinate: (usize, usize),
    provider: &'a ProviderOccurrence,
    required: RequiredCompileDataRoot,
    work: &mut usize,
    established: &mut bool,
) -> Option<PairedFields<'a>> {
    let (required_field, required_root) = required.coordinate()?;
    *established = true;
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
    let PublishedNode::Provider(schema) = owner.node() else {
        return None;
    };
    if schema.names.field_index("compile_data_targets") != Some(target_slot)
        || !provider
            .fields()
            .get_index(target_slot)?
            .1
            .original_origin()?
            .same_original(&target)
    {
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
    let prior_sibling = existing_sibling(originals, &set.occurrence, work)?;
    let quote = ReceiptDirectFileOccurrences::WORK_LIMIT;
    spend(work, quote)?;
    let verified = verified_direct_file_occurrences(owner, FIELD, &wrapper, projected);
    let raw_files = verified.ok()??;
    *work += quote - raw_files.work;

    let mut raw_keys = [raw_files.frozen_keys()[0]; MAX_KEYS];
    let file_len = raw_files.frozen_keys().len();
    raw_keys[..file_len].copy_from_slice(raw_files.frozen_keys());
    let mut charge = |amount| spend(work, amount).ok_or(WORK);
    raw_keys[file_len] = originals
        .resolver
        .resolved_frozen_key_with_work(&target, &mut charge)
        .ok()??;
    let mut target_files = std::array::from_fn(|_| None);
    for (member, input) in inputs.iter().enumerate() {
        charge(1).ok()?;
        if input.is_transitive() {
            return None;
        }
        let leaf = target.arena().resolve(input.edge()).ok()?;
        let (_, files) = source_target_parts(&leaf)?;
        raw_keys[file_len + 1 + member] = originals
            .resolver
            .resolved_frozen_key_with_work(&leaf, &mut charge)
            .ok()??;
        target_files[member] = Some(files.clone());
    }
    let first = target_files[0].as_ref()?.node_identity();
    let mut keys = std::array::from_fn::<_, SOURCE_FILE_BATCH, _>(|_| first.clone());
    for (key, files) in keys.iter_mut().zip(&target_files[..inputs.len()]) {
        charge(1).ok()?;
        *key = files.as_ref()?.node_identity();
    }
    let selected_ids = artifacts
        .selected_source_ids_for_pair(&keys[..inputs.len()], work)
        .ok()?;
    if selected_ids[..inputs.len()].iter().any(Option::is_none) {
        return None;
    }
    Some(PairedFields {
        coordinate: [
            coordinate.0 as u32,
            coordinate.1 as u32,
            field as u32,
            target_slot as u32,
        ],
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
        staged_bytes: usize,
        work: &mut usize,
    ) -> PreparedCrateCohort<'a> {
        let mut cohort = PreparedCrateCohort::default();
        let rows = &mut cohort.rows;
        let Some(originals) = self.0.as_mut() else {
            return cohort;
        };
        let capacity = (staged_bytes / PreparedCrateCohort::minimum_storage_bytes())
            .min(*work)
            .min(evaluation.analyses().len());
        if capacity == 0 || rows.try_reserve_exact(capacity).is_err() || rows.capacity() != capacity
        {
            return cohort;
        }
        let _ = (|| {
            let blocks = evaluation.analyses().len().div_ceil(u64::BITS as usize);
            for (block, mut members) in pending[..blocks].iter().copied().enumerate().rev() {
                spend(work, 1)?;
                while members != 0 {
                    spend(work, 1)?;
                    let bit = u64::BITS - 1 - members.leading_zeros();
                    let node = block * u64::BITS as usize + bit as usize;
                    members &= !(1u64 << bit);
                    if !required.get(node)?.has_evidence() {
                        continue;
                    }
                    let required = *roots.get(node)?;
                    if required.coordinate().is_none() {
                        continue;
                    }
                    let analysis = evaluation.analysis_at(node)?;
                    spend(work, analysis.providers().len())?;
                    let (slot, (_, ProviderValue::Occurrence(provider))) = analysis
                        .providers()
                        .iter()
                        .enumerate()
                        .find(|(_, (candidate, _))| *candidate == identity)?
                    else {
                        return None;
                    };
                    if slot > MAX_PROVIDER_SLOT {
                        continue;
                    }
                    let mut established = false;
                    let Some(fields) = paired_fields(
                        originals,
                        artifacts,
                        (node, slot),
                        provider,
                        required,
                        work,
                        &mut established,
                    ) else {
                        // Unsupported shapes do not compete. Once the closed shape
                        // reaches the sibling proof, a refusal keeps this coordinate.
                        if established {
                            return None;
                        }
                        continue;
                    };
                    rows.push(PreparedCompileDataPair { fields });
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
        cohort
    }

    pub(in crate::runtime::configured_receipt) fn write_compile_data_cohort(
        &mut self,
        evaluation: &CqueryCommandEvaluation,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        digests: [&[u8; 32]; 2],
        cohort: PreparedCrateCohort<'_>,
        prefix: &PreparedFrozenPrefixIndex,
    ) -> Result<(), GraphReceiptError> {
        for pair in cohort.rows {
            if !self.write_compile_data_pair(evaluation, writer, budget, digests, pair, prefix)? {
                break;
            }
        }
        Ok(())
    }

    fn write_compile_data_pair(
        &mut self,
        evaluation: &CqueryCommandEvaluation,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        digests: [&[u8; 32]; 2],
        staged: PreparedCompileDataPair<'_>,
        prefix: &PreparedFrozenPrefixIndex,
    ) -> Result<bool, GraphReceiptError> {
        let PreparedCompileDataPair { fields } = staged;
        let [node, slot, file_field, target_field] = fields.coordinate;
        let file_len = fields.raw_files.frozen_keys().len();
        let target_count = fields.key_len - file_len - 1;
        let (used, limit) = writer.visit_usage();
        let visits = 6 + fields.raw_files.count + target_count;
        let Some(available) = budget.0.min(limit - used).checked_sub(visits) else {
            return Ok(false);
        };
        let Some(originals) = self.0.as_mut() else {
            return Ok(false);
        };
        let mut work = available;
        let mut target_rows = [[0u32; TARGET_WORDS]; SOURCE_FILE_BATCH];
        let ready = (|| {
            spend(&mut work, slot as usize + 1)?;
            let (_, ProviderValue::Occurrence(provider)) = evaluation
                .analysis_at(node as usize)?
                .providers()
                .iter()
                .nth(slot as usize)?
            else {
                return None;
            };
            if !std::ptr::eq(provider, fields.provider) {
                return None;
            }
            // Every Target member has a File backing key. When that map has
            // no batch opportunity, keep the exact scalar turn and debit.
            if !prefers_file_alias_batch(&originals.file_nodes, target_count) {
                return scalar_target_file_rows(
                    originals,
                    &fields,
                    &mut target_rows[..target_count],
                    &mut work,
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
        let Ok(proof) = originals.resolver.prepare_indexed_frozen_companion(
            prefix,
            &fields.raw_keys[..fields.key_len],
            &mut work,
        ) else {
            budget.0 -= available - work;
            return Ok(false);
        };
        let mut wire = (visits, budget.1);
        let result = write_paired_trial(
            &mut originals.resolver,
            sibling,
            &fields.target_occurrence,
            proof,
            &fields.raw_keys[..fields.key_len],
            &mut work,
            |sibling_ordinal, ordinals| {
                let mut file_rows = [[0; 6]; super::MAX_MEMBERS];
                for (i, row) in file_rows[..fields.raw_files.count].iter_mut().enumerate() {
                    row[..4].copy_from_slice(&ordinals[1 + i].ordinal().to_be_bytes());
                    row[4] = fields.raw_files.descriptor_leaders[i];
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
                    file_field,
                    fields.file_root[0],
                    fields.file_root[1],
                    ordinals[0].ordinal(),
                    fields.raw_files.count as u32,
                    target_field,
                    sibling_ordinal,
                    fields.target_root[0],
                    fields.target_root[1],
                    ordinals[file_len].ordinal(),
                    target_count as u32,
                ]
                .map(u32::to_be_bytes);
                write_pair_frame(
                    writer,
                    &mut wire,
                    [node, slot],
                    digests,
                    header,
                    &file_rows[..fields.raw_files.count],
                    &target_bytes[..target_count],
                )
            },
        );
        budget.0 -= available - work + visits - wire.0;
        budget.1 = wire.1;
        match result {
            Ok(Ok(())) => Ok(true),
            Err(_)
            | Ok(Err(GraphReceiptError::Limit(
                GraphReceiptLimit::Bytes | GraphReceiptLimit::Visits,
            ))) => Ok(false),
            Ok(Err(error)) => Err(error),
        }
    }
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
}

#[test]
fn paired_compile_data_wire_refusal_rolls_back_both_ordinal_banks() {
    use std::sync::Arc;

    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    #[derive(Debug)]
    struct Originals([u8; 4]);

    impl PublishedOriginalBinding for Originals {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn root_count(&self) -> usize {
            self.0.len()
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            NonZeroUsize::new(std::ptr::from_ref(self.0.get(slot.index())?).addr())
        }
    }

    let mut draft = PublishedValueArenaBuilder::new();
    let nodes = std::array::from_fn::<_, 4, _>(|position| {
        let node = draft.reserve().unwrap();
        let value = draft.none_leaf().unwrap();
        draft.set_node(node, value).unwrap();
        draft
            .set_original_slot(node, PublishedRootSlot::new(position).unwrap())
            .unwrap();
        node
    });
    let arena = draft.seal(Arc::new(Originals([0; 4]))).unwrap();
    let value = |position: usize| arena.value(nodes[position]).unwrap();
    let occurrence = AnalysisDepsetOccurrence::new();
    let new_writer = || {
        GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "selected_providers",
            GraphReceiptLimits::new(1, 128, 4096, 12),
        )
        .unwrap()
    };
    let attempt = |mut wire| {
        let mut resolver = SealedOccurrenceResolver::new(1, 2048, 8192).unwrap();
        resolver.allow_late_ordinal_suffix(1).unwrap();
        assert_eq!(resolver.identify(&value(0)).unwrap().unwrap().ordinal(), 0);
        // Fill the resident suffix before retaining its ordered prefix.
        assert_eq!(resolver.identify(&value(1)).unwrap().unwrap().ordinal(), 1);
        let keys = std::array::from_fn::<_, 4, _>(|position| {
            resolver
                .resolved_frozen_key_with_work(&value(position), &mut |_| Ok(()))
                .unwrap()
                .unwrap()
        });
        let bytes = resolver.prepared_frozen_prefix_index_bytes().unwrap();
        let (primary, prefix) = resolver
            .prepare_indexed_frozen_primary(&keys[..1], &mut 1024, bytes)
            .unwrap();
        let prefix = prefix.unwrap();
        // Leave the tiny suffix layout so the reversible table actually opens.
        resolver.extend_final_ordinals(96, 0, 0).unwrap();
        resolver
            .with_prepared_frozen_ordinal_trial(primary, &keys[..1], &mut 128, |_| Ok::<_, ()>(()))
            .unwrap()
            .unwrap();
        let before = resolver.ordinal_checkpoint();
        let proof = resolver
            .prepare_indexed_frozen_companion(&prefix, &keys[2..], &mut 128)
            .unwrap();

        let mut siblings = Depsets::with_capacity(1);
        let mut suffix = DepsetOrdinalSuffix::Closed;
        let sibling =
            target_sibling(&mut siblings, &mut suffix, &occurrence, None, &mut 128).unwrap();
        let mut writer = new_writer();
        let result = write_paired_trial(
            &mut resolver,
            sibling,
            &occurrence,
            proof,
            &keys[2..],
            &mut 128,
            |sibling, ordinals| {
                let file = ordinals[0].ordinal();
                let target = ordinals[1].ordinal();
                let header = [4, 5, 6, file, 1, 5, sibling, 1, 1, target, 1].map(u32::to_be_bytes);
                let mut file_rows = [[0u8; 6]];
                file_rows[0][..4].copy_from_slice(&file.to_be_bytes());
                let target_rows = [[target, 7, sibling, 8, 1].map(u32::to_be_bytes)];
                write_pair_frame(
                    &mut writer,
                    &mut wire,
                    [1, 2],
                    [&[1; 32], &[2; 32]],
                    header,
                    &file_rows,
                    &target_rows,
                )
            },
        )
        .unwrap();
        let ordinal_delta = resolver.ordinal_checkpoint() - before;
        (
            result,
            wire,
            ordinal_delta,
            siblings.len(),
            writer.finish().unwrap(),
        )
    };
    // Supplement framing, two body digest anchors, ordered header and two slots.
    let exact = (8, 37 + 2 * 32 + 11 * 4 + 6 + TARGET_WORDS * 4);
    let (accepted, remaining, new_frozen, new_sibling, digest) = attempt(exact);
    assert_eq!(
        (accepted, remaining, new_frozen, new_sibling),
        (Ok(()), (0, 0), 2, 1)
    );
    assert_eq!(digest.visits, 8);
    for (allowance, limit) in [
        ((exact.0 - 1, exact.1), GraphReceiptLimit::Visits),
        ((exact.0, exact.1 - 1), GraphReceiptLimit::Bytes),
    ] {
        let (refused, _, new_frozen, new_sibling, digest) = attempt(allowance);
        assert_eq!(refused, Err(GraphReceiptError::Limit(limit)));
        assert_eq!((new_frozen, new_sibling), (0, 0));
        assert_eq!(new_writer().finish().unwrap(), digest);
    }
}
