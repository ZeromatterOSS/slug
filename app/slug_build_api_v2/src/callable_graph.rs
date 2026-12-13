//! Bounded native semantic graph for actual callable publication.
use std::fmt;
use std::sync::Arc;

use allocative::Allocative;
use compact_str::CompactString;
use dupe::Dupe;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;

use crate::AnalysisValue;
use crate::AnalysisValueKind;
use crate::ProviderIdentity;

mod source_audit;
mod source_origin;
pub(crate) use source_audit::MappingVolumes;
pub use source_origin::BuiltinSourceOrigin;
pub use source_origin::ModuleSourceOrigin;
pub use source_origin::RegistryArchiveSourceOrigin;

pub const CALLABLE_GRAPH_NODE_LIMIT: usize = 65_536;
pub const CALLABLE_GRAPH_EDGE_LIMIT: usize = 524_288;
pub const CALLABLE_GRAPH_BYTE_LIMIT: usize = 64 * 1024 * 1024;
pub const CALLABLE_GRAPH_DEPTH_LIMIT: usize = 256;

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum CallableGraphError {
    Limit(&'static str),
    InvalidNode(usize),
    InvalidEdges,
    UninitializedNode(usize),
    AlreadyInitializedNode(usize),
    InvalidMetadata(&'static str),
    UnsupportedNative(&'static str),
    NotCallableRoot,
}
impl fmt::Display for CallableGraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "callable graph: {self:?}")
    }
}
impl std::error::Error for CallableGraphError {}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct CallableModuleIdentity {
    pub label: CanonicalLabel,
    pub source: ModuleSourceOrigin,
    pub repository_mapping: Arc<[(ApparentRepoName, CanonicalRepoName)]>,
}
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct CallableModuleSource {
    pub identity: CallableModuleIdentity,
    pub source_digest: [u8; 32],
}
impl CallableModuleSource {
    pub fn new(identity: CallableModuleIdentity, source_digest: [u8; 32]) -> Self {
        Self {
            identity,
            source_digest,
        }
    }
}
/// An effective global is a separate dependency from a source `load()`.
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct CallableEnvironmentBinding {
    pub global: CompactString,
    pub export: CompactString,
    pub module: CallableModuleIdentity,
}
#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub struct CallableSourceAuthorityData {
    pub root: CallableModuleIdentity,
    pub direct_children: Arc<[CallableModuleIdentity]>,
    pub environment_bindings: Arc<[CallableEnvironmentBinding]>,
    pub reachable: Arc<[CallableModuleSource]>,
    pub fingerprint: [u8; 32],
}

/// Borrow the immutable source tables while the publisher admits their output.
pub struct CallableSourceAuthorityInputs<'a> {
    pub root: &'a CallableModuleIdentity,
    pub direct_children: &'a Arc<[CallableModuleIdentity]>,
    pub environment_bindings: Option<&'a Arc<[CallableEnvironmentBinding]>>,
    pub reachable: &'a Arc<[CallableModuleSource]>,
    pub fingerprint: &'a [u8; 32],
}

impl<'a> From<&'a CallableSourceAuthorityData> for CallableSourceAuthorityInputs<'a> {
    fn from(data: &'a CallableSourceAuthorityData) -> Self {
        Self {
            root: &data.root,
            direct_children: &data.direct_children,
            environment_bindings: Some(&data.environment_bindings),
            reachable: &data.reachable,
            fingerprint: &data.fingerprint,
        }
    }
}

impl CallableSourceAuthorityInputs<'_> {
    pub(crate) fn identity_count(&self) -> usize {
        1usize
            .saturating_add(self.direct_children.len())
            .saturating_add(self.bindings().len())
            .saturating_add(self.reachable.len())
    }

    fn bindings(&self) -> &[CallableEnvironmentBinding] {
        self.environment_bindings.map_or(&[], Arc::as_ref)
    }
}
#[derive(Debug, Allocative)]
struct CallableSourceAuthorityStorage {
    data: CallableSourceAuthorityData,
    // Only complete successful constructors create these private certificates.
    fact_count: usize,
    byte_cost: usize,
    mapping_backings: MappingBackings,
}

#[derive(Debug, Allocative)]
struct MappingBackings {
    // The authority owns every guard. Each ordinal points at the first module
    // holding one exact mapping allocation in declaration order.
    first_slots: Vec<u16>,
    repeated_rows: u32,
}

impl MappingBackings {
    fn new(identity_count: usize) -> Self {
        const { assert!(CALLABLE_GRAPH_NODE_LIMIT <= u16::MAX as usize + 1) };
        Self {
            first_slots: Vec::with_capacity(identity_count),
            repeated_rows: 0,
        }
    }

    fn record(&mut self, slot: usize, rows: usize, repeated: bool) {
        // Every slot and mapping row is included in the checked fact count.
        if repeated {
            self.repeated_rows += rows as u32;
        } else {
            self.first_slots.push(slot as u16);
        }
    }
}
#[derive(Debug, Clone, Dupe, Allocative)]
pub struct CallableSourceAuthority(Arc<CallableSourceAuthorityStorage>);
impl PartialEq for CallableSourceAuthority {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.data() == other.data()
    }
}
impl Eq for CallableSourceAuthority {}
// Own the exact validated input until the caller has checked its paid forecast.
// No independently mutable Data or detached byte certificate can escape.
pub(crate) struct PreparedCallableSourceAuthority<T = CallableSourceAuthorityData> {
    data: T,
    fact_count: usize,
    bytes: usize,
    mapping_backings: MappingBackings,
}
impl<T> PreparedCallableSourceAuthority<T> {
    pub(crate) fn byte_cost(&self) -> usize {
        self.bytes
    }
}
impl PreparedCallableSourceAuthority<CallableSourceAuthorityInputs<'_>> {
    pub(crate) fn materialize(self) -> PreparedCallableSourceAuthority {
        PreparedCallableSourceAuthority {
            data: CallableSourceAuthorityData {
                root: self.data.root.clone(),
                direct_children: self.data.direct_children.clone(),
                environment_bindings: self.data.environment_bindings.cloned().unwrap_or_default(),
                reachable: self.data.reachable.clone(),
                fingerprint: *self.data.fingerprint,
            },
            fact_count: self.fact_count,
            bytes: self.bytes,
            mapping_backings: self.mapping_backings,
        }
    }
}
impl PreparedCallableSourceAuthority {
    pub(crate) fn finish(self) -> CallableSourceAuthority {
        CallableSourceAuthority(Arc::new(CallableSourceAuthorityStorage {
            data: self.data,
            fact_count: self.fact_count,
            byte_cost: self.bytes,
            mapping_backings: self.mapping_backings,
        }))
    }
}
impl CallableSourceAuthority {
    pub fn new(data: CallableSourceAuthorityData) -> Result<Self, CallableGraphError> {
        Self::prepare(data).map(PreparedCallableSourceAuthority::finish)
    }
    pub(crate) fn prepare(
        data: CallableSourceAuthorityData,
    ) -> Result<PreparedCallableSourceAuthority, CallableGraphError> {
        if data.reachable.len() > CALLABLE_GRAPH_NODE_LIMIT
            || data.direct_children.len() > CALLABLE_GRAPH_NODE_LIMIT
            || data.environment_bindings.len() > CALLABLE_GRAPH_NODE_LIMIT
        {
            return Err(CallableGraphError::Limit("source facts"));
        }
        let fact_count = Self::data_fact_count(&data);
        if fact_count > CALLABLE_GRAPH_NODE_LIMIT {
            return Err(CallableGraphError::Limit("source facts"));
        }
        let bytes = Self::data_byte_cost(&data);
        if bytes > CALLABLE_GRAPH_BYTE_LIMIT {
            return Err(CallableGraphError::Limit("source bytes"));
        }
        let mut mapping_backings = MappingBackings::new(Self::identity_count(&data));
        let mut seen = fxhash::FxHashSet::default();
        for (slot, module) in source_audit::identities(&data).enumerate() {
            let mapping = &module.repository_mapping;
            let key = Arc::as_ptr(mapping).cast::<()>() as usize;
            mapping_backings.record(slot, mapping.len(), !seen.insert(key));
        }
        Ok(PreparedCallableSourceAuthority {
            data,
            fact_count,
            bytes,
            mapping_backings,
        })
    }
    pub(crate) fn publication_audit_scratch_bytes(
        identity_bound: usize,
    ) -> Result<usize, crate::published_value::PublishedValueError> {
        source_audit::scratch_bytes(identity_bound)
    }
    pub(crate) fn prepare_for_publication(
        data: CallableSourceAuthorityData,
        identity_bound: usize,
        charge_visit: impl FnMut() -> Result<(), crate::published_value::PublishedValueError>,
    ) -> Result<PreparedCallableSourceAuthority, crate::published_value::PublishedValueError> {
        source_audit::prepare(data, identity_bound, charge_visit)
    }
    pub(crate) fn prepare_borrowed_for_publication<'a>(
        data: CallableSourceAuthorityInputs<'a>,
        identity_bound: usize,
        volumes: &mut MappingVolumes,
        charge_visit: impl FnMut() -> Result<(), crate::published_value::PublishedValueError>,
    ) -> Result<
        PreparedCallableSourceAuthority<CallableSourceAuthorityInputs<'a>>,
        crate::published_value::PublishedValueError,
    > {
        source_audit::prepare_borrowed(data, identity_bound, volumes, charge_visit)
    }
    pub(crate) fn shares_storage_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn storage_identity(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
    /// Fixed allocation bytes beyond the public inline data: the private
    /// certificate, layout padding and Arc counters. Dynamic arrays/payloads
    /// remain the caller's separate complete pre-copy forecast.
    pub fn storage_overhead_bytes() -> usize {
        let (layout, _) = std::alloc::Layout::new::<[usize; 2]>()
            .extend(std::alloc::Layout::new::<CallableSourceAuthorityStorage>())
            .expect("fixed source authority allocation layout");
        layout.pad_to_align().size() - std::mem::size_of::<CallableSourceAuthorityData>()
    }
    pub fn data(&self) -> &CallableSourceAuthorityData {
        &self.0.data
    }
    pub(crate) fn fact_count(&self) -> usize {
        self.0.fact_count
    }
    pub(crate) fn mapping_backings(
        &self,
    ) -> impl Iterator<Item = &Arc<[(ApparentRepoName, CanonicalRepoName)]>> {
        let data = self.data();
        self.0.mapping_backings.first_slots.iter().map(|slot| {
            let slot = usize::from(*slot);
            if slot == 0 {
                return &data.root.repository_mapping;
            }
            let slot = slot - 1;
            if let Some(child) = data.direct_children.get(slot) {
                return &child.repository_mapping;
            }
            let slot = slot - data.direct_children.len();
            if let Some(binding) = data.environment_bindings.get(slot) {
                return &binding.module.repository_mapping;
            }
            &data.reachable[slot - data.environment_bindings.len()]
                .identity
                .repository_mapping
        })
    }
    pub(crate) fn repeated_mapping_rows(&self) -> u32 {
        self.0.mapping_backings.repeated_rows
    }
    #[doc(hidden)]
    pub fn mapping_backing_index_bytes(identity_count: usize) -> usize {
        // Storage for the complete reserved index, including unused capacity.
        identity_count.saturating_mul(std::mem::size_of::<u16>())
    }
    fn identity_count(data: &CallableSourceAuthorityData) -> usize {
        1 + data.direct_children.len() + data.environment_bindings.len() + data.reachable.len()
    }
    fn data_fact_count(data: &CallableSourceAuthorityData) -> usize {
        std::iter::once(&data.root)
            .chain(data.direct_children.iter())
            .chain(
                data.environment_bindings
                    .iter()
                    .map(|binding| &binding.module),
            )
            .chain(data.reachable.iter().map(|s| &s.identity))
            .fold(data.environment_bindings.len().saturating_mul(2), |n, m| {
                n.saturating_add(1)
                    .saturating_add(m.repository_mapping.len())
            })
    }
    pub(crate) fn byte_cost(&self) -> usize {
        self.0.byte_cost
    }
    fn module_prefix_bytes(m: &CallableModuleIdentity) -> usize {
        std::mem::size_of::<CallableModuleIdentity>()
            .saturating_add(m.label.retained_text_bytes())
            .saturating_add(m.source.retained_text_bytes().unwrap_or(usize::MAX))
    }
    /// Complete per-entry storage bound used by borrowed source forecasts.
    #[doc(hidden)]
    pub fn mapping_entry_storage_bytes(a: &ApparentRepoName, c: &CanonicalRepoName) -> usize {
        std::mem::size_of::<(ApparentRepoName, CanonicalRepoName)>()
            .saturating_add(a.retained_capacity_bytes())
            .saturating_add(c.retained_capacity_bytes())
    }
    fn data_byte_cost(data: &CallableSourceAuthorityData) -> usize {
        fn module(m: &CallableModuleIdentity) -> usize {
            m.repository_mapping.iter().fold(
                CallableSourceAuthority::module_prefix_bytes(m)
                    .saturating_add(2 * std::mem::size_of::<usize>()),
                |n, (a, c)| {
                    n.saturating_add(CallableSourceAuthority::mapping_entry_storage_bytes(a, c))
                },
            )
        }
        let n = data
            .direct_children
            .iter()
            .fold(module(&data.root), |n, m| n.saturating_add(module(m)));
        let n = data.environment_bindings.iter().fold(n, |n, binding| {
            n.saturating_add(module(&binding.module))
                .saturating_add(
                    std::mem::size_of::<CallableEnvironmentBinding>()
                        - std::mem::size_of::<CallableModuleIdentity>(),
                )
                .saturating_add(binding.global.capacity())
                .saturating_add(binding.export.capacity())
        });
        data.reachable
            .iter()
            .fold(n, |n, s| {
                n.saturating_add(module(&s.identity)).saturating_add(
                    std::mem::size_of::<CallableModuleSource>()
                        - std::mem::size_of::<CallableModuleIdentity>(),
                )
            })
            // The root's inline identity was counted above. Admit every other
            // envelope field/padding, Arc counters, and all three array Arc headers
            // before constructing or retaining this complete immutable owner.
            .saturating_add(
                std::mem::size_of::<CallableSourceAuthorityData>()
                    - std::mem::size_of::<CallableModuleIdentity>(),
            )
            .saturating_add(Self::storage_overhead_bytes())
            .saturating_add(6 * std::mem::size_of::<usize>())
            .saturating_add(Self::mapping_backing_index_bytes(Self::identity_count(
                data,
            )))
    }
}
#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub struct CallableDefinitionSpan {
    pub start: u32,
    pub end: u32,
}
#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub enum CallableParameterMode {
    PositionalOnly,
    PositionalOrNamed,
    NamedOnly,
    Args,
    Kwargs,
}
#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub enum CallableGlobalAccess {
    Read,
    Write,
    ReadWrite,
}
/// A host-certified canonical native API identity, never a callable name/repr
/// classifier. The Engine/host must validate the complete actual wrapper before
/// constructing this identity; evaluated parameter defaults remain graph edges.
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct NativeCallableApiId {
    canonical: CompactString,
    version: u32,
}
impl NativeCallableApiId {
    pub fn new(canonical: &str, version: u32) -> Result<Self, CallableGraphError> {
        if version == 0
            || canonical.is_empty()
            || canonical.split('.').any(|part| {
                part.is_empty() || !part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            })
        {
            return Err(CallableGraphError::InvalidMetadata("native API identity"));
        }
        if canonical.len() > CALLABLE_GRAPH_BYTE_LIMIT {
            return Err(CallableGraphError::Limit("native API bytes"));
        }
        Ok(Self {
            canonical: canonical.into(),
            version,
        })
    }
    pub fn canonical(&self) -> &str {
        &self.canonical
    }
    pub fn version(&self) -> u32 {
        self.version
    }
}
// Callable descriptors are views of the ONE publication arena, never a
// separate executable/native graph owner.
pub use crate::published_value::PublishedCode as CallableCode;
pub use crate::published_value::PublishedEdgeRange as CallableEdgeRange;
pub use crate::published_value::PublishedFunction as CallableFunction;
pub use crate::published_value::PublishedGlobal as CallableGlobal;
pub use crate::published_value::PublishedIntrinsic as CallableIntrinsic;
pub use crate::published_value::PublishedNode as CallableNode;
pub use crate::published_value::PublishedNodeId as CallableNodeId;
pub use crate::published_value::PublishedParameter as CallableParameter;
pub use crate::published_value::PublishedParameterRequirement as CallableParameterRequirement;
pub use crate::published_value::PublishedValueArena as CallableGraph;
pub use crate::published_value::PublishedValueArenaBuilder as CallableGraphBuilder;

#[cfg(test)]
#[path = "callable_graph/source_certificate_tests.rs"]
mod source_certificate_tests;
