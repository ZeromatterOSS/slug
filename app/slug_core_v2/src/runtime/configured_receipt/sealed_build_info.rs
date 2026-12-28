//! Exact sealed BuildInfo bodies and their direct Rust dependency wrapper.

use std::sync::Arc;

use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::published_value::PublishedEdge;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueIdentity;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_query_v2::receipt::GraphReceiptValue;
use starlark_map::small_map::SmallMap;

use super::Originals;
use super::ReceiptConfigurations;
use super::Written;
use super::descriptor_error;
use super::order_tag;
use super::super::write_crate_artifact_with;
use super::super::build_info_shapes::BUILD_INFO_FIELDS;
use super::super::build_info_shapes::PROVIDERS_SOURCE;
use super::super::GraphReceiptError;
use super::super::GraphReceiptLimit;

const MAX_MEMBERS: usize = 512;
const MAX_MEMBER_PROBES: usize = 8192;
pub(super) const MAX_SYNTHETIC: usize = 4096;
pub(super) const SYNTHETIC_ORIGINAL_BIT: u32 = 1 << 31;
const NATIVE_LEAF: u32 = u32::MAX;
const FILE_DAG: u32 = 3;
const VARIANT_FIELDS: [&str; 5] = [
    "build_info",
    "cc_info",
    "crate_group_info",
    "crate_info",
    "dep_info",
];
type Aliases = SmallMap<PublishedValueIdentity, ()>;
const PROVIDER_FRAME_PROBES: usize = 16;
pub(in crate::runtime::configured_receipt) const MAX_PENDING_BUILD_INFOS: usize =
    MAX_MEMBER_PROBES / PROVIDER_FRAME_PROBES;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub(in crate::runtime::configured_receipt) enum BuildInfoRetry {
    Transitive = 0,
    OrdinalEntries = 1 << (u16::BITS - 1),
}

pub(in super::super) fn is_build_info(identity: &ProviderIdentity) -> bool {
    identity.user_id().is_some_and(|id| {
        id.source_label() == PROVIDERS_SOURCE && id.exported_name() == "BuildInfo"
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(in crate::runtime::configured_receipt) enum BuildInfoRefusal {
    MissingOriginal,
    ProviderWork,
    Schema,
    CompileDataRoot,
    CompileDataMembers,
    CompileDataType,
    CompileDataWork,
    CompileDataFile,
    OptionalFile,
    OriginalUnavailable,
    OriginalBudget,
    SyntheticOrdinal,
    OrdinalEntries,
    DepsetOrdinal,
    NativeNodeOrdinal,
    Transitive,
    CompileDataDag,
    OriginalWork,
    OriginalBytes,
    OriginalSlots,
    OriginalArenas,
}

impl BuildInfoRefusal {
    pub(in crate::runtime::configured_receipt) fn retry(self) -> Option<BuildInfoRetry> {
        match self {
            Self::Transitive => Some(BuildInfoRetry::Transitive),
            Self::OrdinalEntries => Some(BuildInfoRetry::OrdinalEntries),
            _ => None,
        }
    }

    pub(in crate::runtime::configured_receipt) fn is_work_refusal(reason: &str) -> bool {
        [Self::ProviderWork, Self::CompileDataWork]
            .into_iter()
            .any(|refusal| refusal.reason() == reason)
    }

    pub(in crate::runtime::configured_receipt) const NAMES: [&str; Self::CompileDataDag as usize + 1] = [
        "build_info_missing_original",
        "build_info_provider_work",
        "build_info_schema",
        "build_info_compile_data_root",
        "build_info_compile_data_members",
        "build_info_compile_data_type",
        "build_info_compile_data_work",
        "build_info_compile_data_file",
        "build_info_optional_file",
        "build_info_original_unavailable",
        "build_info_original_budget",
        "build_info_synthetic_ordinal",
        "build_info_ordinal_entries",
        "build_info_depset_ordinal",
        "build_info_native_node_ordinal",
        "build_info_transitive_deferred",
        "build_info_compile_data_dag",
    ];

    pub(in crate::runtime::configured_receipt) const ORIGINAL_BUDGET_DETAIL_NAMES: [&str; 4] = [
        "build_info_original_work_limit",
        "build_info_original_byte_limit",
        "build_info_original_slot_limit",
        "build_info_original_arena_limit",
    ];

    pub(in crate::runtime::configured_receipt) fn reason(self) -> &'static str {
        let index = self as usize;
        if index < Self::NAMES.len() {
            Self::NAMES[index]
        } else {
            Self::ORIGINAL_BUDGET_DETAIL_NAMES[index - Self::NAMES.len()]
        }
    }
}

pub(super) struct Budget {
    probes: usize,
    synthetic: Aliases,
}

impl Budget {
    pub(super) fn new() -> Self {
        Self {
            probes: MAX_MEMBER_PROBES,
            synthetic: Aliases::with_capacity(MAX_SYNTHETIC),
        }
    }

    pub(super) fn scratch_bytes() -> Option<usize> {
        Aliases::storage_bytes_for_capacity(MAX_SYNTHETIC)?
            .checked_add(MAX_MEMBERS * std::mem::size_of::<File>())?
            .checked_add(std::mem::size_of::<BuildInfoDeps>())
    }

    pub(super) fn synthetic_ordinal_storage_is_live(&self) -> bool {
        // The table starts with a fixed reservation. Clearing fresh rows
        // preserves it, and only retirement replaces it with an empty map.
        self.synthetic.capacity() != 0
    }

    pub(super) fn retire_for_source_targets(&mut self) -> Option<usize> {
        if !self.synthetic_ordinal_storage_is_live() {
            return None;
        }
        let credit = Self::scratch_bytes()?;
        drop(std::mem::take(&mut self.synthetic));
        self.probes = 0;
        Some(credit)
    }

    pub(super) fn synthetic_checkpoint(&self) -> usize {
        self.synthetic.len()
    }

    pub(super) fn discard_synthetic_after(&mut self, checkpoint: usize) {
        while self.synthetic.len() > checkpoint {
            let _ = self.synthetic.pop();
        }
    }

    fn admit_provider_frame(&mut self) -> bool {
        self.probe(PROVIDER_FRAME_PROBES)
    }

    pub(super) fn exchange_probe_work(&mut self, remaining: &mut usize) {
        std::mem::swap(&mut self.probes, remaining);
    }

    pub(super) fn probe(&mut self, slots: usize) -> bool {
        let Some(remaining) = self.probes.checked_sub(slots) else {
            return false;
        };
        self.probes = remaining;
        true
    }
}

struct File {
    occurrence: u32,
    artifact: Option<AnalysisArtifact>,
}

#[derive(Clone, Copy)]
enum ArtifactRole {
    File,
    OutDir,
    CompileData,
}

impl File {
    fn write(
        &self,
        value: GraphReceiptValue<'_>,
        configuration_id: impl FnMut(&Arc<[u8]>) -> Result<u32, GraphReceiptError>,
    ) -> Written {
        match &self.artifact {
            Some(artifact) => {
                write_crate_artifact_with(value, artifact, Some(self.occurrence), configuration_id)
            }
            None => value.u32(self.occurrence),
        }
    }
}

// A refused optional shape leaves the caller's coverage bit unclaimed.
macro_rules! admit {
    ($value:expr) => {
        match $value {
            Some(value) => value,
            None => return Ok(None),
        }
    };
}

#[path = "sealed_build_info_file_dag.rs"]
mod file_dag;

use file_dag::FileDag;

pub(super) struct BuildInfoDeps {
    // Outer depset, variant identity and four explicitly absent arms.
    identities: [u32; 9],
    variant_order: [u8; 5],
    body: BuildInfoBody,
}

impl BuildInfoDeps {
    pub(super) fn capture(
        originals: &mut Originals,
        origin: &PublishedValueRef,
    ) -> Result<Option<Self>, GraphReceiptError> {
        originals.try_capture(|originals| Self::capture_body(originals, origin))
    }

    fn capture_body(
        originals: &mut Originals,
        origin: &PublishedValueRef,
    ) -> Result<Option<Self>, GraphReceiptError> {
        let PublishedNode::Depset(deps) = origin.node() else {
            return Ok(None);
        };
        if deps.element_type != AnalysisValueType::Struct {
            return Ok(None);
        }
        let inputs = origin.arena().depset_inputs(deps).map_err(descriptor_error)?;
        let input = admit!(inputs.get(0).filter(|edge| inputs.len() == 1 && !edge.is_transitive()));
        if !originals.build_info.admit_provider_frame() {
            return Ok(None);
        }
        let variant = origin.arena().resolve(input.edge()).map_err(descriptor_error)?;
        let (variant_order, [build, absent @ ..]) =
            admit!(provider_fields(&variant, "DepVariantInfo", VARIANT_FIELDS)?);
        // A populated Rust or C++ arm is outside this singleton BuildInfo
        // proof. Check the fixed schema before requesting any originals.
        let mut absent_nodes = [const { None }; 4];
        for (node, edge) in absent_nodes.iter_mut().zip(absent) {
            let value = variant.arena().resolve(edge).map_err(descriptor_error)?;
            if value.value_type() != AnalysisValueType::None {
                return Ok(None);
            }
            *node = Some(value);
        }
        let mut identities = [0; 9];
        identities[..5].copy_from_slice(&[
            admit!(original_ordinal(originals, origin)?),
            admit!(originals.depset_ordinal(&deps.occurrence)),
            order_tag(deps.order),
            u32::try_from(deps.depth).map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Depth))?,
            admit!(original_ordinal(originals, &variant)?),
        ]);
        for (identity, node) in identities[5..].iter_mut().zip(absent_nodes) {
            let node = node.expect("all four absent arms were checked");
            *identity = admit!(original_ordinal(originals, &node)?);
        }
        let build = variant.arena().resolve(build).map_err(descriptor_error)?;
        let body = admit!(BuildInfoBody::capture_prepaid(
            originals, &build, None, None, &mut BuildInfoRefusal::Schema,
        )?);
        Ok(Some(Self {
            identities,
            variant_order,
            body,
        }))
    }

    pub(super) fn write(
        &self,
        value: GraphReceiptValue<'_>,
        configs: &mut ReceiptConfigurations,
    ) -> Written {
        self.body
            .write(value, configs, Some((&self.identities, &self.variant_order)))
    }
}

/// Complete body for the admitted BuildInfo declaration with a direct
/// compile_data root.
pub(super) struct BuildInfoBody {
    // Provider, compile_data, representation, occurrence, order, depth, node.
    identities: [u32; 7],
    build_order: [u8; 7],
    optional: [File; 6],
    members: Vec<File>,
}

/// The late provider lane may also own a File DAG. Keeping it separate
/// preserves the required BuildInfo and CrateInfo scratch admission.
pub(super) struct AdmittedBuildInfoBody {
    body: BuildInfoBody,
    dag: Option<FileDag>,
}

impl AdmittedBuildInfoBody {
    pub(super) fn extra_scratch_bytes() -> Option<usize> {
        FileDag::scratch_bytes()?.checked_add(std::mem::size_of::<Option<FileDag>>())
    }

    pub(super) fn capture(
        originals: &mut Originals,
        build: &PublishedValueRef,
        definition_alias: Option<u32>,
        refusal: &mut BuildInfoRefusal,
    ) -> Result<Option<Self>, GraphReceiptError> {
        *refusal = BuildInfoRefusal::ProviderWork;
        if !originals.build_info.admit_provider_frame() {
            return Ok(None);
        }
        originals.try_capture(|originals| {
            let mut dag = None;
            Ok(BuildInfoBody::capture_prepaid(
                originals, build, definition_alias, Some(&mut dag), refusal,
            )?
                .map(|body| Self { body, dag }))
        })
    }

    pub(super) fn capture_from_residual(
        originals: &mut Originals,
        build: &PublishedValueRef,
        definition_alias: Option<u32>,
        refusal: &mut BuildInfoRefusal,
        remaining_visits: &mut usize,
    ) -> Result<Option<Self>, GraphReceiptError> {
        // The terminal attempt borrows the remaining joint visits. Retire
        // its actual shape debit before quoting any emitted record.
        originals.build_info.exchange_probe_work(remaining_visits);
        let result = Self::capture(originals, build, definition_alias, refusal);
        originals.build_info.exchange_probe_work(remaining_visits);
        result
    }

    pub(super) fn write(
        &self,
        value: GraphReceiptValue<'_>,
        configs: &mut ReceiptConfigurations,
    ) -> Written {
        self.body
            .write_with(value, None, self.dag.as_ref(), |bytes| configs.admitted_id(bytes))
    }
}

impl BuildInfoBody {
    #[cfg(test)]
    pub(super) fn capture(
        originals: &mut Originals,
        build: &PublishedValueRef,
    ) -> Result<Option<Self>, GraphReceiptError> {
        Self::capture_selected(originals, build, &mut BuildInfoRefusal::Schema)
    }

    pub(super) fn capture_selected(
        originals: &mut Originals,
        build: &PublishedValueRef,
        refusal: &mut BuildInfoRefusal,
    ) -> Result<Option<Self>, GraphReceiptError> {
        *refusal = BuildInfoRefusal::ProviderWork;
        if !originals.build_info.admit_provider_frame() {
            return Ok(None);
        }
        originals.try_capture(|originals| {
            Self::capture_prepaid(originals, build, None, None, refusal)
        })
    }

    // The nested wrapper already prepays its provider frame.
    fn capture_prepaid(
        originals: &mut Originals,
        build: &PublishedValueRef,
        definition_alias: Option<u32>,
        mut admitted_dag: Option<&mut Option<FileDag>>,
        refusal: &mut BuildInfoRefusal,
    ) -> Result<Option<Self>, GraphReceiptError> {
        *refusal = BuildInfoRefusal::Schema;
        let (build_order, [compile_data, optional_edges @ ..]) =
            admit!(provider_fields(build, "BuildInfo", BUILD_INFO_FIELDS)?);
        let mut identities = [0; 7];
        let root = build.arena().resolve(compile_data).map_err(descriptor_error)?;
        let mut members = Vec::new();
        *refusal = BuildInfoRefusal::CompileDataRoot;
        match root.node() {
            PublishedNode::Depset(files) => {
                let inputs = root.arena().depset_inputs(files).map_err(descriptor_error)?;
                identities[..2].copy_from_slice(&admit!(admit_compile_data(
                    originals,
                    [build, &root],
                    &mut members,
                    inputs.len(),
                    files.element_type,
                    definition_alias,
                    refusal,
                )?));
                *refusal = BuildInfoRefusal::DepsetOrdinal;
                identities[2..].copy_from_slice(&[
                    1,
                    admit!(originals.depset_ordinal(&files.occurrence)),
                    order_tag(files.order),
                    u32::try_from(files.depth).map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Depth))?,
                    NATIVE_LEAF,
                ]);
                for input in inputs.iter() {
                    if input.is_transitive() {
                        let Some(dag) = admitted_dag.as_deref_mut() else {
                            *refusal = BuildInfoRefusal::Transitive;
                            return Ok(None);
                        };
                        drop(std::mem::take(&mut members));
                        *dag = Some(admit!(FileDag::capture(
                            originals,
                            &root,
                            [identities[1], identities[3], NATIVE_LEAF],
                            refusal,
                        )?));
                        identities[2] = FILE_DAG;
                        break;
                    }
                    let leaf = root.arena().resolve(input.edge()).map_err(descriptor_error)?;
                    members.push(admit!(read_file_with_refusal(
                        originals, &leaf, ArtifactRole::CompileData, false, refusal,
                    )?));
                }
            }
            PublishedNode::Native(value) if value.value().original_origin().is_none() => {
                let AnalysisValueKind::Depset(files) = value.value().kind() else {
                    return Ok(None);
                };
                let inputs = files.successors();
                identities[..2].copy_from_slice(&admit!(admit_compile_data(
                    originals,
                    [build, &root],
                    &mut members,
                    inputs.len(),
                    files.element_type(),
                    definition_alias,
                    refusal,
                )?));
                *refusal = BuildInfoRefusal::DepsetOrdinal;
                let occurrence = admit!(originals.depset_ordinal(&files.occurrence()));
                let depth = u32::try_from(files.depth())
                    .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Depth))?;
                *refusal = BuildInfoRefusal::NativeNodeOrdinal;
                let node = admit!(originals.file_node_ordinal(files.node_identity()));
                identities[2..].copy_from_slice(&[2, occurrence, order_tag(files.order()), depth, node]);
                for input in inputs {
                    let AnalysisDepsetSuccessor::Direct(leaf) = input else {
                        let Some(dag) = admitted_dag.as_deref_mut() else {
                            *refusal = BuildInfoRefusal::Transitive;
                            return Ok(None);
                        };
                        drop(std::mem::take(&mut members));
                        *dag = Some(admit!(FileDag::capture(
                            originals, &root, [identities[1], occurrence, node], refusal,
                        )?));
                        identities[2] = FILE_DAG;
                        break;
                    };
                    *refusal = BuildInfoRefusal::CompileDataFile;
                    members.push(File {
                        occurrence: NATIVE_LEAF,
                        artifact: Some(admit!(artifact(leaf, ArtifactRole::CompileData))),
                    });
                }
            }
            _ => return Ok(None),
        }
        let mut optional = [const { None }; 6];
        for (slot, edge) in optional_edges.into_iter().enumerate() {
            let leaf = build.arena().resolve(edge).map_err(descriptor_error)?;
            optional[slot] = Some(admit!(read_file_with_refusal(
                originals, &leaf, optional_role(slot), true, refusal,
            )?));
        }
        Ok(Some(Self {
            identities,
            build_order,
            optional: optional.map(|file| file.expect("all six typed fields")),
            members,
        }))
    }

    pub(super) fn write(
        &self,
        value: GraphReceiptValue<'_>,
        configs: &mut ReceiptConfigurations,
        variant: Option<(&[u32; 9], &[u8; 5])>,
    ) -> Written {
        self.write_with(value, variant, None, |bytes| configs.register(bytes))
    }

    fn write_with(
        &self,
        value: GraphReceiptValue<'_>,
        variant: Option<(&[u32; 9], &[u8; 5])>,
        dag: Option<&FileDag>,
        mut configuration_id: impl FnMut(&Arc<[u8]>) -> Result<u32, GraphReceiptError>,
    ) -> Written {
        value.record(1, |row| {
            let identities = self.identities.map(u32::to_be_bytes);
            row.field(1, |value| {
                if let Some((outer, order)) = variant {
                    let outer = outer.map(u32::to_be_bytes);
                    // Retain the existing BuildInfoDeps byte preimage.
                    value.bytes_parts([
                        outer.as_flattened(),
                        identities.as_flattened(),
                        order,
                        &self.build_order,
                    ])
                } else {
                    value.bytes_parts([identities.as_flattened(), &self.build_order])
                }
            })?;
            row.field(2, |value| {
                value.sequence(self.optional.len(), |items| {
                    for file in &self.optional {
                        items.item(|value| file.write(value, &mut configuration_id))?;
                    }
                    Ok(())
                })
            })?;
            row.field(3, |value| {
                if let Some(dag) = dag {
                    return dag.write(value, &mut configuration_id);
                }
                value.sequence(self.members.len(), |items| {
                    for file in &self.members {
                        items.item(|value| file.write(value, &mut configuration_id))?;
                    }
                    Ok(())
                })
            })
        })
    }
}

// The caller has proved the same frozen BuildInfo and an already written body.
// Compare the selected descriptor's interpretation in that same ordinal domain.
pub(super) fn committed_alias(
    originals: &mut Originals,
    value: &PublishedValueRef,
    metered: bool,
) -> Result<Option<u32>, GraphReceiptError> {
    let index = if metered {
        let probes = &mut originals.build_info;
        match originals
            .resolver
            .existing_resolved_ordinal_with_work(value, |work| {
                probes
                    .probe(work)
                    .then_some(())
                    .ok_or(PublishedValueError::Limit(
                        "terminal BuildInfo alias probes",
                    ))
            }) {
            Ok(index) => index,
            Err(PublishedValueError::Limit(_)) => None,
            Err(error) => return Err(descriptor_error(error)),
        }
    } else {
        originals.resolver.existing_resolved_ordinal(value)
    };
    Ok(index.map(|index| index.ordinal()))
}

pub(super) fn matches_committed_body(
    originals: &mut Originals,
    selected: &PublishedValueRef,
    committed: &PublishedValueRef,
    metered: bool,
) -> Result<bool, GraphReceiptError> {
    if !originals.build_info.admit_provider_frame() {
        return Ok(false);
    }
    let (PublishedNode::Provider(left), PublishedNode::Provider(right)) =
        (selected.node(), committed.node())
    else {
        return Ok(false);
    };
    if left.identity != right.identity {
        return Ok(false);
    }
    let Some((left_order, left)) = provider_fields(selected, "BuildInfo", BUILD_INFO_FIELDS)? else {
        return Ok(false);
    };
    let Some((right_order, right)) = provider_fields(committed, "BuildInfo", BUILD_INFO_FIELDS)? else {
        return Ok(false);
    };
    if left_order != right_order {
        return Ok(false);
    }
    for (slot, (left, right)) in left.into_iter().zip(right).enumerate() {
        let left = selected.arena().resolve(left).map_err(descriptor_error)?;
        let right = committed.arena().resolve(right).map_err(descriptor_error)?;
        if left.same_original(&right) {
            continue;
        }
        // Sharing the exact compile_data descriptor binds its complete DAG.
        if slot == 0 {
            return Ok(false);
        }
        let Some(ordinal) = committed_alias(originals, &left, metered)? else {
            return Ok(false);
        };
        let role = optional_role(slot - 1);
        let Some(file) = file_view(&left, role, true)? else {
            return Ok(false);
        };
        if committed_alias(originals, &right, metered)? != Some(ordinal)
            || file_view(&right, role, true)? != Some(file)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn provider_fields<const N: usize>(
    node: &PublishedValueRef,
    name: &str,
    expected: [&str; N],
) -> Result<Option<([u8; N], [PublishedEdge; N])>, GraphReceiptError> {
    let PublishedNode::Provider(row) = node.node() else {
        return Ok(None);
    };
    let Some(id) = row.identity.as_ref().user_id() else {
        return Ok(None);
    };
    if id.source_label() != PROVIDERS_SOURCE
        || id.exported_name() != name
        || !row.has_schema
        || row.files_to_run.is_some()
        || row.names.len() != N
    {
        return Ok(None);
    }
    let edges = node.arena().edges(row.values).map_err(descriptor_error)?;
    if edges.len() != N {
        return Err(GraphReceiptError::Unsupported("invalid sealed BuildInfo provider arity"));
    }
    let mut order = [0; N];
    let mut fields = [None; N];
    for (position, (field, edge)) in row.names.iter().zip(edges.iter()).enumerate() {
        let Some(role) = expected.iter().position(|candidate| *candidate == field.as_str()) else {
            return Ok(None);
        };
        if fields[role].replace(edge).is_some() {
            return Ok(None);
        }
        order[position] = role as u8;
    }
    Ok(Some((order, fields.map(|field| field.expect("exact unique schema")))))
}

pub(super) fn original_ordinal(
    originals: &mut Originals,
    node: &PublishedValueRef,
) -> Result<Option<u32>, GraphReceiptError> {
    original_ordinal_with_refusal(originals, node, &mut BuildInfoRefusal::OriginalUnavailable)
}

fn original_ordinal_with_refusal(
    originals: &mut Originals,
    node: &PublishedValueRef,
    refusal: &mut BuildInfoRefusal,
) -> Result<Option<u32>, GraphReceiptError> {
    *refusal = BuildInfoRefusal::OriginalUnavailable;
    if node.original_slot().is_some() {
        return match originals.resolver.identify(node) {
            Ok(ordinal) => Ok(ordinal.map(|ordinal| ordinal.ordinal())),
            Err(PublishedValueError::Limit("receipt original occurrence entries")) => {
                *refusal = BuildInfoRefusal::OrdinalEntries;
                Ok(None)
            }
            Err(PublishedValueError::Limit(limit)) => {
                *refusal = match limit {
                    "receipt original occurrence work" => BuildInfoRefusal::OriginalWork,
                    "receipt original occurrence bytes" => BuildInfoRefusal::OriginalBytes,
                    "receipt original occurrence slots" => BuildInfoRefusal::OriginalSlots,
                    "receipt original occurrence arenas" => BuildInfoRefusal::OriginalArenas,
                    _ => BuildInfoRefusal::OriginalBudget,
                };
                Ok(None)
            }
            Err(cause) => Err(descriptor_error(cause)),
        };
    }
    *refusal = BuildInfoRefusal::SyntheticOrdinal;
    let key = node.identity();
    let synthetic = &mut originals.build_info.synthetic;
    if let Some(index) = synthetic.get_index_of(&key) {
        return Ok(Some(SYNTHETIC_ORIGINAL_BIT | index as u32));
    }
    if synthetic.len() == MAX_SYNTHETIC {
        return Ok(None);
    }
    let index = synthetic.len();
    synthetic.insert(key, ());
    Ok(Some(SYNTHETIC_ORIGINAL_BIT | index as u32))
}

fn admit_compile_data(
    originals: &mut Originals,
    [build, root]: [&PublishedValueRef; 2],
    members: &mut Vec<File>,
    count: usize,
    kind: AnalysisValueType,
    definition_alias: Option<u32>,
    refusal: &mut BuildInfoRefusal,
) -> Result<Option<[u32; 2]>, GraphReceiptError> {
    *refusal = BuildInfoRefusal::CompileDataMembers;
    if count > MAX_MEMBERS {
        return Ok(None);
    }
    *refusal = BuildInfoRefusal::CompileDataType;
    if kind != if count == 0 { AnalysisValueType::Empty } else { AnalysisValueType::Artifact } {
        return Ok(None);
    }
    // A packed joint definition already admitted this exact provider in the
    // current ordinal transaction. Its child still needs its own identity.
    let provider = match definition_alias {
        Some(alias) => alias,
        None => admit!(original_ordinal_with_refusal(originals, build, refusal)?),
    };
    let identities = [provider, admit!(original_ordinal_with_refusal(originals, root, refusal)?)];
    *refusal = BuildInfoRefusal::CompileDataWork;
    if !originals.build_info.probe(count) {
        return Ok(None);
    }
    members
        .try_reserve_exact(count)
        .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
    if members.capacity() > count {
        return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
    }
    Ok(Some(identities))
}

fn read_file(
    originals: &mut Originals,
    node: &PublishedValueRef,
    role: ArtifactRole,
    optional: bool,
) -> Result<Option<File>, GraphReceiptError> {
    read_file_with_refusal(originals, node, role, optional, &mut BuildInfoRefusal::OriginalUnavailable)
}

fn read_file_with_refusal(
    originals: &mut Originals,
    node: &PublishedValueRef,
    role: ArtifactRole,
    optional: bool,
    refusal: &mut BuildInfoRefusal,
) -> Result<Option<File>, GraphReceiptError> {
    *refusal = if optional {
        BuildInfoRefusal::OptionalFile
    } else {
        BuildInfoRefusal::CompileDataFile
    };
    let artifact = admit!(file_view(node, role, optional)?);
    Ok(original_ordinal_with_refusal(originals, node, refusal)?.map(|occurrence| File {
        occurrence,
        artifact: artifact.cloned(),
    }))
}

fn optional_role(slot: usize) -> ArtifactRole {
    if BUILD_INFO_FIELDS[slot + 1] == "out_dir" {
        ArtifactRole::OutDir
    } else {
        ArtifactRole::File
    }
}

fn file_view(
    node: &PublishedValueRef,
    role: ArtifactRole,
    optional: bool,
) -> Result<Option<Option<&AnalysisArtifact>>, GraphReceiptError> {
    let value = match node.node() {
        PublishedNode::SourceArtifact(source) => {
            Some(node.arena().source_artifact(source).map_err(descriptor_error)?)
        }
        PublishedNode::Native(value) => Some(value.value()),
        _ => None,
    };
    let artifact = if optional && node.value_type() == AnalysisValueType::None {
        None
    } else {
        let Some(value) = value else { return Ok(None) };
        let Some(file) = artifact_view(value, role) else { return Ok(None) };
        Some(file)
    };
    Ok(Some(artifact))
}

fn artifact(value: &AnalysisValue, role: ArtifactRole) -> Option<AnalysisArtifact> {
    artifact_view(value, role).cloned()
}

fn artifact_view(value: &AnalysisValue, role: ArtifactRole) -> Option<&AnalysisArtifact> {
    if value.original_origin().is_some() {
        return None;
    }
    let AnalysisValueKind::Artifact(artifact) = value.kind() else {
        return None;
    };
    let supported = match (artifact, role) {
        (AnalysisArtifact::Source(_), ArtifactRole::File | ArtifactRole::CompileData) => true,
        (AnalysisArtifact::Derived { output, .. }, ArtifactRole::File) => {
            output.kind() == ActionOutputKind::File
        }
        (AnalysisArtifact::Derived { output, .. }, ArtifactRole::OutDir) => {
            output.kind() == ActionOutputKind::Directory
        }
        (AnalysisArtifact::Derived { output, .. }, ArtifactRole::CompileData) => {
            matches!(output.kind(), ActionOutputKind::File | ActionOutputKind::Directory)
        }
        _ => false,
    };
    supported.then_some(artifact)
}
