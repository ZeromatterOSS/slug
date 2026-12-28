//! Original-value publication: finite native descriptors and immutable imports.
use std::any::Any;
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::Arc;

use allocative::Allocative;
use dupe::Dupe;

use crate::AnalysisValueType;
use crate::CallableSourceAuthority;
use crate::analysis_value::PublicationEqState;
mod builder;
mod callable_witness;
#[doc(hidden)]
pub use callable_witness::write_configured_callable_definition;
mod capture_regions;
mod closed_original;
mod depset_backing;
mod edge_backing;
mod edge_pages;
mod equality;
mod ids;
mod leaf;
mod literal_rows;
mod native;
mod owner;
mod packed_rows;
pub(crate) mod projection;
mod region_import_census;
mod regions;
mod rows;
mod runfiles;
mod shared_input;
mod shared_slices;
#[doc(hidden)]
pub use builder::AuditedOwnerBackings;
pub use builder::BoundPublishedValueRegions;
pub use builder::EmittedPublishedValueRegions;
#[doc(hidden)]
pub use builder::PublicationByteContext;
pub use builder::PublicationByteRefusal;
pub use builder::PublicationClosureCensus;
pub use builder::PublicationEdgeContext;
pub use builder::PublicationEdgeRefusal;
pub use builder::PublicationImportVisitRefusal;
pub use builder::PublicationNativeChannel;
pub use builder::PublicationNativeRetentionCensus;
pub use builder::PublicationNativeRootFamily;
pub use builder::PublicationNativeStatistics;
pub use builder::PublicationOwnerCertificateVisitRefusal;
pub use builder::PublicationOwnerDomainCensus;
pub use builder::PublicationOwnerRetainedVisitRefusal;
pub use builder::PublicationRecord;
pub use builder::PublicationRegionalImportPhase;
pub use builder::PublicationRegionalWorkRefusal;
pub use builder::PublicationRetainedCertificateWorkRefusal;
pub use builder::PublicationRetainedFactRefusal;
pub use builder::PublicationRowKind;
pub use builder::PublicationScratch;
pub use builder::PublicationSharedCertificateVisitRefusal;
pub use builder::PublicationSourcePreparation;
pub use builder::PublishedSourceRecord;
pub use builder::PublishedValueArenaBuilder;
pub use builder::RegionRootSlots;
#[doc(hidden)]
pub use builder::region_body_accounting::PublishedProjectionStorage;
#[doc(hidden)]
pub use closed_original::closed_original_graph_witness;
#[doc(hidden)]
pub use closed_original::closed_original_graph_with_bzl_callables;
#[doc(hidden)]
pub use closed_original::AuthoredFileDepset;
#[doc(hidden)]
pub use closed_original::closed_original_graph_with_file_depsets;
#[doc(hidden)]
pub use closed_original::ClosedRecipeWorkspace;
#[doc(hidden)]
pub use closed_original::locator::OriginalLocator;
pub(crate) use closed_original::closed_original_graph_witness_at;
pub use closed_original::observe_closed_original_graph_witness;
pub use closed_original::observe_closed_original_graph_with_sealed_file_depsets;
pub use closed_original::observe_compact_closed_original_graph_with_sealed_file_depsets;
pub use closed_original::observe_compact_sealed_file_graph_with_bzl_callables;
pub use closed_original::observe_compact_sealed_file_graph_with_configured_callables;
pub use depset_backing::PublishedDepsetInput;
pub use depset_backing::PublishedDepsetInputs;
use depset_backing::PublishedDepsetRange;
use edge_backing::ArenaEdges;
#[doc(hidden)]
pub use edge_backing::PackedEdgeStorage;
pub use edge_backing::PublishedEdges;
#[doc(hidden)]
pub use equality::IndexedFrozenOrdinalTrial;
#[doc(hidden)]
pub use equality::InheritedFrozenAliases;
pub(crate) use equality::OriginalComparison;
#[doc(hidden)]
pub use equality::PreparedFrozenOrdinals;
#[doc(hidden)]
pub use equality::PreparedFrozenPrefixIndex;
#[doc(hidden)]
pub use equality::SealedOccurrenceOrdinal;
#[doc(hidden)]
pub use equality::SealedOccurrenceResolver;
pub use equality::BorrowedFrozenKeyLookup;
#[doc(hidden)]
pub use equality::SourceFrozenOrdinalFrame;
pub use ids::*;
pub use leaf::PublishedLeaf;
pub use leaf::PublishedScalar;
pub use owner::*;
pub use regions::PublishedValueRegions;
pub use regions::RegionRebaseReport;
pub use regions::file_cover::PublishedFileCoverIndex;
pub use rows::*;
pub use runfiles::*;
pub use shared_input::ImmutablePublicationInput;
pub use shared_input::SharedPublicationInput;
pub const NODE_LIMIT: usize = 65_536;
/// Maximum value of the sealed aggregate resident count.
const MAX_CERTIFIED_RESIDENT_NODES: usize = u32::MAX as usize;
/// Retained facts in one publication draft or owner body, before their closure.
pub const RETAINED_FACT_LIMIT: usize = 2 * NODE_LIMIT;
/// Full certified facts in an arena or owner closure, after exact backing reuse.
pub const RETAINED_CLOSURE_FACT_LIMIT: usize = 4 * RETAINED_FACT_LIMIT;
pub const EDGE_LIMIT: usize = 8 * NODE_LIMIT;
const RETAINED_CLOSURE_EDGE_LIMIT: usize = 2 * EDGE_LIMIT;
/// Fixed aggregate publication forecast policy, shared by construction,
/// retained owner/import/shared closure and post-seal projection admission.
/// Independent source/token, runtime and Engine limits are unchanged.
pub const BYTE_LIMIT: usize = 128 * 1024 * 1024;
pub const DEPTH_LIMIT: usize = 256;
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum PublishedValueError {
    Limit(&'static str),
    ByteBudget(Box<PublicationByteRefusal>),
    EdgeBudget(Box<PublicationEdgeRefusal>),
    StorageNodeBudget(Box<PublicationStorageNodeRefusal>),
    RetainedFactBudget(Box<PublicationRetainedFactRefusal>),
    ImportRetainedVisitBudget(Box<PublicationImportVisitRefusal>),
    OwnerCertificateVisitBudget(Box<PublicationOwnerCertificateVisitRefusal>),
    SharedCertificateVisitBudget(Box<PublicationSharedCertificateVisitRefusal>),
    RetainedCertificateWork(Box<PublicationRetainedCertificateWorkRefusal>),
    RegionalWork(Box<PublicationRegionalWorkRefusal>),
    OwnerRetainedVisitBudget(Box<PublicationOwnerRetainedVisitRefusal>),
    Invalid(&'static str),
    Unsupported(&'static str),
}
impl fmt::Display for PublishedValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ByteBudget(refusal) => {
                write!(f, "published value: bytes admission refused: {refusal:?}")
            }
            Self::EdgeBudget(refusal) => {
                write!(f, "published value: edges admission refused: {refusal:?}")
            }
            Self::StorageNodeBudget(refusal) => {
                write!(
                    f,
                    "published value: storage nodes admission refused: {refusal:?}"
                )
            }
            Self::RetainedFactBudget(refusal) => {
                write!(
                    f,
                    "published value: retained closure visits admission refused: {refusal:?}"
                )
            }
            Self::ImportRetainedVisitBudget(refusal) => {
                write!(
                    f,
                    "published value: import visits admission refused: {refusal}"
                )
            }
            Self::OwnerCertificateVisitBudget(refusal) => {
                write!(
                    f,
                    "published value: owner certificate visits admission refused: {refusal:?}"
                )
            }
            Self::SharedCertificateVisitBudget(refusal) => {
                write!(
                    f,
                    "published value: shared certificate visits admission refused: {refusal:?}"
                )
            }
            Self::RetainedCertificateWork(refusal) => {
                write!(
                    f,
                    "published value: retained certificate work admission refused at sealLocalCertification: {refusal:?}"
                )
            }
            Self::OwnerRetainedVisitBudget(refusal) => {
                write!(
                    f,
                    "published value: owner retained visits admission refused: {refusal:?}"
                )
            }
            Self::RegionalWork(refusal) => write!(f, "{refusal}"),
            _ => write!(f, "published value: {self:?}"),
        }
    }
}
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum PublicationStorageNodeContext {
    Storage,
    ImportBody {
        depth: usize,
        logical_nodes: usize,
        certified_resident_nodes: usize,
        reused_descriptors: usize,
    },
    RegionalSeed {
        logical_nodes: usize,
    },
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PublicationStorageNodeRefusal {
    context: PublicationStorageNodeContext,
    local_rows: usize,
    owner_nodes: usize,
    imported_logical_nodes: usize,
    imported_resident_nodes: usize,
    requested_nodes: usize,
    checked_joint_total: Option<usize>,
    limit_nodes: usize,
}

impl PublishedValueError {
    fn with_storage_node_context(mut self, context: PublicationStorageNodeContext) -> Self {
        if let Self::StorageNodeBudget(refusal) = &mut self
            && refusal.context == PublicationStorageNodeContext::Storage
        {
            refusal.context = context;
        }
        self
    }
}
impl std::error::Error for PublishedValueError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::RegionalWork(refusal) => Some(refusal.source()),
            _ => None,
        }
    }
}
/// Cursor position after a refused original-occurrence debit.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OriginalReplayProgress {
    pub next_row: usize,
    pub requested_row: usize,
    /// Only an append-only payload reports this count without scanning.
    pub materialized: Option<usize>,
    /// Static code for the exact charge that refused.
    pub codec: Option<&'static str>,
}

/// Paid phase-local replay of omitted frozen occurrences in one arena.
/// The cursor owns the arena that guards its values.
#[doc(hidden)]
pub trait PublishedOccurrencePrefix: Send + Sync {
    /// Bounded diagnostic for a refused prefix, when the owner can supply it.
    #[doc(hidden)]
    fn refused_replay_progress(&self, _value: &PublishedValueRef) -> Option<OriginalReplayProgress> {
        None
    }

    /// Return the omitted slot only if its exact carrier prefix already completed.
    fn resolved_omitted_occurrence(&self, _value: &PublishedValueRef) -> Option<NonZeroUsize> {
        None
    }

    /// Inspect a previously resolved Target without extending the replay.
    fn resolved_target_matches(
        &self,
        _value: &PublishedValueRef,
        _matches: &mut dyn FnMut(&crate::ConfiguredTargetValue) -> bool,
    ) -> bool {
        false
    }

    fn omitted_occurrence(
        &mut self,
        value: &PublishedValueRef,
        charge_work: &mut dyn FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<NonZeroUsize, PublishedValueError>;

    #[doc(hidden)]
    fn omitted_occurrence_with_codec(
        &mut self,
        value: &PublishedValueRef,
        charge_work: &mut dyn FnMut(usize, &'static str) -> Result<(), PublishedValueError>,
    ) -> Result<NonZeroUsize, PublishedValueError> {
        self.omitted_occurrence(value, &mut |work| charge_work(work, "prefix_replay"))
    }
}

pub trait PublishedOriginalBinding: Any + fmt::Debug + Send + Sync {
    fn as_any(&self) -> &dyn Any;
    fn root_count(&self) -> usize;
    /// Physical root references and records in their lookup layout.
    fn retained_root_records(&self) -> usize {
        self.root_count()
    }
    fn imported_arenas(&self) -> &[PublishedValueArena];

    /// An exact process-local occurrence, guarded by this binding.
    fn anchored_occurrence(&self, _slot: PublishedRootSlot) -> Option<NonZeroUsize> {
        None
    }

    /// Admit initialized cells and retained cursor bytes before allocation.
    #[doc(hidden)]
    fn occurrence_prefix(
        &self,
        _arena: &PublishedValueArena,
        _admit: &mut dyn FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<Box<dyn PublishedOccurrencePrefix>>, PublishedValueError> {
        Ok(None)
    }

    /// A closed-original witness may admit a different cursor within its
    /// local work and retained byte allowance.
    #[doc(hidden)]
    fn occurrence_prefix_for_closed_witness(
        &self,
        arena: &PublishedValueArena,
        _available: [usize; 2],
        admit: &mut dyn FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<Box<dyn PublishedOccurrencePrefix>>, PublishedValueError> {
        self.occurrence_prefix(arena, admit)
    }

    /// Peak temporary plus output bytes for one dense occurrence decode.
    /// A binding without a forecast may still provide anchored occurrences.
    #[doc(hidden)]
    fn occurrence_decode_peak_bytes(&self) -> Option<usize> {
        None
    }

    /// Decode omitted occurrences for one comparison. Bindings without a
    /// frozen runtime identity keep their arena-local occurrence namespace.
    fn decode_occurrences(
        &self,
        _arena: &PublishedValueArena,
        _charge_work: &mut dyn FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<Box<[Option<NonZeroUsize>]>>, PublishedValueError> {
        Ok(None)
    }
}
#[derive(Debug, Default, Clone, Copy, Allocative)]
pub struct PublicationShape {
    /// Logical arena rows and node charges from other retained bodies.
    pub nodes: usize,
    /// Sealed arenas count logical references. Drafts also count their edge backing span.
    pub edges: usize,
    pub bytes: usize,
    pub visits: usize,
    pub depth: usize,
}
#[derive(Debug, Allocative)]
enum ArenaRows {
    Dense(Box<[PublishedNode]>),
    Packed(Box<packed_rows::PackedRows>),
    Partitioned(Box<regions::RegionStorage>),
}

impl ArenaRows {
    fn len(&self) -> usize {
        match self {
            Self::Dense(rows) => rows.len(),
            Self::Packed(rows) => rows.len(),
            Self::Partitioned(rows) => rows.len(),
        }
    }

    fn resident_descriptors(&self) -> usize {
        match self {
            Self::Packed(rows) => rows.resident_descriptors(),
            _ => self.len(),
        }
    }

    fn get(&self, index: usize) -> Option<&PublishedNode> {
        match self {
            Self::Dense(rows) => rows.get(index),
            Self::Packed(rows) => rows.get(index),
            Self::Partitioned(rows) => rows.get(index),
        }
    }

    fn packed_source_alias(&self, index: usize) -> Option<PublishedNodeId> {
        match self {
            Self::Packed(rows) => rows.alias_target(index),
            _ => None,
        }
    }

    fn iter(&self) -> impl ExactSizeIterator<Item = &PublishedNode> {
        (0..self.len()).map(|index| &self[index])
    }

    #[cfg(test)]
    fn region_buffers(&self) -> Option<&[Box<[PublishedNode]>]> {
        match self {
            Self::Dense(_) | Self::Packed(_) => None,
            Self::Partitioned(rows) => Some(&rows.buffers),
        }
    }
}

impl std::ops::Index<usize> for ArenaRows {
    type Output = PublishedNode;

    fn index(&self, index: usize) -> &Self::Output {
        self.get(index).expect("published row index")
    }
}

/// File row kinds recorded while building one arena's local rows.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Allocative)]
pub enum ArenaFileRows {
    SourceArtifactsOnly,
    FileTargets,
    Other,
}

#[derive(Debug, Allocative)]
struct PublishedValueArenaStorage {
    rows: ArenaRows,
    file_rows: ArenaFileRows,
    admission_ordinal: u32,
    edges: ArenaEdges,
    depset_inputs: Vec<u64>,
    imports: Arc<[PublishedValueArena]>,
    owners: Arc<[FunctionEvaluationOwner]>,
    original_slots: builder::original_slots::OriginalSlots,
    feature_atoms: Vec<PublishedNodeId>,
    row_backings: builder::row_backing_accounting::RowBackings,
    sealed_row_index: Option<Arc<dyn builder::row_backing_accounting::SealedRowIndex>>,
    // One installed row guards each distinct local ordered name allocation.
    name_rows: Vec<PublishedNodeId>,
    sources: Arc<[CallableSourceAuthority]>,
    // Empty when all sources are paid locally. Otherwise parallel to sources.
    // Imported guards can contribute local source facts without body bytes.
    source_body_paid: Box<[bool]>,
    shape: PublicationShape,
    local_shape: PublicationShape,
    // Logical arena rows in the exact retained closure. Owner payloads pay
    // for their own native values independently.
    projection_rows: usize,
    // Count private descriptor bodies and guarded pages at each scope.
    resident_nodes: u32,
    local_resident_nodes: u32,
}

#[derive(Debug, Allocative)]
struct PublishedValueArenaData {
    storage: PublishedValueArenaStorage,
    #[allocative(skip)]
    originals: Arc<dyn PublishedOriginalBinding>,
}

impl std::ops::Deref for PublishedValueArenaData {
    type Target = PublishedValueArenaStorage;

    fn deref(&self) -> &Self::Target {
        &self.storage
    }
}

/// Validated descriptor storage awaiting the exact frozen root binding.
/// This storage cannot produce a value or serve as an import before binding.
pub struct PreparedPublishedValueArena {
    storage: PublishedValueArenaStorage,
    original_counts: (usize, usize),
    preparation_cost: (usize, usize),
    region_body_payments: Option<Box<builder::region_body_accounting::RegionBodyPayments>>,
    region_row_backing_index: Option<Arc<builder::row_backing_accounting::RegionRowBackingIndex>>,
}

impl PreparedPublishedValueArena {
    pub fn imported_arenas(&self) -> Arc<[PublishedValueArena]> {
        self.storage.imports.clone()
    }

    /// Plan independently retained regions and assign their local node IDs.
    /// Input groups identify consumers that must retain all their roots together.
    pub fn retention_regions(
        &self,
        root_groups: &[&[PublishedNodeId]],
        mut charge: impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<PublishedValueRegions, PublishedValueError> {
        let masks = self.storage.retention_masks(root_groups, &mut charge)?;
        PublishedValueRegions::assign(&masks, root_groups.len(), &mut charge)
    }

    pub fn bind(
        self,
        originals: Arc<dyn PublishedOriginalBinding>,
    ) -> Result<PublishedValueArena, PublishedValueError> {
        if self.original_counts != (originals.root_count(), originals.retained_root_records()) {
            return Err(PublishedValueError::Invalid("original imports"));
        }
        check_original_imports(&self.storage.imports, originals.imported_arenas())?;
        Ok(self.bind_checked(originals))
    }

    fn bind_checked(mut self, originals: Arc<dyn PublishedOriginalBinding>) -> PublishedValueArena {
        use std::sync::atomic::AtomicU32;
        use std::sync::atomic::Ordering::Relaxed;

        // Only an admitted arena can appear in a guard. Saturation leaves
        // that arena and all later arenas conservatively in range.
        static NEXT_ORDINAL: AtomicU32 = AtomicU32::new(1);
        self.storage.admission_ordinal = NEXT_ORDINAL
            .fetch_update(Relaxed, Relaxed, |next| next.checked_add(1))
            .unwrap_or(u32::MAX);
        PublishedValueArena(Arc::new(PublishedValueArenaData {
            originals,
            storage: self.storage,
        }))
    }
}

fn check_original_imports(
    expected: &[PublishedValueArena],
    actual: &[PublishedValueArena],
) -> Result<(), PublishedValueError> {
    if actual.len() != expected.len()
        || actual
            .iter()
            .zip(expected)
            .any(|(a, b)| !Arc::ptr_eq(&a.0, &b.0))
    {
        return Err(PublishedValueError::Invalid("original imports"));
    }
    Ok(())
}

#[derive(Debug, Clone, Dupe, Allocative)]
pub struct PublishedValueArena(Arc<PublishedValueArenaData>);
#[derive(Debug, Clone, Dupe, Allocative)]
pub struct PublishedValueRef {
    arena: PublishedValueArena,
    node: PublishedNodeId,
}
impl PublishedValueArena {
    pub fn identity(&self) -> PublishedArenaIdentity {
        PublishedArenaIdentity(self.clone())
    }
    pub fn value(&self, node: PublishedNodeId) -> Result<PublishedValueRef, PublishedValueError> {
        self.node(node)?;
        Ok(PublishedValueRef {
            arena: self.dupe(),
            node,
        })
    }
    /// Borrow the value descriptor. Packed source aliases share their
    /// anchor's descriptor and keep distinct node IDs and original slots.
    pub fn node(&self, node: PublishedNodeId) -> Result<&PublishedNode, PublishedValueError> {
        self.0
            .rows
            .get(node.index())
            .ok_or(PublishedValueError::Invalid("node"))
    }
    pub fn source_artifact<'a>(
        &'a self,
        record: &'a PublishedSourceArtifact,
    ) -> Result<&'a crate::AnalysisValue, PublishedValueError> {
        let storage = match &record.0 {
            SourceArtifactStorage::Local(id) => match self.node(*id)? {
                PublishedNode::SourceArtifact(anchor) => &anchor.0,
                _ => return Err(PublishedValueError::Invalid("source artifact anchor")),
            },
            storage => storage,
        };
        match storage {
            SourceArtifactStorage::Anchor { value, .. } => Ok(value),
            SourceArtifactStorage::Local(_) => {
                Err(PublishedValueError::Invalid("source artifact anchor"))
            }
        }
    }
    /// Rows of this arena in the producer's reservation order.
    pub fn local_nodes(&self) -> impl ExactSizeIterator<Item = (PublishedNodeId, &PublishedNode)> {
        self.0
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| (PublishedNodeId(index as u32), row))
    }
    /// Classify this arena's own sealed rows without walking them.
    #[doc(hidden)]
    pub fn file_rows(&self) -> ArenaFileRows {
        self.0.file_rows
    }
    pub fn edges(
        &self,
        range: PublishedEdgeRange,
    ) -> Result<PublishedEdges<'_>, PublishedValueError> {
        self.0
            .edges
            .resolve(range)
            .ok_or(PublishedValueError::Invalid("edge range"))
    }
    pub fn depset_inputs(
        &self,
        depset: &PublishedDepset,
    ) -> Result<PublishedDepsetInputs<'_>, PublishedValueError> {
        depset.successors.resolve(&self.0.depset_inputs)
    }
    pub fn resolve(&self, edge: PublishedEdge) -> Result<PublishedValueRef, PublishedValueError> {
        match edge {
            PublishedEdge::Local(id) => self.value(id),
            PublishedEdge::Imported { arena, node } => self
                .0
                .imports
                .get(arena.index())
                .ok_or(PublishedValueError::Invalid("import"))?
                .value(node),
        }
    }
    pub fn owners(&self) -> &[FunctionEvaluationOwner] {
        &self.0.owners
    }
    pub fn imports(&self) -> &[PublishedValueArena] {
        &self.0.imports
    }
    pub fn validate_root(&self, node: PublishedNodeId) -> Result<(), PublishedValueError> {
        if matches!(
            self.node(node)?,
            PublishedNode::Function(_)
                | PublishedNode::Intrinsic(_)
                | PublishedNode::ProviderConstructor(_)
                | PublishedNode::RawProviderConstructor { .. }
        ) {
            Ok(())
        } else {
            Err(PublishedValueError::Invalid("callable root"))
        }
    }
    pub fn sources(&self) -> &[CallableSourceAuthority] {
        &self.0.sources
    }
    pub fn originals(&self) -> &dyn PublishedOriginalBinding {
        &*self.0.originals
    }
    pub fn original_slot(&self, node: PublishedNodeId) -> Option<PublishedRootSlot> {
        self.0.original_slots.get(node, self.0.rows.len())
    }
    pub fn shape(&self) -> PublicationShape {
        self.0.shape
    }
}
impl PublishedValueRef {
    pub fn identity(&self) -> PublishedValueIdentity {
        PublishedValueIdentity(self.clone())
    }
    pub fn project_provider(
        &self,
        fields: impl IntoIterator<Item = (impl Into<compact_str::CompactString>, crate::AnalysisValue)>,
    ) -> Result<crate::ProviderOccurrence, PublishedValueError> {
        let PublishedNode::Provider(row) = self.node() else {
            return Err(PublishedValueError::Invalid("provider projection root"));
        };
        let mut p = crate::ProviderOccurrence::new(row.identity.as_ref().clone(), fields)
            .with_schema_classification(row.has_schema);
        if let Some(hidden) = &row.files_to_run {
            p = p.with_files_to_run(Arc::new(hidden.value().clone()));
        }
        crate::ProviderOccurrence::with_original_origin(p, self.clone())
    }
    /// Check an ordered depset view against this guarded descriptor. The
    /// caller establishes its original carrier and meters temporary storage.
    #[doc(hidden)]
    pub fn validate_depset_projection(
        &self,
        projected: &crate::AnalysisDepset,
        reserve: impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        projection::validate_depset_budgeted(projected, self, 0, reserve)
    }

    /// Check the same projection while charging visits and the live scratch
    /// forecast before each operation, including canonical depset rewraps.
    #[doc(hidden)]
    pub fn validate_depset_projection_metered(
        &self,
        projected: &crate::AnalysisDepset,
        charge: impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        projection::validate_depset_metered(projected, self, 0, charge)
    }

    pub fn same_original(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
    pub fn arena(&self) -> &PublishedValueArena {
        &self.arena
    }
    pub fn node_id(&self) -> PublishedNodeId {
        self.node
    }
    pub fn node(&self) -> &PublishedNode {
        &self.arena.0.rows[self.node.index()]
    }
    pub fn original_slot(&self) -> Option<PublishedRootSlot> {
        self.arena.original_slot(self.node)
    }
    /// Visit the descriptor rows needed to retain this value. These include
    /// callable metadata and private backing anchors as well as value children.
    pub fn visit_storage_edges(
        &self,
        visit: impl FnMut(PublishedEdge) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        self.arena.0.visit_storage_edges(self.node, visit)
    }
    pub fn value_type(&self) -> AnalysisValueType {
        projection::value_type(self.node())
    }
    pub fn publication_eq(&self, other: &Self) -> bool {
        self.publication_eq_with(other, &mut PublicationEqState::default())
    }
    pub(crate) fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        equality::equal(self, other, state)
    }
    pub(crate) fn key(&self) -> (usize, u32) {
        (Arc::as_ptr(&self.arena.0) as usize, self.node.0)
    }
}

/// Owning key for phase-local projection memos. Address identity never enters
/// semantic Eq/hash; retaining the arena prevents address reuse while keyed.
#[derive(Debug, Clone, Dupe, Allocative)]
pub struct PublishedValueIdentity(PublishedValueRef);
impl PublishedValueIdentity {
    /// Borrow the exact descriptor already held by this owning key.
    #[doc(hidden)]
    pub fn value(&self) -> &PublishedValueRef {
        &self.0
    }
}
impl PartialEq for PublishedValueIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_original(&other.0)
    }
}
impl Eq for PublishedValueIdentity {}
impl std::hash::Hash for PublishedValueIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.0.key(), state)
    }
}

#[cfg(test)]
mod tests;

/// Owning arena identity for phase-local quota/memo deduplication only.
#[derive(Debug, Clone, Dupe, Allocative)]
pub struct PublishedArenaIdentity(PublishedValueArena);
impl PartialEq for PublishedArenaIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0.0, &other.0.0)
    }
}
impl Eq for PublishedArenaIdentity {}
impl std::hash::Hash for PublishedArenaIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&(Arc::as_ptr(&self.0.0) as usize), state)
    }
}
