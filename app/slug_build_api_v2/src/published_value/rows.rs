use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::LazyLock;

use allocative::Allocative;
use compact_str::CompactString;

use super::*;
use crate::AnalysisDepsetOccurrence;
use crate::AnalysisTargetIdentity;
use crate::AnalysisValue;
use crate::AnalysisValueType;
use crate::DepsetOrder;
use crate::FilesToRunProvider;
use crate::ProviderId;
use crate::ProviderIdentity;
use crate::callable_graph::CallableDefinitionSpan;
use crate::callable_graph::CallableGlobalAccess;
use crate::callable_graph::CallableParameterMode;
use crate::callable_graph::CallableSourceAuthority;
use crate::callable_graph::NativeCallableApiId;
#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub enum PublishedParameterRequirement {
    Required,
    Optional,
    Defaulted(PublishedEdge),
    Variadic,
}
#[derive(Debug, Clone, Allocative)]
pub struct PublishedParameter {
    pub name: CompactString,
    pub mode: CallableParameterMode,
    pub requirement: PublishedParameterRequirement,
    pub annotation: Option<PublishedEdge>,
}
#[derive(Debug, Clone, Allocative)]
pub struct PublishedGlobal {
    pub name: CompactString,
    pub access: CallableGlobalAccess,
    pub value: Option<PublishedEdge>,
}
#[derive(Debug, Clone, Allocative)]
pub struct PublishedCode {
    pub source: CallableSourceAuthority,
    pub name: CompactString,
    pub definition: CallableDefinitionSpan,
    pub dependencies: PublishedEdgeRange,
    pub globals: Arc<[PublishedGlobal]>,
}
#[derive(Debug, Clone, Allocative)]
pub struct PublishedFunction {
    pub symbol: PublishedFunctionSymbol,
    pub code: PublishedCode,
    pub parameters: Arc<[PublishedParameter]>,
    pub return_annotation: Option<PublishedEdge>,
    pub capture_names: Arc<[CompactString]>,
    pub captures: PublishedEdgeRange,
}
#[derive(Debug, Clone, Allocative)]
pub struct PublishedIntrinsic {
    pub api: NativeCallableApiId,
    pub parameters: Arc<[PublishedParameter]>,
    pub return_annotation: Option<PublishedEdge>,
    pub receiver: Option<PublishedEdge>,
}

/// Known builtin providers encode their complete identity in the row.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub enum PublishedBuiltinProviderId {
    DefaultInfo,
    PlatformInfo,
    FilesToRunProvider,
    InstrumentedFilesInfo,
    ToolchainInfo,
    OutputGroupInfo,
}

impl PublishedBuiltinProviderId {
    pub fn identity(self) -> &'static ProviderIdentity {
        static DEFAULT: ProviderIdentity =
            ProviderIdentity::Builtin(CompactString::const_new("DefaultInfo"));
        static PLATFORM: ProviderIdentity =
            ProviderIdentity::Builtin(CompactString::const_new("PlatformInfo"));
        static FILES_TO_RUN: ProviderIdentity =
            ProviderIdentity::Builtin(CompactString::const_new("FilesToRunProvider"));
        static INSTRUMENTED: ProviderIdentity =
            ProviderIdentity::Builtin(CompactString::const_new("InstrumentedFilesInfo"));
        static TOOLCHAIN: ProviderIdentity =
            ProviderIdentity::Builtin(CompactString::const_new("ToolchainInfo"));
        static OUTPUT_GROUP: ProviderIdentity =
            ProviderIdentity::Builtin(CompactString::const_new("OutputGroupInfo"));
        match self {
            Self::DefaultInfo => &DEFAULT,
            Self::PlatformInfo => &PLATFORM,
            Self::FilesToRunProvider => &FILES_TO_RUN,
            Self::InstrumentedFilesInfo => &INSTRUMENTED,
            Self::ToolchainInfo => &TOOLCHAIN,
            Self::OutputGroupInfo => &OUTPUT_GROUP,
        }
    }

    /// Publication order for known complete field layouts.
    pub fn fixed_names(self) -> Option<&'static Arc<[CompactString]>> {
        fn names<const N: usize>(fields: [&'static str; N]) -> Arc<[CompactString]> {
            Arc::from(fields.map(CompactString::const_new))
        }
        static DEFAULT: LazyLock<Arc<[CompactString]>> =
            LazyLock::new(|| names(["data_runfiles", "default_runfiles", "files", "files_to_run"]));
        static PLATFORM: LazyLock<Arc<[CompactString]>> =
            LazyLock::new(|| names(["constraints", "exec_properties", "label"]));
        static FILES_TO_RUN: LazyLock<Arc<[CompactString]>> =
            LazyLock::new(|| names(["executable", "repo_mapping_manifest", "runfiles_manifest"]));
        static INSTRUMENTED: LazyLock<Arc<[CompactString]>> =
            LazyLock::new(|| names(["instrumented_files", "metadata_files"]));
        match self {
            Self::DefaultInfo => Some(&DEFAULT),
            Self::PlatformInfo => Some(&PLATFORM),
            Self::FilesToRunProvider => Some(&FILES_TO_RUN),
            Self::InstrumentedFilesInfo => Some(&INSTRUMENTED),
            Self::ToolchainInfo | Self::OutputGroupInfo => None,
        }
    }
}

#[derive(Debug, Clone, Allocative)]
pub enum PublishedProviderIdentity {
    Builtin(PublishedBuiltinProviderId),
    Dynamic(ProviderIdentity),
}

impl PublishedProviderIdentity {
    pub fn fixed_names(&self) -> Option<&'static Arc<[CompactString]>> {
        match self {
            Self::Builtin(id) => id.fixed_names(),
            Self::Dynamic(_) => None,
        }
    }

    pub(super) fn body_facts(&self) -> usize {
        usize::from(matches!(self, Self::Dynamic(_)))
    }
}

impl AsRef<ProviderIdentity> for PublishedProviderIdentity {
    fn as_ref(&self) -> &ProviderIdentity {
        match self {
            Self::Builtin(id) => id.identity(),
            Self::Dynamic(identity) => identity,
        }
    }
}

impl PartialEq for PublishedProviderIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.as_ref() == other.as_ref()
    }
}

impl Eq for PublishedProviderIdentity {}

impl From<ProviderIdentity> for PublishedProviderIdentity {
    fn from(identity: ProviderIdentity) -> Self {
        Self::Dynamic(identity)
    }
}

#[derive(Debug, Clone, Allocative)]
pub struct PublishedProviderNames {
    pub(super) backing: Arc<[CompactString]>,
    selection: Option<std::num::NonZeroU64>,
}

impl From<Arc<[CompactString]>> for PublishedProviderNames {
    fn from(backing: Arc<[CompactString]>) -> Self {
        Self {
            backing,
            selection: None,
        }
    }
}

impl<const N: usize> From<[CompactString; N]> for PublishedProviderNames {
    fn from(names: [CompactString; N]) -> Self {
        Arc::<[CompactString]>::from(names).into()
    }
}

impl PublishedProviderNames {
    /// Preserve the backing of a sorted, declared schema for its present fields.
    pub fn from_schema(
        backing: Arc<[CompactString]>,
        selection: std::num::NonZeroU64,
    ) -> Option<Self> {
        let width = u64::BITS - selection.get().leading_zeros();
        if backing.len() > u64::BITS as usize || width as usize > backing.len() {
            return None;
        }
        Some(Self {
            backing,
            selection: Some(selection),
        })
    }

    pub fn len(&self) -> usize {
        self.selection
            .map_or(self.backing.len(), |bits| bits.get().count_ones() as usize)
    }

    pub fn is_empty(&self) -> bool {
        self.backing.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &CompactString> {
        let mut bits = self.selection.map(std::num::NonZeroU64::get);
        let mut names = self.backing.iter();
        std::iter::from_fn(move || match &mut bits {
            None => names.next(),
            Some(0) => None,
            Some(bits) => {
                let index = bits.trailing_zeros() as usize;
                *bits &= *bits - 1;
                Some(&self.backing[index])
            }
        })
    }

    pub fn field_index(&self, name: &str) -> Option<usize> {
        let index = self
            .backing
            .binary_search_by(|field| field.as_str().cmp(name))
            .ok()?;
        let Some(bits) = self.selection else {
            return Some(index);
        };
        let field = 1 << index;
        (bits.get() & field != 0).then(|| (bits.get() & (field - 1)).count_ones() as usize)
    }

    /// Compare exact complete ordered names storage without scanning its text.
    #[doc(hidden)]
    pub fn shares_ordered_storage(&self, names: &Arc<[CompactString]>) -> bool {
        self.selection.is_none() && Arc::ptr_eq(&self.backing, names)
    }

    pub fn backing_len(&self) -> usize {
        self.backing.len()
    }

    pub(super) fn has_selection(&self) -> bool {
        self.selection.is_some()
    }
}

impl PartialEq for PublishedProviderNames {
    fn eq(&self, other: &Self) -> bool {
        (self.selection == other.selection && Arc::ptr_eq(&self.backing, &other.backing))
            || (self.len() == other.len() && self.iter().eq(other.iter()))
    }
}

#[derive(Debug, Clone, Allocative)]
pub struct PublishedProvider {
    pub identity: PublishedProviderIdentity,
    pub has_schema: bool,
    pub names: PublishedProviderNames,
    pub values: PublishedEdgeRange,
    pub files_to_run: Option<PurePublishedFilesToRun>,
}

impl PublishedProvider {
    /// Prove the numeric field slots share the original user declaration,
    /// schema storage and exact present-field subset.
    #[doc(hidden)]
    pub fn shares_user_schema_storage(
        &self,
        identity: &ProviderId,
        schema: &Arc<[CompactString]>,
        selection: Option<std::num::NonZeroU64>,
    ) -> bool {
        self.names.selection == selection
            && Arc::ptr_eq(&self.names.backing, schema)
            && self
                .identity
                .as_ref()
                .user_id()
                .is_some_and(|id| id.storage_identity() == identity.storage_identity())
    }

    pub(super) fn has_fixed_names(&self) -> bool {
        self.identity.fixed_names().is_some_and(|names| {
            !self.names.has_selection() && Arc::ptr_eq(names, &self.names.backing)
        })
    }

    pub(super) fn name_body_facts(&self) -> usize {
        if self.has_fixed_names() {
            0
        } else {
            self.names.backing_len() + usize::from(self.names.has_selection())
        }
    }
}
#[derive(Debug, Clone, Allocative)]
pub enum PublishedProviderSchema {
    Schemaless,
    List(Arc<[CompactString]>),
    Documented(Arc<[CompactString]>),
    Initialized(Arc<[CompactString]>),
}
#[derive(Debug, Clone, Allocative)]
pub struct PublishedProviderConstructor {
    pub id: ProviderId,
    pub schema: PublishedProviderSchema,
    pub init: Option<PublishedEdge>,
}
#[derive(Debug, Clone, Allocative)]
pub struct PublishedDepset {
    pub order: DepsetOrder,
    pub element_type: AnalysisValueType,
    pub depth: usize,
    pub occurrence: AnalysisDepsetOccurrence,
    pub(super) successors: PublishedDepsetRange,
}
#[derive(Debug, Clone, Allocative)]
pub enum PublishedVariableSeed {
    Value(PublishedEdge),
    Sequence(PublishedEdgeRange),
    Missing,
    Error(CompactString),
}
#[derive(Debug, Clone, Allocative)]
pub struct PublishedCcVariables {
    pub occurrence: crate::cc_variables::CcVariablesOccurrence,
    pub kind: crate::cc_variables::CcVariablesKind,
    pub parent: Option<PublishedEdge>,
    pub locals: Arc<[(CompactString, PublishedEdge)]>,
    pub seed: Arc<[(CompactString, PublishedVariableSeed)]>,
}
/// Complete successful strict-audit facts, independent of producer history.
/// Depth is relative ordinary containment, never typed depset DAG height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Allocative)]
pub(super) struct NativeCertificate {
    visits: u32,
    ordinary_depth: u32,
    // Feature roots use this for model facts. HeaderInfo roots use it for
    // owned model and dependency-slot bytes.
    model: u32,
    // Presence authenticates the HeaderInfo interpretation, including a
    // leaf model with no dependency slots.
    header_dependencies: Option<NonZeroU32>,
}
const _: () = assert!(std::mem::size_of::<NativeCertificate>() == 16);
const HEADER_FILE_GRAPH_NO_STATUS: u32 = 1 << 31;
const _: () = assert!(super::RETAINED_CLOSURE_EDGE_LIMIT < HEADER_FILE_GRAPH_NO_STATUS as usize - 1);

impl NativeCertificate {
    pub(super) fn new(visits: usize, ordinary_depth: usize, feature_model_visits: usize) -> Self {
        Self {
            visits: u32::try_from(visits).expect("native audit visits fit the publication limit"),
            ordinary_depth: u32::try_from(ordinary_depth)
                .expect("native audit depth fits the publication limit"),
            model: u32::try_from(feature_model_visits)
                .expect("feature model visits fit the publication limit"),
            header_dependencies: None,
        }
    }

    pub(super) fn with_header_info_storage(
        mut self,
        bytes: usize,
        dependencies: u32,
        file_graph_has_no_status: bool,
    ) -> Self {
        debug_assert_eq!(self.model, 0);
        self.model = u32::try_from(bytes).expect("header model bytes fit the publication limit");
        let edges = dependencies + 1;
        debug_assert!(edges < HEADER_FILE_GRAPH_NO_STATUS);
        let proof = if file_graph_has_no_status { HEADER_FILE_GRAPH_NO_STATUS } else { 0 };
        self.header_dependencies = NonZeroU32::new(edges | proof);
        self
    }

    pub(super) fn visits(self) -> usize {
        self.visits as usize
    }

    pub(super) fn ordinary_depth(self) -> usize {
        self.ordinary_depth as usize
    }
}
#[derive(Debug, Clone, Allocative)]
pub struct PurePublishedAtom(pub(super) AnalysisValue, pub(super) NativeCertificate);
impl PurePublishedAtom {
    /// Canonical complete strict-audit contribution, independent of producer history.
    pub(super) fn retained_visits(&self) -> usize {
        self.1.visits as usize
    }
    pub(super) fn ordinary_depth(&self) -> usize {
        self.1.ordinary_depth()
    }

    pub fn value(&self) -> &AnalysisValue {
        &self.0
    }
    pub(super) fn has_feature_model(&self) -> bool {
        self.1.model != 0 && self.1.header_dependencies.is_none()
    }
    pub(super) fn header_info_storage(&self) -> Option<(usize, usize)> {
        self.1
            .header_dependencies
            .map(|edges| (self.1.model as usize, (edges.get() & !HEADER_FILE_GRAPH_NO_STATUS) as usize - 1))
    }

    /// The strict HeaderInfo audit saw only Source and derived Files
    /// throughout this exact immutable native header dependency graph.
    #[doc(hidden)]
    pub fn header_file_graph_has_no_workspace_status(&self) -> bool {
        self.1.header_dependencies.is_some_and(|edges| edges.get() & HEADER_FILE_GRAPH_NO_STATUS != 0)
    }

    pub(super) fn feature_model_backing(
        &self,
    ) -> Option<(&Arc<crate::cc_features::CcToolchainFeatureModel>, usize)> {
        let model = match self.0.kind() {
            crate::AnalysisValueKind::CcToolchainFeatures(features) => features.model(),
            crate::AnalysisValueKind::CcFeatureConfiguration(configuration) => {
                &configuration.model().model
            }
            _ => return None,
        };
        self.has_feature_model()
            .then_some((model, self.1.model as usize))
    }
}
#[derive(Debug, Clone, Allocative)]
pub struct PurePublishedFilesToRun(pub(super) FilesToRunProvider, pub(super) NativeCertificate);
impl PurePublishedFilesToRun {
    /// Canonical complete strict-audit contribution, independent of producer history.
    pub(super) fn retained_visits(&self) -> usize {
        self.1.visits as usize
    }
    pub(super) fn ordinary_depth(&self) -> usize {
        self.1.ordinary_depth()
    }

    pub fn value(&self) -> &FilesToRunProvider {
        &self.0
    }
}
#[derive(Debug, Clone, Allocative)]
pub enum PublishedNode {
    Function(PublishedFunction),
    Intrinsic(PublishedIntrinsic),
    Code(PublishedCode),
    ProviderConstructor(PublishedProviderConstructor),
    RawProviderConstructor {
        provider: PublishedEdge,
        occurrence: RawProviderConstructorOccurrence,
    },
    Cell {
        contents: Option<PublishedEdge>,
    },
    Set(PublishedEdgeRange),
    List(PublishedEdgeRange),
    Tuple(PublishedEdgeRange),
    Dictionary(PublishedEdgeRange),
    Struct {
        names: Arc<[CompactString]>,
        values: PublishedEdgeRange,
    },
    Provider(PublishedProvider),
    ConfiguredTarget {
        identity: AnalysisTargetIdentity,
        providers: Arc<[PublishedTargetProvider]>,
    },
    FileTarget(PublishedFileTarget),
    Depset(PublishedDepset),
    CcVariables(PublishedCcVariables),
    SourceArtifact(PublishedSourceArtifact),
    Leaf(PublishedLeaf),
    Native(PurePublishedAtom),
}

#[derive(Debug, Clone, Allocative)]
pub struct PublishedSourceArtifact(pub(super) SourceArtifactStorage);

#[derive(Debug, Clone, Allocative)]
pub(super) enum SourceArtifactStorage {
    Anchor {
        value: AnalysisValue,
        body_facts: u8,
        sealed: bool,
    },
    Local(PublishedNodeId),
}

impl PublishedSourceArtifact {
    pub(super) fn body_facts(&self) -> usize {
        match self.0 {
            SourceArtifactStorage::Anchor { body_facts, .. } => body_facts as usize,
            SourceArtifactStorage::Local(_) => 0,
        }
    }
}

#[derive(Debug, Clone, Allocative)]
pub struct PublishedProviderConstructorSymbol {
    pub id: ProviderId,
    pub schema: PublishedProviderSchema,
}
impl PartialEq for PublishedProviderConstructorSymbol {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Eq for PublishedProviderConstructorSymbol {}
impl std::hash::Hash for PublishedProviderConstructorSymbol {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.id, state)
    }
}

#[derive(Debug, Clone, dupe::Dupe, Allocative)]
pub struct RawProviderConstructorOccurrence(Arc<()>);
impl RawProviderConstructorOccurrence {
    pub(crate) fn pointer(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
    pub fn new() -> Self {
        Self(Arc::new(()))
    }
}
impl Default for RawProviderConstructorOccurrence {
    fn default() -> Self {
        Self::new()
    }
}
impl PartialEq for RawProviderConstructorOccurrence {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for RawProviderConstructorOccurrence {}
#[derive(Debug, Clone, Allocative)]
pub struct PublishedRawProviderConstructorSymbol {
    pub provider: ProviderId,
    pub occurrence: RawProviderConstructorOccurrence,
}
impl PartialEq for PublishedRawProviderConstructorSymbol {
    fn eq(&self, other: &Self) -> bool {
        self.occurrence == other.occurrence
    }
}
impl Eq for PublishedRawProviderConstructorSymbol {}

#[derive(Debug, Clone, Allocative)]
pub struct PurePublishedProviderValue(
    pub(super) crate::ProviderValue,
    pub(super) NativeCertificate,
);
impl PurePublishedProviderValue {
    /// Canonical complete strict-audit contribution, independent of producer history.
    pub(super) fn retained_visits(&self) -> usize {
        self.1.visits as usize
    }
    pub(super) fn ordinary_depth(&self) -> usize {
        self.1.ordinary_depth()
    }

    pub fn value(&self) -> &crate::ProviderValue {
        &self.0
    }
}
#[derive(Debug, Clone, Allocative)]
pub enum PublishedTargetProvider {
    Native {
        provider: PurePublishedProviderValue,
        view: PublishedEdge,
    },
    FileDefault(PublishedFileDefault),
    Occurrence(PublishedEdge),
}

/// A typed DefaultInfo reconstructed from its checked provider view.
#[derive(Debug, Clone, Copy, Allocative)]
pub struct PublishedFileDefault(pub(super) PublishedNodeId);

/// A target with one typed DefaultInfo. An exact source target borrows its
/// label from the checked native file it retains.
#[derive(Debug, Clone, Allocative)]
pub struct PublishedFileTarget {
    pub(super) identity: Option<AnalysisTargetIdentity>,
    pub(super) default: FileTargetDefault,
}

#[derive(Debug, Clone, Allocative)]
pub(super) enum FileTargetDefault {
    View(PublishedFileDefault),
    Source(PurePublishedSourceFiles),
}

/// The exact singleton store supplies the files and executable of this default.
#[derive(Debug, Clone, Allocative)]
pub(super) struct PurePublishedSourceFiles {
    files: crate::AnalysisDepset,
    visits: u32,
    ordinary_depth: u32,
    packed_store: Option<NonZeroU32>,
}

impl PurePublishedSourceFiles {
    pub(super) fn new(files: crate::AnalysisDepset, certificate: NativeCertificate) -> Self {
        let packed_store = if files.inline_leaf().is_some() {
            files.prepared_file_store_ordinal(1)
        } else {
            None
        };
        Self {
            files,
            visits: certificate.visits,
            ordinary_depth: certificate.ordinary_depth,
            packed_store,
        }
    }

    pub(super) fn value(&self) -> &crate::AnalysisDepset {
        &self.files
    }

    pub(super) fn retained_visits(&self) -> usize {
        self.visits as usize
    }

    pub(super) fn ordinary_depth(&self) -> usize {
        self.ordinary_depth as usize
    }

    pub(super) fn packed_store(&self) -> Option<NonZeroU32> {
        self.packed_store
    }
}

/// A borrowed native source target eligible for a checked file view.
pub struct SourceFileTarget<'a> {
    pub(super) identity: &'a slug_identity_v2::CanonicalLabel,
    pub(super) source: &'a slug_identity_v2::CanonicalLabel,
    pub(super) files: &'a crate::AnalysisDepset,
}

impl<'a> SourceFileTarget<'a> {
    pub fn from_target(target: &'a crate::ConfiguredTargetValue) -> Option<Self> {
        if target.identity().repr_kind() != crate::AnalysisTargetReprKind::SourceFile {
            return None;
        }
        Self::source_backing(target)
    }

    /// Aliases of source files delegate source-backed DefaultInfo, while
    /// their Target identity remains outside compact source rows.
    #[doc(hidden)]
    pub fn has_source_file_defaults(target: &'a crate::ConfiguredTargetValue) -> bool {
        Self::source_backing(target).is_some()
    }

    fn source_backing(target: &'a crate::ConfiguredTargetValue) -> Option<Self> {
        let identity = target.identity();
        if identity.configured().is_some() || target.providers().len() != 1 {
            return None;
        }
        let (_, crate::ProviderValue::DefaultInfo(default)) = target.providers().iter().next()?
        else {
            return None;
        };
        let files = default.files_to_run();
        if default.has_details() || files.support.is_some() {
            return None;
        }
        let (_, source) = files.executable_file()?.source_artifact_backing()?;
        Some(Self {
            identity: identity.label(),
            source,
            files: files.files(),
        })
    }

    pub fn has_matching_label(&self) -> bool {
        self.identity == self.source
    }
}

pub enum PublishedTargetIdentityRef<'a> {
    Full(&'a AnalysisTargetIdentity),
    SourceFile(&'a slug_identity_v2::CanonicalLabel),
}

impl PublishedTargetIdentityRef<'_> {
    pub(super) fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Full(left), Self::Full(right)) => left.publication_eq(right),
            (Self::SourceFile(left), Self::SourceFile(right)) => left == right,
            (Self::SourceFile(file), Self::Full(identity))
            | (Self::Full(identity), Self::SourceFile(file)) => {
                identity.repr_kind() == crate::AnalysisTargetReprKind::SourceFile
                    && identity.label() == *file
            }
        }
    }
}

impl PublishedFileTarget {
    /// Borrow the complete native files model of a compact Null source target.
    /// This layout has the same sole executable, no support and empty runfiles.
    #[doc(hidden)]
    pub fn compact_source_files(&self) -> Option<&crate::AnalysisDepset> {
        match &self.default {
            FileTargetDefault::Source(files) if self.identity.is_none() => Some(files.value()),
            _ => None,
        }
    }

    pub fn default_view(&self) -> Option<PublishedFileDefault> {
        match self.default {
            FileTargetDefault::View(default) => Some(default),
            FileTargetDefault::Source(_) => None,
        }
    }

    pub fn project_default(
        &self,
        arena: &PublishedValueArena,
    ) -> Result<crate::ProviderValue, PublishedValueError> {
        let default = match &self.default {
            FileTargetDefault::View(default) => default
                .files_in(arena)
                .map(crate::DefaultInfo::from_file_view),
            FileTargetDefault::Source(files) => {
                crate::DefaultInfo::from_singleton_file(files.value())
            }
        };
        default
            .map(crate::ProviderValue::DefaultInfo)
            .ok_or(PublishedValueError::Invalid("file target default"))
    }

    pub(super) fn default_parts<'a>(
        &'a self,
        arena: &'a PublishedValueArena,
    ) -> Option<crate::providers::DefaultInfoParts<'a>> {
        match &self.default {
            FileTargetDefault::View(default) => default
                .files_in(arena)
                .map(crate::providers::DefaultInfoParts::from_file_view),
            FileTargetDefault::Source(files) => {
                crate::providers::DefaultInfoParts::from_singleton_file(files.value())
            }
        }
    }

    pub fn identity<'a>(
        &'a self,
        arena: &'a PublishedValueArena,
    ) -> Result<PublishedTargetIdentityRef<'a>, PublishedValueError> {
        if let Some(identity) = &self.identity {
            return Ok(PublishedTargetIdentityRef::Full(identity));
        }
        let label = match &self.default {
            FileTargetDefault::View(default) => {
                default.files_in(arena).and_then(Self::source_label)
            }
            FileTargetDefault::Source(files) => files
                .value()
                .singleton_value()
                .and_then(AnalysisValue::source_artifact_backing)
                .map(|(_, label)| label),
        };
        label
            .map(PublishedTargetIdentityRef::SourceFile)
            .ok_or(PublishedValueError::Invalid("file target source identity"))
    }

    pub(super) fn source_label(
        files: &FilesToRunProvider,
    ) -> Option<&slug_identity_v2::CanonicalLabel> {
        match files.executable() {
            Some(crate::AnalysisArtifact::Source(label)) => Some(label),
            _ => None,
        }
    }
}

impl PublishedFileDefault {
    pub fn view(self) -> PublishedEdge {
        PublishedEdge::Local(self.0)
    }

    pub(super) fn files_field(view: &PublishedNode) -> Option<PublishedEdgeRange> {
        let PublishedNode::Provider(view) = view else {
            return None;
        };
        (view.identity.as_ref().is_builtin("DefaultInfo")
            && view.names.iter().map(|name| name.as_str()).eq([
                "data_runfiles",
                "default_runfiles",
                "files",
                "files_to_run",
            ]))
        .then_some(view.values)
    }

    pub(super) fn files_node(node: &PublishedNode) -> Option<&FilesToRunProvider> {
        let PublishedNode::Provider(files) = node else {
            return None;
        };
        if !files.identity.as_ref().is_builtin("FilesToRunProvider") {
            return None;
        }
        files
            .files_to_run
            .as_ref()
            .map(PurePublishedFilesToRun::value)
    }

    pub(super) fn files_in(self, arena: &PublishedValueArena) -> Option<&FilesToRunProvider> {
        self.resolve_files(
            |edge| match edge {
                PublishedEdge::Local(node) => arena.node(node).ok(),
                PublishedEdge::Imported {
                    arena: import,
                    node,
                } => arena.imports().get(import.index())?.node(node).ok(),
            },
            |fields| arena.edges(fields).ok()?.get(3),
        )
    }

    pub(super) fn resolve_files<'a>(
        self,
        mut resolve: impl FnMut(PublishedEdge) -> Option<&'a PublishedNode>,
        files_edge: impl FnOnce(PublishedEdgeRange) -> Option<PublishedEdge>,
    ) -> Option<&'a FilesToRunProvider> {
        let fields = Self::files_field(resolve(self.view())?)?;
        Self::files_node(resolve(files_edge(fields)?)?)
    }

    /// Additional outbound copies of source label text during projection.
    pub fn projection_bytes(
        self,
        arena: &PublishedValueArena,
    ) -> Result<usize, PublishedValueError> {
        let files = self
            .files_in(arena)
            .ok_or(PublishedValueError::Invalid("file default view"))?;
        Ok(match files.executable() {
            Some(crate::AnalysisArtifact::Source(label)) if files.executable_file().is_none() => {
                label.cloned_text_lengths().into_iter().sum()
            }
            _ => 0,
        })
    }

    pub fn project(
        self,
        arena: &PublishedValueArena,
    ) -> Result<crate::ProviderValue, PublishedValueError> {
        let files = self
            .files_in(arena)
            .ok_or(PublishedValueError::Invalid("file default view"))?;
        Ok(crate::ProviderValue::DefaultInfo(
            crate::DefaultInfo::from_file_view(files),
        ))
    }
}

impl PublishedTargetProvider {
    pub fn view(&self) -> PublishedEdge {
        match self {
            Self::Native { view, .. } | Self::Occurrence(view) => *view,
            Self::FileDefault(default) => default.view(),
        }
    }

    pub(super) fn default_parts<'a>(
        &'a self,
        arena: &'a PublishedValueArena,
    ) -> Option<crate::providers::DefaultInfoParts<'a>> {
        match self {
            Self::Native { provider, .. } => match provider.value() {
                crate::ProviderValue::DefaultInfo(value) => Some(value.publication_parts()),
                _ => None,
            },
            Self::FileDefault(default) => default
                .files_in(arena)
                .map(crate::providers::DefaultInfoParts::from_file_view),
            Self::Occurrence(_) => None,
        }
    }
}
