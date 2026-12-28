//! A field-only join between the required typed body and its frozen occurrences.

use slug_analysis_v2::ReceiptDirectFileOccurrences;
use slug_analysis_v2::verified_direct_file_occurrences;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::ProviderValue;
use slug_build_api_v2::published_value::PreparedFrozenOrdinals;
use slug_build_api_v2::published_value::PreparedFrozenPrefixIndex;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_build_api_v2::published_value::SealedOccurrenceOrdinal;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptWriter;

use super::super::CqueryCommandEvaluation;
use super::super::CrateOverlayLinks;
use super::super::RequiredCompileDataRoot;
use super::super::artifact_depsets::SealedSourceArtifacts;
use super::super::native_payloads::write_slot_fields;
use super::SealedCrateFields;

#[path = "sealed_crate_compile_pair.rs"]
mod pair;
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime::configured_receipt) use pair::{
    InstalledPairAliasComparison, InstalledPairPreparation, RefusedCompilePair,
};
pub(in crate::runtime::configured_receipt) use pair::{
    CommittedCompilePair, CompilePairRow, PreparedCompileDataPair, PreparedCrateCohort,
};

const TAG: u16 = 24;
const FIELD: &str = "compile_data";
const MAX_MEMBERS: usize = 8;
const FRAME_VISITS: usize = 6 + MAX_MEMBERS;
const MAX_PROVIDER_SLOT: usize = 63;

pub(in crate::runtime::configured_receipt) struct PreparedCompileData<'a> {
    coordinate: [u32; 3],
    root: [u32; 2],
    // The same accepted occurrence owns its immutable frozen provider,
    // including omitted wrapper and File originals reached from that owner.
    provider: &'a ProviderOccurrence,
    raw: ReceiptDirectFileOccurrences,
    proof: PreparedFrozenOrdinals,
    prefix: Option<PreparedFrozenPrefixIndex>,
}

impl PreparedCompileData<'_> {
    pub(in crate::runtime::configured_receipt) const CONTROL_BYTES: usize =
        std::mem::size_of::<Option<Self>>() + PreparedFrozenOrdinals::TRIAL_CONTROL_BYTES;

    pub(in crate::runtime::configured_receipt) fn take_prefix(
        &mut self,
    ) -> Option<PreparedFrozenPrefixIndex> {
        self.prefix.take()
    }

    pub(in crate::runtime::configured_receipt) fn frozen_prefix(&self) -> Option<&PreparedFrozenPrefixIndex> {
        self.prefix.as_ref()
    }

    pub(in crate::runtime::configured_receipt) fn prefix_bytes(&self) -> usize {
        self.prefix.as_ref().map_or(0, PreparedFrozenPrefixIndex::reserved_bytes)
    }

    pub(in crate::runtime::configured_receipt) fn terminal_visit_reserve(&self, source_work: usize) -> usize {
        FRAME_VISITS + self.coordinate[1] as usize + 1
            + slug_build_api_v2::published_value::SealedOccurrenceResolver::primary_frozen_trial_reserve(
                self.raw.frozen_keys().len(),
                source_work,
            )
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(in crate::runtime::configured_receipt) fn receipt_coordinate(&self) -> [u32; 3] {
        self.coordinate
    }
}

fn write_frame(
    writer: &mut GraphReceiptWriter,
    budget: &mut (usize, usize),
    coordinate: [u32; 3],
    root: [u32; 2],
    digests: [&[u8; 32]; 2],
    wrapper: u32,
    members: &[[u8; 6]],
) -> Result<(), GraphReceiptError> {
    let [node, provider, field] = coordinate;
    let header = [field, root[0], root[1], wrapper, members.len() as u32].map(u32::to_be_bytes);
    writer.try_supplement_within(TAG, budget, |row| {
        row.charge_shape_visits(members.len())?;
        write_slot_fields(row, node, provider, |value| {
            value.bytes_parts([
                digests[0],
                digests[1],
                header.as_flattened(),
                members.as_flattened(),
            ])
        })
    })?
}

fn write_ordinal_frame(
    writer: &mut GraphReceiptWriter,
    budget: &mut (usize, usize),
    coordinate: [u32; 3],
    root: [u32; 2],
    digests: [&[u8; 32]; 2],
    ordinals: &[SealedOccurrenceOrdinal],
    raw: &ReceiptDirectFileOccurrences,
) -> Result<(), GraphReceiptError> {
    let mut members = [[0; 6]; MAX_MEMBERS];
    for (i, row) in members[..raw.count].iter_mut().enumerate() {
        row[..4].copy_from_slice(&ordinals[1 + i].ordinal().to_be_bytes());
        row[4] = raw.slots[i][1];
        row[5] = raw.native_leaders()[i];
    }
    write_frame(
        writer,
        budget,
        coordinate,
        root,
        digests,
        ordinals[0].ordinal(),
        &members[..raw.count],
    )
}

fn spend(work: &mut usize, amount: usize) -> Option<()> {
    *work = work.checked_sub(amount)?;
    Some(())
}

impl SealedCrateFields {
    pub(in crate::runtime::configured_receipt) fn prepare_compile_data_supplement<'a>(
        &mut self,
        evaluation: &'a CqueryCommandEvaluation,
        required: &[CrateOverlayLinks],
        roots: &[RequiredCompileDataRoot],
        identity: &ProviderIdentity,
        artifacts: &SealedSourceArtifacts,
        index_bytes: usize,
        work: &mut usize,
    ) -> Option<PreparedCompileData<'a>> {
        let resolver = &mut self.0.as_mut()?.resolver;
        // Required CrateInfo coordinates stay live after the optional whole-provider pass.
        for (node, links) in required.iter().copied().enumerate().rev() {
            spend(work, 1)?;
            if !links.has_evidence() {
                continue;
            }
            let Some((required_field, required_root)) = roots.get(node)?.coordinate() else {
                continue;
            };
            let analysis = evaluation.analysis_at(node)?;
            spend(work, analysis.providers().len())?;
            let Some((slot, (_, ProviderValue::Occurrence(provider)))) = analysis
                .providers()
                .iter()
                .enumerate()
                .find(|(_, (candidate, _))| *candidate == identity)
            else {
                continue;
            };
            if slot > MAX_PROVIDER_SLOT || provider.fields().len() > 32 {
                continue;
            }
            spend(work, 2 * provider.fields().len() + 1)?;
            let Some((field, owner, wrapper)) = compile_data_field(provider) else {
                continue;
            };
            if field != required_field {
                return None;
            }
            let projected = provider.fields().get_index(field)?.1;
            let AnalysisValueKind::Depset(projected) = projected.kind() else {
                continue;
            };
            if !(1..=MAX_MEMBERS).contains(&projected.successors().len()) {
                continue;
            }
            let raw_quote = ReceiptDirectFileOccurrences::WORK_LIMIT;
            spend(work, raw_quote)?;
            let raw = match verified_direct_file_occurrences(owner, FIELD, &wrapper, projected) {
                Ok(Some(raw)) => raw,
                Err(PublishedValueError::Limit(_)) => return None,
                Ok(None) | Err(_) => continue,
            };
            *work += raw_quote - raw.work;
            // Once the deterministic shape/owner has admitted, attempt
            // exactly that row. A resource refusal cannot select a substitute.
            spend(work, 1)?;
            let root = artifacts.committed_root_at(required_root, projected)?;
            let (proof, prefix) = resolver
                .prepare_indexed_frozen_primary(raw.frozen_keys(), work, index_bytes)
                .ok()?;
            return Some(PreparedCompileData {
                coordinate: [node as u32, slot.try_into().ok()?, field as u32],
                root,
                provider,
                raw,
                proof,
                prefix,
            });
        }
        None
    }

    pub(in crate::runtime::configured_receipt) fn write_compile_data_supplement(
        &mut self,
        evaluation: &CqueryCommandEvaluation,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        digests: [&[u8; 32]; 2],
        staged: PreparedCompileData<'_>,
    ) -> Result<bool, GraphReceiptError> {
        let [node, slot, _] = staged.coordinate;
        let coordinate_work = slot as usize + 1;
        let (used, limit) = writer.visit_usage();
        let remaining = budget.0.min(limit - used);
        let Some(available) = remaining.checked_sub(FRAME_VISITS + coordinate_work) else {
            return Ok(false);
        };
        let Some(resolver) = self.0.as_mut().map(|originals| &mut originals.resolver) else {
            return Ok(false);
        };
        budget.0 -= coordinate_work;
        let provider = evaluation.analysis_at(node as usize).and_then(|analysis| {
            let (_, ProviderValue::Occurrence(provider)) =
                analysis.providers().iter().nth(slot as usize)?
            else {
                return None;
            };
            Some(provider)
        });
        if !provider.is_some_and(|provider| std::ptr::eq(provider, staged.provider)) {
            return Ok(false);
        }
        let mut work = available;
        let mut wire = (FRAME_VISITS, budget.1);
        let result = resolver.with_prepared_frozen_ordinal_trial(
            staged.proof,
            staged.raw.frozen_keys(),
            &mut work,
            |ordinals| {
                write_ordinal_frame(
                    writer,
                    &mut wire,
                    staged.coordinate,
                    staged.root,
                    digests,
                    ordinals,
                    &staged.raw,
                )
            },
        );
        budget.0 -= available - work + FRAME_VISITS - wire.0;
        budget.1 = wire.1;
        match result {
            Ok(Ok(())) => Ok(true),
            Err(_) | Ok(Err(GraphReceiptError::Limit(_))) => Ok(false),
            Ok(Err(cause)) => Err(cause),
        }
    }
}

fn compile_data_field(
    provider: &ProviderOccurrence,
) -> Option<(usize, &PublishedValueRef, PublishedValueRef)> {
    let owner = provider.original_origin()?;
    let PublishedNode::Provider(row) = owner.node() else {
        return None;
    };
    let field = row.names.field_index(FIELD)?;
    if row.identity.as_ref() != provider.identity()
        || !row.has_schema
        || row.files_to_run.is_some()
        || row.names.len() > 32
        || provider.fields().get_index_of(FIELD) != Some(field)
    {
        return None;
    }
    let edge = owner.arena().edges(row.values).ok()?.get(field)?;
    let wrapper = owner.arena().resolve(edge).ok()?;
    provider
        .field(FIELD)?
        .original_origin()?
        .same_original(&wrapper)
        .then_some((field, owner, wrapper))
}

#[test]
fn compile_data_field_supplement_binds_bodies_coordinates_and_order_at_exact_limit() {
    use slug_query_v2::receipt::GraphReceiptLimit;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    let make_writer = || {
        GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "selected_providers",
            GraphReceiptLimits::new(1, 128, 4096, 12),
        )
        .unwrap()
    };
    let root = [19, 21];
    let coord = [3, 2, 7];
    let rows = [[0, 0, 0, 4, 0, 0], [0, 0, 0, 4, 1, 0]];
    let write = |coord, root, second_digest, rows: &[[u8; 6]], visits| {
        let mut writer = make_writer();
        let mut budget = (visits, 4096);
        let result = write_frame(
            &mut writer,
            &mut budget,
            coord,
            root,
            [&[1; 32], &second_digest],
            9,
            rows,
        );
        (result, budget.0, writer.finish().unwrap())
    };
    let exact = 6 + rows.len();
    let (result, remaining, admitted) = write(coord, root, [2; 32], &rows, exact);
    assert_eq!((result, remaining, admitted.visits), (Ok(()), 0, exact));
    let (result, _, refused) = write(coord, root, [2; 32], &rows, exact - 1);
    assert_eq!(
        result,
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
    );
    assert_eq!(make_writer().finish().unwrap(), refused);
    for digest in [
        write([3, 2, 6], root, [2; 32], &rows, exact).2,
        write(coord, [19, 22], [2; 32], &rows, exact).2,
        write(coord, root, [3; 32], &rows, exact).2,
        write(coord, root, [2; 32], &[rows[1], rows[0]], exact).2,
        write(coord, root, [2; 32], &[rows[0], rows[0]], exact).2,
    ] {
        assert_ne!(digest, admitted);
    }
}
