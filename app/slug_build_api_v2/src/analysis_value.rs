/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the root directory of this source tree. You
 * may select, at your option, one of the above-listed licenses.
 */

use std::alloc::Layout;
use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::hash::Hash;
use std::hash::Hasher;
use std::num::NonZeroU32;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::Once;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::AtomicUsize;

use allocative::Allocative;
use compact_str::CompactString;
use dupe::Dupe;
use fxhash::FxHashMap;
use slug_identity_v2::CanonicalLabel;
use starlark_map::Hashed;
use starlark_map::StarlarkHasher;
use starlark_map::small_map::SmallMap;

use crate::ActionOutput;
use crate::depset::DenseDepsetInput;
use crate::depset::DenseDepsetNodeInput;
use crate::depset::DenseDepsetRowSource;
use crate::depset::Depset;
use crate::depset::DepsetError;
use crate::depset::DepsetOrder;
use crate::depset::DepsetStorageStats;
use crate::depset::DepsetSuccessor;
use crate::depset::MAX_DEPTH;
use crate::providers::FilesToRunProvider;
use crate::providers::ProviderCollection;
use crate::providers::ProviderId;

#[doc(hidden)]
pub mod owner_witness;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash, Allocative)]
pub enum AnalysisValueType {
    TemplateVariableInfo,
    RunEnvironmentInfo,
    Runfiles,
    Function,
    ProviderConstructor,
    RawProviderConstructor,
    PackageSpecificationInfo,
    CppFragment,
    CcHeaderInfo,
    CcToolchainFeatures,
    CcFeatureConfiguration,
    CcToolchainVariables,
    DottedVersion,
    Empty,
    None,
    Boolean,
    Integer,
    Float,
    String,
    Label,
    ConfiguredTarget,
    Artifact,
    ArtifactRoot,
    Set,
    List,
    Tuple,
    Dictionary,
    Struct,
    ToolchainInfo,
    Depset,
}

impl AnalysisValueType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PackageSpecificationInfo => "PackageSpecificationInfo",
            Self::TemplateVariableInfo => "TemplateVariableInfo",
            Self::RunEnvironmentInfo => "RunEnvironmentInfo",
            Self::Runfiles => "runfiles",
            Self::Function => "function",
            Self::ProviderConstructor => "provider",
            Self::RawProviderConstructor => "function",
            Self::CppFragment => "cpp",
            Self::CcHeaderInfo => "HeaderInfo",
            Self::CcToolchainFeatures => "CcToolchainFeatures",
            Self::CcFeatureConfiguration => "FeatureConfiguration",
            Self::CcToolchainVariables => "Variables",
            Self::DottedVersion => "DottedVersion",
            Self::Empty => "empty",
            Self::None => "NoneType",
            Self::Boolean => "bool",
            Self::Integer => "int",
            Self::Float => "float",
            Self::String => "string",
            Self::Label => "Label",
            Self::ConfiguredTarget => "Target",
            Self::Artifact => "File",
            Self::ArtifactRoot => "root",
            Self::Set => "set",
            Self::List => "list",
            Self::Tuple => "tuple",
            Self::Dictionary => "dict",
            Self::Struct => "struct",
            Self::ToolchainInfo => "ToolchainInfo",
            Self::Depset => "depset",
        }
    }
}

impl fmt::Display for AnalysisValueType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct AnalysisInteger {
    negative: bool,
    magnitude: Arc<[u8]>,
}

impl AnalysisInteger {
    pub fn from_i64(value: i64) -> Self {
        Self::from_magnitude(value.is_negative(), value.unsigned_abs().to_be_bytes())
    }

    pub fn from_magnitude(negative: bool, magnitude: impl AsRef<[u8]>) -> Self {
        let magnitude = magnitude.as_ref();
        let first = magnitude
            .iter()
            .position(|byte| *byte != 0)
            .unwrap_or(magnitude.len());
        Self {
            negative: negative && first != magnitude.len(),
            magnitude: Arc::from(&magnitude[first..]),
        }
    }

    pub fn is_negative(&self) -> bool {
        self.negative
    }

    pub fn magnitude(&self) -> &[u8] {
        &self.magnitude
    }

    fn from_integral_float(value: f64) -> Option<Self> {
        if !value.is_finite() || value != value.trunc() {
            return None;
        }
        if value == 0.0 {
            return Some(Self::from_i64(0));
        }
        let bits = value.abs().to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023;
        if exponent < 0 {
            return None;
        }
        let mantissa = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
        let mut magnitude = if exponent < 52 {
            let shift = 52 - exponent;
            if mantissa & ((1u64 << shift) - 1) != 0 {
                return None;
            }
            (mantissa >> shift).to_be_bytes().to_vec()
        } else {
            let mut bytes = mantissa.to_be_bytes().to_vec();
            for _ in 0..(exponent - 52) {
                let mut carry = 0;
                for byte in bytes.iter_mut().rev() {
                    let next = *byte >> 7;
                    *byte = (*byte << 1) | carry;
                    carry = next;
                }
                if carry != 0 {
                    bytes.insert(0, carry);
                }
            }
            bytes
        };
        while magnitude.first() == Some(&0) {
            magnitude.remove(0);
        }
        Some(Self::from_magnitude(value.is_sign_negative(), magnitude))
    }
}

#[derive(Debug, Clone, Allocative)]
pub enum AnalysisNumber {
    Integer(AnalysisInteger),
    Float(u64),
}

impl AnalysisNumber {
    pub fn integer(value: i64) -> Self {
        Self::Integer(AnalysisInteger::from_i64(value))
    }

    pub fn integer_from_magnitude(negative: bool, magnitude: impl AsRef<[u8]>) -> Self {
        Self::Integer(AnalysisInteger::from_magnitude(negative, magnitude))
    }

    pub fn float(value: f64) -> Self {
        Self::Float(value.to_bits())
    }

    pub fn as_integer(&self) -> Option<&AnalysisInteger> {
        match self {
            Self::Integer(value) => Some(value),
            Self::Float(_) => None,
        }
    }

    pub fn as_float(&self) -> Option<f64> {
        match self {
            Self::Integer(_) => None,
            Self::Float(bits) => Some(f64::from_bits(*bits)),
        }
    }

    fn publication_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Integer(left), Self::Integer(right)) => left == right,
            (Self::Float(left), Self::Float(right)) => left == right,
            _ => false,
        }
    }
}

impl PartialEq for AnalysisNumber {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Integer(left), Self::Integer(right)) => left == right,
            (Self::Integer(left), Self::Float(bits)) | (Self::Float(bits), Self::Integer(left)) => {
                AnalysisInteger::from_integral_float(f64::from_bits(*bits))
                    .is_some_and(|right| *left == right)
            }
            (Self::Float(left), Self::Float(right)) => {
                let left = f64::from_bits(*left);
                let right = f64::from_bits(*right);
                left == right || (left.is_nan() && right.is_nan())
            }
        }
    }
}

impl Eq for AnalysisNumber {}

impl Hash for AnalysisNumber {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Self::Integer(value) => {
                0u8.hash(state);
                value.hash(state);
            }
            Self::Float(bits) => {
                let value = f64::from_bits(*bits);
                if let Some(value) = AnalysisInteger::from_integral_float(value) {
                    0u8.hash(state);
                    value.hash(state);
                } else {
                    1u8.hash(state);
                    if value.is_nan() {
                        f64::NAN.to_bits().hash(state);
                    } else {
                        bits.hash(state);
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, Dupe, Eq, PartialEq, Hash, Allocative)]
pub struct AnalysisConfiguredTargetKey(Arc<AnalysisConfiguredTargetKeyData>);

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
struct AnalysisConfiguredTargetKeyData {
    label: Arc<CanonicalLabel>,
    configuration: Hashed<Arc<[u8]>>,
    toolchain_execution_platform: Option<Arc<CanonicalLabel>>,
}

impl AnalysisConfiguredTargetKey {
    pub(crate) const CONFIGURATION_HASH_STORAGE_BYTES: usize =
        std::mem::size_of::<Hashed<Arc<[u8]>>>() - std::mem::size_of::<Arc<[u8]>>();

    pub fn new(label: CanonicalLabel, configuration: impl Into<Arc<[u8]>>) -> Self {
        Self::from_label_owner(Arc::new(label), configuration)
    }

    #[doc(hidden)]
    pub fn from_label_owner(
        label: Arc<CanonicalLabel>,
        configuration: impl Into<Arc<[u8]>>,
    ) -> Self {
        Self(Arc::new(AnalysisConfiguredTargetKeyData {
            label,
            configuration: Hashed::new(configuration.into()),
            toolchain_execution_platform: None,
        }))
    }

    pub fn with_toolchain_execution_platform(
        mut self,
        toolchain_execution_platform: Arc<CanonicalLabel>,
    ) -> Self {
        Arc::make_mut(&mut self.0).toolchain_execution_platform =
            Some(toolchain_execution_platform);
        self
    }

    /// Admit the owned label and new identity owner before copying a borrowed key.
    pub fn try_from_borrowed<E>(
        label: &CanonicalLabel,
        configuration: Arc<[u8]>,
        platform: Option<&Arc<CanonicalLabel>>,
        admit: impl FnOnce(usize, [usize; 4]) -> Result<(), E>,
    ) -> Result<Self, E> {
        admit(
            arc_allocation_bytes::<AnalysisConfiguredTargetKeyData>()
                + arc_allocation_bytes::<CanonicalLabel>(),
            label.cloned_text_lengths(),
        )?;
        Ok(Self(Arc::new(AnalysisConfiguredTargetKeyData {
            label: Arc::new(label.clone()),
            configuration: Hashed::new(configuration),
            toolchain_execution_platform: platform.cloned(),
        })))
    }

    pub fn label(&self) -> &CanonicalLabel {
        &self.0.label
    }

    pub(crate) fn label_owner(&self) -> &Arc<CanonicalLabel> {
        &self.0.label
    }

    pub fn configuration(&self) -> &[u8] {
        self.configuration_backing()
    }

    #[doc(hidden)]
    pub fn configuration_backing(&self) -> &Arc<[u8]> {
        self.0.configuration.key()
    }

    pub fn toolchain_execution_platform(&self) -> Option<&Arc<CanonicalLabel>> {
        self.0.toolchain_execution_platform.as_ref()
    }
}

/// Resolved Target identity plus its authenticated Bazel display class.
/// Keep the direct source/configured cases pointer-sized within this enum.
/// An alias alone retains one additional shared declaration-label owner.
#[derive(Debug, Clone, Dupe, Allocative)]
pub enum AnalysisTargetIdentity {
    Configured(AnalysisConfiguredTargetKey),
    Null(Arc<CanonicalLabel>),
    Rule(AnalysisConfiguredTargetKey),
    GeneratedFile(AnalysisConfiguredTargetKey),
    Unknown(AnalysisConfiguredTargetKey),
    UnknownNull(Arc<CanonicalLabel>),
    Alias(Arc<AnalysisAliasTargetIdentity>),
}

#[derive(Debug, Allocative)]
pub struct AnalysisAliasTargetIdentity {
    declared: CanonicalLabel,
    identity: AnalysisTargetIdentity,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub enum AnalysisTargetReprKind {
    Unclassified,
    Rule,
    SourceFile,
    GeneratedFile,
    Unknown,
    Alias,
}

// Keep the established value equality and hash domain independent of repr.
// Publication equality below also preserves the new observable provenance.
#[derive(PartialEq, Hash)]
enum ResolvedTargetIdentity<'a> {
    Configured(&'a AnalysisConfiguredTargetKey),
    Null(&'a CanonicalLabel),
}

impl PartialEq for AnalysisTargetIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.resolved() == other.resolved()
    }
}
impl Eq for AnalysisTargetIdentity {}
impl Hash for AnalysisTargetIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.resolved().hash(state);
    }
}

impl AnalysisTargetIdentity {
    pub fn null(label: CanonicalLabel) -> Self {
        Self::Null(Arc::new(label))
    }

    pub fn try_null_from_borrowed<E>(
        label: &CanonicalLabel,
        admit: impl FnOnce(usize, [usize; 4]) -> Result<(), E>,
    ) -> Result<Self, E> {
        admit(
            arc_allocation_bytes::<CanonicalLabel>(),
            label.cloned_text_lengths(),
        )?;
        Ok(Self::null(label.clone()))
    }

    pub fn with_repr_kind(
        self,
        kind: AnalysisTargetReprKind,
        declared: &CanonicalLabel,
    ) -> Result<Self, &'static str> {
        use AnalysisTargetReprKind as Kind;
        match (kind, self) {
            (Kind::Unclassified, actual) => Ok(actual),
            (Kind::SourceFile, actual @ Self::Null(_)) => Ok(actual),
            (Kind::Rule, Self::Configured(key)) => Ok(Self::Rule(key)),
            (Kind::GeneratedFile, Self::Configured(key)) => Ok(Self::GeneratedFile(key)),
            (Kind::Unknown, Self::Configured(key)) => Ok(Self::Unknown(key)),
            (Kind::Unknown, Self::Null(label)) => Ok(Self::UnknownNull(label)),
            (Kind::Alias, actual @ (Self::Configured(_) | Self::Null(_))) => {
                Ok(Self::Alias(Arc::new(AnalysisAliasTargetIdentity {
                    declared: declared.clone(),
                    identity: actual,
                })))
            }
            _ => Err("target repr class differs from configured declaration"),
        }
    }

    pub fn repr_kind(&self) -> AnalysisTargetReprKind {
        match self {
            Self::Configured(_) => AnalysisTargetReprKind::Unclassified,
            Self::Null(_) => AnalysisTargetReprKind::SourceFile,
            Self::Rule(_) => AnalysisTargetReprKind::Rule,
            Self::GeneratedFile(_) => AnalysisTargetReprKind::GeneratedFile,
            Self::Unknown(_) | Self::UnknownNull(_) => AnalysisTargetReprKind::Unknown,
            Self::Alias(_) => AnalysisTargetReprKind::Alias,
        }
    }

    pub fn alias_label(&self) -> Option<&CanonicalLabel> {
        match self {
            Self::Alias(alias) => Some(&alias.declared),
            _ => None,
        }
    }

    pub fn alias_backing_bytes() -> usize {
        arc_allocation_bytes::<AnalysisAliasTargetIdentity>()
    }

    pub fn publication_eq(&self, other: &Self) -> bool {
        self == other
            && self.repr_kind() == other.repr_kind()
            && self.alias_label() == other.alias_label()
    }

    fn resolved(&self) -> ResolvedTargetIdentity<'_> {
        use ResolvedTargetIdentity as Resolved;
        match self {
            Self::Configured(key)
            | Self::Rule(key)
            | Self::GeneratedFile(key)
            | Self::Unknown(key) => Resolved::Configured(key),
            Self::Null(label) | Self::UnknownNull(label) => Resolved::Null(label),
            Self::Alias(alias) => alias.identity.resolved(),
        }
    }

    pub fn label(&self) -> &CanonicalLabel {
        match self.resolved() {
            ResolvedTargetIdentity::Configured(key) => key.label(),
            ResolvedTargetIdentity::Null(label) => label,
        }
    }

    pub fn configured(&self) -> Option<&AnalysisConfiguredTargetKey> {
        match self.resolved() {
            ResolvedTargetIdentity::Configured(key) => Some(key),
            ResolvedTargetIdentity::Null(_) => None,
        }
    }
}

fn arc_allocation_bytes<T>() -> usize {
    // The pinned standard Arc representation prefixes the value with two counters.
    Layout::new::<[AtomicUsize; 2]>()
        .extend(Layout::new::<T>())
        .expect("layout for a fixed-size identity owner")
        .0
        .pad_to_align()
        .size()
}

impl From<AnalysisConfiguredTargetKey> for AnalysisTargetIdentity {
    fn from(value: AnalysisConfiguredTargetKey) -> Self {
        Self::Configured(value)
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub enum AnalysisArtifact {
    Source(CanonicalLabel),
    WorkspaceStatus(crate::WorkspaceStatusArtifact),
    Derived {
        owner: AnalysisConfiguredTargetKey,
        output: ActionOutput,
    },
}

/// Borrowed pieces of an artifact path in display order, including separators.
pub struct ArtifactPathParts<'a> {
    parts: [&'a str; 6],
    len: usize,
}

impl<'a> ArtifactPathParts<'a> {
    fn new<const N: usize>(parts: [&'a str; N]) -> Self {
        let mut storage = [""; 6];
        storage[..N].copy_from_slice(&parts);
        Self {
            parts: storage,
            len: N,
        }
    }

    /// Pieces to copy into the destination in order.
    pub fn as_slice(&self) -> &[&'a str] {
        &self.parts[..self.len]
    }

    fn into_cow(self) -> Cow<'a, str> {
        match self.as_slice() {
            [path] => Cow::Borrowed(path),
            parts => {
                let len = parts
                    .iter()
                    .map(|part| part.len())
                    .try_fold(0usize, usize::checked_add)
                    .expect("artifact path length overflow");
                let mut path = String::with_capacity(len);
                for part in parts {
                    path.push_str(part);
                }
                Cow::Owned(path)
            }
        }
    }
}

impl AnalysisArtifact {
    pub fn root(&self) -> crate::AnalysisArtifactRoot {
        match self {
            Self::WorkspaceStatus(status) => {
                crate::AnalysisArtifactRoot::WorkspaceStatus(status.root().clone())
            }
            Self::Source(label) => {
                crate::AnalysisArtifactRoot::Source(label.package().repo().clone())
            }
            Self::Derived { output, .. } => {
                crate::AnalysisArtifactRoot::Derived(output.root().clone())
            }
        }
    }

    /// Directory of the existing path projection, using Bazel's `.` spelling
    /// for a relative basename. This string is scratch, never artifact identity.
    pub fn dirname(&self) -> String {
        let path = self.path();
        path.rsplit_once('/')
            .map_or(
                ".",
                |(parent, _)| if parent.is_empty() { "/" } else { parent },
            )
            .to_owned()
    }

    /// Execution path for the admitted nonsibling repository layout.
    /// This is scratch; the canonical label or configured owner remains identity.
    pub fn path(&self) -> Cow<'_, str> {
        self.path_parts().into_cow()
    }

    /// Execution path pieces for consumers that budget their own allocation.
    #[doc(hidden)]
    pub fn path_parts(&self) -> ArtifactPathParts<'_> {
        match self {
            Self::WorkspaceStatus(status) => ArtifactPathParts::new([status.path()]),
            Self::Source(label) => Self::source_path_parts(label, "external/"),
            Self::Derived { output, .. } => ArtifactPathParts::new([output.path()]),
        }
    }

    /// Runfiles path relative to the main repository, independent of root bytes.
    pub fn short_path(&self) -> Cow<'_, str> {
        self.short_path_parts().into_cow()
    }

    /// Runfiles path pieces for consumers that can copy directly into their destination.
    pub fn short_path_parts(&self) -> ArtifactPathParts<'_> {
        match self {
            Self::WorkspaceStatus(status) => ArtifactPathParts::new([status.short_path()]),
            Self::Source(label) => Self::source_path_parts(label, "../"),
            Self::Derived { output, .. } => {
                let relative = output.root_relative_path();
                match relative.strip_prefix("external/") {
                    Some(external) => ArtifactPathParts::new(["../", external]),
                    None => ArtifactPathParts::new([relative]),
                }
            }
        }
    }

    fn source_path_parts<'a>(
        label: &'a CanonicalLabel,
        external_prefix: &'static str,
    ) -> ArtifactPathParts<'a> {
        let package = label.package().package().as_str();
        let target = label.target().as_str();
        let repository = label.package().repo();
        match (repository.is_root(), package.is_empty()) {
            (true, true) => ArtifactPathParts::new([target]),
            (true, false) => ArtifactPathParts::new([package, "/", target]),
            (false, true) => {
                ArtifactPathParts::new([external_prefix, repository.as_str(), "/", target])
            }
            (false, false) => ArtifactPathParts::new([
                external_prefix,
                repository.as_str(),
                "/",
                package,
                "/",
                target,
            ]),
        }
    }
}

#[derive(Debug, Clone, Allocative)]
pub struct ConfiguredTargetValue {
    identity: AnalysisTargetIdentity,
    providers: ProviderCollection,
}

#[doc(hidden)]
#[derive(Debug)]
pub enum PublishedTargetProjectionError<E> {
    Value(crate::PublishedValueError),
    Providers(crate::ProviderError),
    Child(E),
}

impl<E: fmt::Display> fmt::Display for PublishedTargetProjectionError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value(error) => error.fmt(f),
            Self::Providers(error) => error.fmt(f),
            Self::Child(error) => error.fmt(f),
        }
    }
}

impl ConfiguredTargetValue {
    pub fn new(identity: impl Into<AnalysisTargetIdentity>, providers: ProviderCollection) -> Self {
        Self {
            identity: identity.into(),
            providers,
        }
    }

    pub fn identity(&self) -> &AnalysisTargetIdentity {
        &self.identity
    }

    pub fn providers(&self) -> &ProviderCollection {
        &self.providers
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub enum ProviderIdentity {
    Builtin(CompactString),
    User(ProviderId),
}

impl ProviderIdentity {
    pub fn builtin(name: impl Into<CompactString>) -> Self {
        Self::Builtin(name.into())
    }

    pub fn user(id: ProviderId) -> Self {
        Self::User(id)
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Builtin(name) => name,
            Self::User(id) => id.exported_name(),
        }
    }

    pub fn user_id(&self) -> Option<&ProviderId> {
        match self {
            Self::User(id) => Some(id),
            Self::Builtin(_) => None,
        }
    }

    pub fn is_builtin(&self, name: &str) -> bool {
        matches!(self, Self::Builtin(candidate) if candidate == name)
    }
}

#[derive(Debug, Clone, Allocative)]
pub struct ProviderOccurrence {
    identity: ProviderIdentity,
    original_origin: Option<crate::PublishedValueRef>,
    fields: SmallMap<CompactString, AnalysisValue>,
    files_to_run: Option<Arc<FilesToRunProvider>>,
    // Native provider wrappers can distinguish schemaful declarations even
    // after publication. This is not inferred from the populated field set.
    has_schema: bool,
}

impl ProviderOccurrence {
    pub fn new(
        identity: ProviderIdentity,
        fields: impl IntoIterator<Item = (impl Into<CompactString>, AnalysisValue)>,
    ) -> Self {
        let mut fields = fields
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect::<SmallMap<_, _>>();
        fields.sort_keys();
        Self {
            identity,
            original_origin: None,
            fields,
            files_to_run: None,
            has_schema: false,
        }
    }

    pub fn with_original_origin(
        mut projected: Self,
        original: crate::PublishedValueRef,
    ) -> Result<Self, crate::PublishedValueError> {
        if projected.original_origin.is_some() {
            return Err(crate::PublishedValueError::Invalid(
                "provider already has origin",
            ));
        }
        crate::published_value::projection::validate_provider(&projected, &original)?;
        projected.original_origin = Some(original);
        Ok(projected)
    }

    pub fn original_origin(&self) -> Option<&crate::PublishedValueRef> {
        self.original_origin.as_ref()
    }

    pub fn empty(identity: ProviderIdentity) -> Self {
        Self::new(
            identity,
            std::iter::empty::<(CompactString, AnalysisValue)>(),
        )
    }

    pub fn identity(&self) -> &ProviderIdentity {
        &self.identity
    }

    pub fn with_schema_classification(mut self, has_schema: bool) -> Self {
        self.has_schema = has_schema;
        self
    }

    pub fn has_schema(&self) -> bool {
        self.has_schema
    }

    pub fn fields(&self) -> &SmallMap<CompactString, AnalysisValue> {
        &self.fields
    }

    pub fn field(&self, name: &str) -> Option<&AnalysisValue> {
        self.fields.get(name)
    }

    /// The coverage-disabled builtin exposes exactly two default-order empty roots.
    #[doc(hidden)]
    pub fn empty_instrumented_files_roots(&self) -> Option<[&AnalysisDepset; 2]> {
        if !self.identity.is_builtin("InstrumentedFilesInfo") || self.fields.len() != 2 {
            return None;
        }
        let empty_root = |name| match self.field(name)?.kind() {
            AnalysisValueKind::Depset(root)
                if root.is_empty() && root.order() == DepsetOrder::Default =>
            {
                Some(root)
            }
            _ => None,
        };
        Some([
            empty_root("instrumented_files")?,
            empty_root("metadata_files")?,
        ])
    }

    /// Native coverage roots in filegroup field order, with no original.
    #[doc(hidden)]
    pub fn receipt_native_empty_coverage(&self) -> Option<[&AnalysisDepset; 2]> {
        let roots = self.empty_instrumented_files_roots()?;
        if self.original_origin().is_some()
            || self.files_to_run.is_some()
            || self.has_schema
            || !self
                .fields
                .iter()
                .map(|(name, value)| (name.as_str(), value.original_origin().is_none()))
                .eq([("instrumented_files", true), ("metadata_files", true)])
        {
            return None;
        }
        Some(roots)
    }

    pub(crate) fn with_files_to_run(mut self, value: Arc<FilesToRunProvider>) -> Self {
        self.files_to_run = Some(value);
        self
    }

    pub(crate) fn files_to_run(&self) -> Option<&Arc<FilesToRunProvider>> {
        self.files_to_run.as_ref()
    }

    pub fn value_type(&self) -> AnalysisValueType {
        if self.identity.is_builtin("ToolchainInfo") {
            AnalysisValueType::ToolchainInfo
        } else {
            AnalysisValueType::Struct
        }
    }

    pub fn is_starlark_immutable(&self) -> bool {
        !self.identity.is_builtin("ToolchainInfo")
            && self
                .fields
                .values()
                .all(AnalysisValue::is_starlark_immutable)
    }

    /// Compare an ordered publication boundary while preserving alias
    /// partitions shared by values in different provider occurrences.
    pub fn publication_eq_pairs<'a>(pairs: impl IntoIterator<Item = (&'a Self, &'a Self)>) -> bool {
        let mut state = PublicationEqState::default();
        pairs
            .into_iter()
            .all(|(left, right)| left.publication_eq_with(right, &mut state))
    }

    pub(crate) fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        match (&self.original_origin, &other.original_origin) {
            (Some(left), Some(right)) => return left.publication_eq_with(right, state),
            (None, None) => {}
            _ => return false,
        }
        self.identity == other.identity
            && self.has_schema == other.has_schema
            && match (&self.files_to_run, &other.files_to_run) {
                (Some(left), Some(right)) => left.publication_eq_with(right, state),
                (None, None) => true,
                _ => false,
            }
            && self.fields.len() == other.fields.len()
            && self.fields.iter().all(|(name, value)| {
                other
                    .fields
                    .get(name)
                    .is_some_and(|other| value.publication_eq_with(other, state))
            })
    }
}

impl PartialEq for ProviderOccurrence {
    fn eq(&self, other: &Self) -> bool {
        self.identity == other.identity
            && self.fields == other.fields
            && self.files_to_run == other.files_to_run
    }
}

impl Eq for ProviderOccurrence {}

impl Hash for ProviderOccurrence {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.identity.hash(state);
        self.fields.len().hash(state);
        for field in &self.fields {
            field.hash(state);
        }
    }
}

#[derive(Debug, Clone, Dupe, Allocative)]
pub struct AnalysisDepset(Depset<AnalysisValue, AnalysisDepsetMetadata>);

/// A guarded, phase-local key for the exact retained depset node.
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct AnalysisDepsetNodeIdentity(AnalysisDepset);

impl AnalysisDepsetNodeIdentity {
    pub fn depset(&self) -> &AnalysisDepset {
        &self.0
    }
}

impl PartialEq for AnalysisDepsetNodeIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.0.shares_node_with(&other.0)
    }
}

impl Eq for AnalysisDepsetNodeIdentity {}

impl Hash for AnalysisDepsetNodeIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.pointer().hash(state);
    }
}

#[derive(Debug, Clone, Dupe, Allocative)]
pub struct AnalysisDepsetOccurrence(Arc<()>);

impl AnalysisDepsetOccurrence {
    pub(crate) fn publication_pointer(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
    pub fn new() -> Self {
        Self(Arc::new(()))
    }

    fn pointer(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    pub fn shares_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Default for AnalysisDepsetOccurrence {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for AnalysisDepsetOccurrence {
    fn eq(&self, other: &Self) -> bool {
        self.shares_with(other)
    }
}

impl Eq for AnalysisDepsetOccurrence {}

impl Hash for AnalysisDepsetOccurrence {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.pointer().hash(state);
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
struct AnalysisDepsetMetadata {
    occurrence: AnalysisDepsetOccurrence,
    element_type: AnalysisValueType,
    evaluator_file_successors: bool,
}

const _: () = assert!(
    std::mem::size_of::<AnalysisDepsetMetadata>()
        == std::mem::size_of::<(AnalysisDepsetOccurrence, AnalysisValueType)>()
);

#[derive(Debug, Clone)]
pub enum AnalysisDepsetSuccessor<'a> {
    Direct(&'a AnalysisValue),
    Transitive(AnalysisDepset),
}

#[derive(Debug, Clone)]
pub enum AnalysisDepsetInput {
    Direct(AnalysisValue),
    Transitive(AnalysisDepset),
}

#[derive(Debug, Clone)]
pub enum AnalysisDepsetGraphInput {
    Direct(AnalysisValue),
    Local(usize),
    External(AnalysisDepset),
}

#[derive(Debug, Clone)]
pub enum AnalysisDepsetGraphRow {
    Successors(Vec<AnalysisDepsetGraphInput>),
    Local(usize),
    External(AnalysisDepset),
}

#[derive(Debug, Clone)]
pub struct AnalysisDepsetGraphNode {
    occurrence: AnalysisDepsetOccurrence,
    order: DepsetOrder,
    depth: usize,
    row: AnalysisDepsetGraphRow,
    evaluator_file_successors: bool,
}

const _: () = assert!(
    std::mem::size_of::<AnalysisDepsetGraphNode>()
        == std::mem::size_of::<(
            AnalysisDepsetOccurrence,
            DepsetOrder,
            usize,
            AnalysisDepsetGraphRow
        )>()
);

impl AnalysisDepsetGraphNode {
    pub fn new(
        occurrence: AnalysisDepsetOccurrence,
        order: DepsetOrder,
        depth: usize,
        row: AnalysisDepsetGraphRow,
    ) -> Self {
        Self {
            occurrence,
            order,
            depth,
            row,
            evaluator_file_successors: false,
        }
    }

    /// The loader checked the actual row and every immediate child wrapper.
    #[doc(hidden)]
    pub fn with_evaluator_file_successors(mut self, inspected: bool) -> Self {
        self.evaluator_file_successors = inspected;
        self
    }
}

impl AnalysisDepset {
    /// Initialize all process-global empty owners before bounded projections.
    pub fn prepare_canonical_empties() {
        static PREPARE: Once = Once::new();
        PREPARE.call_once(|| {
            for order in [
                DepsetOrder::Default,
                DepsetOrder::Postorder,
                DepsetOrder::Preorder,
                DepsetOrder::Topological,
            ] {
                let _ = Self::empty(order);
            }
        });
    }

    pub fn empty(order: DepsetOrder) -> Self {
        static DEFAULT: LazyLock<AnalysisDepset> =
            LazyLock::new(|| AnalysisDepset::empty_owned(DepsetOrder::Default));
        static POSTORDER: LazyLock<AnalysisDepset> =
            LazyLock::new(|| AnalysisDepset::empty_owned(DepsetOrder::Postorder));
        static PREORDER: LazyLock<AnalysisDepset> =
            LazyLock::new(|| AnalysisDepset::empty_owned(DepsetOrder::Preorder));
        static TOPOLOGICAL: LazyLock<AnalysisDepset> =
            LazyLock::new(|| AnalysisDepset::empty_owned(DepsetOrder::Topological));
        match order {
            DepsetOrder::Default => DEFAULT.dupe(),
            DepsetOrder::Postorder => POSTORDER.dupe(),
            DepsetOrder::Preorder => PREORDER.dupe(),
            DepsetOrder::Topological => TOPOLOGICAL.dupe(),
        }
    }

    fn empty_owned(order: DepsetOrder) -> Self {
        Self(Depset::from_canonical_successors(
            order,
            Vec::new(),
            0,
            AnalysisDepsetMetadata {
                occurrence: AnalysisDepsetOccurrence::new(),
                element_type: AnalysisValueType::Empty,
                evaluator_file_successors: false,
            },
        ))
    }

    pub fn new(
        order: DepsetOrder,
        direct: Vec<AnalysisValue>,
        transitive: Vec<AnalysisDepset>,
    ) -> Result<Self, AnalysisValueError> {
        Self::new_with_occurrence(AnalysisDepsetOccurrence::new(), order, direct, transitive)
    }

    pub fn new_with_occurrence(
        occurrence: AnalysisDepsetOccurrence,
        order: DepsetOrder,
        direct: Vec<AnalysisValue>,
        transitive: Vec<AnalysisDepset>,
    ) -> Result<Self, AnalysisValueError> {
        let mut element_type = AnalysisValueType::Empty;
        for value in &direct {
            if !value.is_valid_depset_leaf() {
                return Err(AnalysisValueError::InvalidDepsetLeaf {
                    value_type: value.value_type(),
                });
            }
            merge_depset_type(&mut element_type, value.value_type())?;
        }

        let transitive = transitive
            .into_iter()
            .filter(|child| !child.is_empty())
            .collect::<Vec<_>>();
        for child in &transitive {
            merge_depset_type(&mut element_type, child.element_type())?;
        }
        if direct.is_empty() && transitive.is_empty() {
            return Ok(Self::empty(order));
        }

        let graph = Depset::new_with_metadata(
            order,
            direct,
            transitive.iter().map(|child| child.0.clone()).collect(),
            AnalysisDepsetMetadata {
                occurrence,
                element_type,
                evaluator_file_successors: false,
            },
        )?;
        if let Some(child) = transitive
            .iter()
            .find(|child| graph.shares_node_with(&child.0))
        {
            return Ok(child.dupe());
        }
        Ok(Self(graph))
    }

    pub fn from_canonical_successors(
        occurrence: AnalysisDepsetOccurrence,
        order: DepsetOrder,
        depth: usize,
        successors: Vec<AnalysisDepsetInput>,
    ) -> Result<Self, AnalysisValueError> {
        if depth > MAX_DEPTH {
            return Err(DepsetError::DepthLimitExceeded {
                depth,
                max: MAX_DEPTH,
            }
            .into());
        }
        let mut element_type = AnalysisValueType::Empty;
        let mut graph_successors = Vec::with_capacity(successors.len());
        for successor in successors {
            match successor {
                AnalysisDepsetInput::Direct(value) => {
                    if !value.is_valid_depset_leaf() {
                        return Err(AnalysisValueError::InvalidDepsetLeaf {
                            value_type: value.value_type(),
                        });
                    }
                    merge_depset_type(&mut element_type, value.value_type())?;
                    graph_successors.push(DepsetSuccessor::Direct(value));
                }
                AnalysisDepsetInput::Transitive(child) => {
                    if !order.compatible_with(child.order()) {
                        return Err(DepsetError::IncompatibleOrder {
                            parent: order,
                            child: child.order(),
                        }
                        .into());
                    }
                    merge_depset_type(&mut element_type, child.element_type())?;
                    graph_successors.push(DepsetSuccessor::Transitive(child.0));
                }
            }
        }
        if graph_successors.is_empty() {
            return Ok(Self::empty(order));
        }
        Ok(Self(Depset::try_from_canonical_successors(
            order,
            graph_successors,
            depth,
            AnalysisDepsetMetadata {
                occurrence,
                element_type,
                evaluator_file_successors: false,
            },
        )?))
    }

    pub fn from_dereferenced_child(
        occurrence: AnalysisDepsetOccurrence,
        order: DepsetOrder,
        child: &Self,
    ) -> Result<Self, AnalysisValueError> {
        if !order.compatible_with(child.order()) {
            return Err(DepsetError::IncompatibleOrder {
                parent: order,
                child: child.order(),
            }
            .into());
        }
        Ok(Self(Depset::rewrap(
            order,
            &child.0,
            AnalysisDepsetMetadata {
                occurrence,
                element_type: child.element_type(),
                evaluator_file_successors: false,
            },
        )))
    }

    /// Conservative checked construction peak for a local graph with the
    /// supplied total row/reference counts, before any input-array growth or
    /// guard clone. Existing leaf/external payloads are borrowed, not copied;
    /// their separate semantic retention audit remains required.
    pub fn local_graph_storage_upper_bound(nodes: usize, edges: usize) -> Option<usize> {
        let mut bytes =
            Depset::<AnalysisValue, AnalysisDepsetMetadata>::dense_graph_storage_upper_bound(
                nodes, edges,
            )?;
        for array in [
            crate::depset::storage_forecast::vector_peak::<AnalysisDepsetGraphNode>(nodes)?,
            crate::depset::storage_forecast::input_edges_peak::<AnalysisDepsetGraphInput>(
                nodes, edges,
            )?,
            crate::depset::storage_forecast::vector_peak::<AnalysisValueType>(nodes)?,
            crate::depset::storage_forecast::vector_peak::<DepsetOrder>(nodes)?,
            crate::depset::storage_forecast::vector_peak::<Self>(nodes)?,
        ] {
            bytes = bytes.checked_add(array)?;
        }
        Some(bytes)
    }

    pub fn from_local_graph(
        inputs: Vec<AnalysisDepsetGraphNode>,
    ) -> Result<Vec<Self>, AnalysisValueError> {
        let mut element_types = Vec::with_capacity(inputs.len());
        let mut orders = Vec::with_capacity(inputs.len());
        let mut dense: Vec<DenseDepsetNodeInput<AnalysisValue, AnalysisDepsetMetadata>> =
            Vec::with_capacity(inputs.len());
        for input in inputs {
            if input.depth > MAX_DEPTH {
                return Err(DepsetError::DepthLimitExceeded {
                    depth: input.depth,
                    max: MAX_DEPTH,
                }
                .into());
            }
            let mut evaluator_file_successors = input.evaluator_file_successors;
            let (element_type, row) = match input.row {
                AnalysisDepsetGraphRow::Successors(successors) => {
                    let mut element_type = AnalysisValueType::Empty;
                    let mut dense_successors = Vec::with_capacity(successors.len());
                    for successor in successors {
                        match successor {
                            AnalysisDepsetGraphInput::Direct(value) => {
                                if !value.is_valid_depset_leaf() {
                                    return Err(AnalysisValueError::InvalidDepsetLeaf {
                                        value_type: value.value_type(),
                                    });
                                }
                                merge_depset_type(&mut element_type, value.value_type())?;
                                if evaluator_file_successors {
                                    evaluator_file_successors = value.original_origin().is_none()
                                        && match value.kind() {
                                            AnalysisValueKind::Artifact(
                                                AnalysisArtifact::Source(_),
                                            ) => true,
                                            AnalysisValueKind::Artifact(
                                                AnalysisArtifact::Derived { output, .. },
                                            ) => output.kind() == crate::ActionOutputKind::File,
                                            _ => false,
                                        };
                                }
                                dense_successors.push(DenseDepsetInput::Direct(value));
                            }
                            AnalysisDepsetGraphInput::Local(node) => {
                                let Some(child_type) = element_types.get(node).copied() else {
                                    return Err(DepsetError::InvalidLocalReference {
                                        node,
                                        available: element_types.len(),
                                    }
                                    .into());
                                };
                                let child_order = orders[node];
                                if !input.order.compatible_with(child_order) {
                                    return Err(DepsetError::IncompatibleOrder {
                                        parent: input.order,
                                        child: child_order,
                                    }
                                    .into());
                                }
                                merge_depset_type(&mut element_type, child_type)?;
                                evaluator_file_successors &=
                                    dense[node].metadata.evaluator_file_successors;
                                let node = u32::try_from(node).map_err(|_| {
                                    DepsetError::StorageLimitExceeded {
                                        kind: "node",
                                        count: node,
                                    }
                                })?;
                                dense_successors.push(DenseDepsetInput::Local(node));
                            }
                            AnalysisDepsetGraphInput::External(child) => {
                                if !input.order.compatible_with(child.order()) {
                                    return Err(DepsetError::IncompatibleOrder {
                                        parent: input.order,
                                        child: child.order(),
                                    }
                                    .into());
                                }
                                merge_depset_type(&mut element_type, child.element_type())?;
                                evaluator_file_successors &= child.has_evaluator_file_successors();
                                dense_successors.push(DenseDepsetInput::External(child.0));
                            }
                        }
                    }
                    (
                        element_type,
                        DenseDepsetRowSource::Successors(dense_successors),
                    )
                }
                AnalysisDepsetGraphRow::Local(node) => {
                    evaluator_file_successors = false;
                    let Some(element_type) = element_types.get(node).copied() else {
                        return Err(DepsetError::InvalidLocalReference {
                            node,
                            available: element_types.len(),
                        }
                        .into());
                    };
                    let child_order = orders[node];
                    if !input.order.compatible_with(child_order) {
                        return Err(DepsetError::IncompatibleOrder {
                            parent: input.order,
                            child: child_order,
                        }
                        .into());
                    }
                    let node =
                        u32::try_from(node).map_err(|_| DepsetError::StorageLimitExceeded {
                            kind: "node",
                            count: node,
                        })?;
                    (element_type, DenseDepsetRowSource::Local(node))
                }
                AnalysisDepsetGraphRow::External(child) => {
                    evaluator_file_successors = false;
                    if !input.order.compatible_with(child.order()) {
                        return Err(DepsetError::IncompatibleOrder {
                            parent: input.order,
                            child: child.order(),
                        }
                        .into());
                    }
                    (
                        child.element_type(),
                        DenseDepsetRowSource::External(child.0),
                    )
                }
            };
            element_types.push(element_type);
            orders.push(input.order);
            dense.push(DenseDepsetNodeInput {
                order: input.order,
                row,
                depth: input.depth,
                metadata: AnalysisDepsetMetadata {
                    occurrence: input.occurrence,
                    element_type,
                    evaluator_file_successors: evaluator_file_successors
                        && element_type == AnalysisValueType::Artifact,
                },
            });
        }
        Ok(Depset::from_dense_nodes(dense)?
            .into_iter()
            .map(Self)
            .collect())
    }

    pub fn order(&self) -> DepsetOrder {
        self.0.order()
    }

    pub fn element_type(&self) -> AnalysisValueType {
        self.0.metadata().element_type
    }

    pub(crate) fn has_evaluator_file_successors(&self) -> bool {
        self.0.metadata().evaluator_file_successors
    }

    pub fn successors(&self) -> impl ExactSizeIterator<Item = AnalysisDepsetSuccessor<'_>> {
        self.0.successors().map(|successor| match successor {
            DepsetSuccessor::Direct(value) => AnalysisDepsetSuccessor::Direct(value),
            DepsetSuccessor::Transitive(child) => {
                AnalysisDepsetSuccessor::Transitive(AnalysisDepset(child))
            }
        })
    }

    /// Whether the canonical row uses a dense interval of direct leaf slots.
    /// Other store layouts may also contain direct-only rows.
    #[doc(hidden)]
    pub fn has_implicit_direct_successors(&self) -> bool {
        self.0.has_implicit_direct_successors()
    }

    /// The dense row has no transitive slots and every leaf is an
    /// unoriginated native source or regular derived File.
    #[doc(hidden)]
    pub fn has_certified_direct_file_leaves(&self) -> bool {
        self.has_evaluator_file_successors() && self.has_implicit_direct_successors()
    }

    /// Borrow transitive successors in original order, using one cursor per
    /// existing interleaved mask block. The producer certified the skipped
    /// direct slots as native Files. Starting a block reads its mask.
    #[doc(hidden)]
    pub fn certified_file_child_blocks(
        &self,
    ) -> Option<impl Iterator<Item = impl Iterator<Item = Self> + '_> + '_> {
        if !self.has_evaluator_file_successors() {
            return None;
        }
        let blocks = self.0.interleaved_external_blocks()?;
        Some(blocks.map(|block| block.map(Self)))
    }

    pub fn depth(&self) -> usize {
        self.0.depth()
    }

    pub fn is_empty(&self) -> bool {
        self.element_type() == AnalysisValueType::Empty
    }

    pub fn to_list(&self) -> Vec<AnalysisValue> {
        self.0.to_list()
    }

    /// Flatten checked DefaultInfo files under a caller-owned scratch budget.
    #[doc(hidden)]
    pub fn to_list_charged<E>(
        &self,
        charge: impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<Vec<AnalysisValue>, crate::depset::DepsetTraversalError<E>> {
        self.to_list_charged_with_capacity(0, charge)
    }

    /// Reserve for an expected number of distinct members on the first
    /// insertion. The hint is charged and never limits or proves membership.
    #[doc(hidden)]
    pub fn to_list_charged_with_capacity<E>(
        &self,
        expected: usize,
        charge: impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<Vec<AnalysisValue>, crate::depset::DepsetTraversalError<E>> {
        crate::depset::traverse_depset_bounded_with_capacity(
            &self.0,
            expected,
            charge,
            |value| Ok(fxhash::hash64(value)),
            |a, b| Ok(a == b),
        )
    }

    pub(crate) fn visit_borrowed_members<B, E>(
        &self,
        budget: &mut B,
        charge: impl FnMut(&mut B, usize, usize) -> Result<(), E>,
        visit: impl FnMut(&mut B, &AnalysisValue) -> Result<(), E>,
    ) -> Result<(), crate::depset::DepsetTraversalError<E>> {
        crate::depset::visit_borrowed_members(&self.0, budget, charge, visit)
    }

    pub(crate) fn visit_borrowed_members_after_root_visit<B, E>(
        &self,
        budget: &mut B,
        charge: impl FnMut(&mut B, usize, usize) -> Result<(), E>,
        visit: impl FnMut(&mut B, &AnalysisValue) -> Result<(), E>,
    ) -> Result<(), crate::depset::DepsetTraversalError<E>> {
        crate::depset::visit_borrowed_members_after_root_visit(&self.0, budget, charge, visit)
    }

    pub(crate) fn visit<E>(
        &self,
        visitor: impl FnMut(&AnalysisValue) -> Result<(), E>,
    ) -> Result<(), E> {
        self.0.visit(visitor)
    }

    pub fn singleton_value(&self) -> Option<&AnalysisValue> {
        self.0.direct_singleton()
    }

    pub fn shares_occurrence_with(&self, other: &Self) -> bool {
        self.0
            .metadata()
            .occurrence
            .shares_with(&other.0.metadata().occurrence)
    }

    pub fn shares_successors_with(&self, other: &Self) -> bool {
        self.0.shares_successors_with(&other.0)
    }

    pub fn shares_store_with(&self, other: &Self) -> bool {
        self.0.shares_store_with(&other.0)
    }

    /// Bytes owned by this node's immutable store. All roots of a local
    /// graph share that store. Referenced stores and leaf payloads are separate.
    pub fn local_store_bytes(&self) -> usize {
        self.0.local_store_bytes()
    }

    pub(crate) fn shares_node_with(&self, other: &Self) -> bool {
        self.0.shares_node_with(&other.0)
    }

    pub(crate) fn storage_identity(&self) -> usize {
        self.0.node_key().0
    }

    pub(crate) fn file_body_visits(&self) -> u32 {
        self.0.file_body_visits()
    }

    pub(crate) fn file_store_backing(&self, visits: u32) -> crate::depset::FileStoreBacking {
        self.0.file_store_backing(visits)
    }

    pub(crate) fn prepared_file_store_ordinal(&self, visits: u8) -> Option<NonZeroU32> {
        self.0.prepared_file_store_ordinal(visits)
    }

    pub(crate) fn inline_leaf(&self) -> Option<&AnalysisValue> {
        self.0.inline_leaf()
    }

    pub(crate) fn inline_leaf_storage(
        &self,
    ) -> Option<(&AnalysisValue, crate::DepsetStorageCharge)> {
        self.0.inline_leaf_storage()
    }

    pub(crate) fn local_leaves(&self) -> &[AnalysisValue] {
        self.0.local_leaves()
    }

    pub(crate) fn certify_file_body_visits(&self, visits: u32) -> bool {
        self.0.certify_file_body_visits(visits)
    }

    pub(crate) fn visit_storage_bounded<'a, E>(
        &'a self,
        mut visitor: impl FnMut(crate::DepsetStorageEvent<'a, AnalysisValue, ()>) -> Result<(), E>,
    ) -> Result<(), E> {
        self.visit_storage_accounted(|event| visitor(event.into_event()))
    }

    pub(crate) fn visit_storage_accounted<'a, E>(
        &'a self,
        mut visitor: impl FnMut(
            crate::depset::AccountedStorageEvent<'a, AnalysisValue, ()>,
        ) -> Result<(), E>,
    ) -> Result<(), E> {
        use crate::depset::AccountedStorageEvent as Event;

        self.0.visit_storage_accounted(|event| {
            visitor(match event {
                Event::Charge {
                    retained,
                    extra_work,
                } => Event::Charge {
                    retained,
                    extra_work,
                },
                Event::Node { depth, .. } => Event::Node {
                    metadata: &(),
                    depth,
                },
                Event::Value { value, depth } => Event::Value { value, depth },
            })
        })
    }
    pub fn storage_stats(&self) -> DepsetStorageStats {
        self.0.storage_stats()
    }

    pub fn occurrence(&self) -> AnalysisDepsetOccurrence {
        self.0.metadata().occurrence.dupe()
    }

    #[doc(hidden)]
    pub fn node_identity(&self) -> AnalysisDepsetNodeIdentity {
        AnalysisDepsetNodeIdentity(self.dupe())
    }

    /// Physical node key for phase-only memos retaining this depset as a guard.
    pub(crate) fn pointer(&self) -> (usize, u32) {
        self.0.node_key()
    }

    pub(crate) fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        let mut stack = vec![(self.dupe(), other.dupe())];
        while let Some((left_depset, right_depset)) = stack.pop() {
            if !state.enter_depset_occurrence_pair(
                left_depset.occurrence().publication_pointer(),
                right_depset.occurrence().publication_pointer(),
            ) {
                return false;
            }
            let left_pointer = left_depset.pointer();
            let right_pointer = right_depset.pointer();
            if let Some(previous) = state.left_depsets.get(&left_pointer) {
                if *previous != right_pointer {
                    return false;
                }
                continue;
            }
            if let Some(previous) = state.right_depsets.get(&right_pointer) {
                if *previous != left_pointer {
                    return false;
                }
                continue;
            }
            state.left_depsets.insert(left_pointer, right_pointer);
            state.right_depsets.insert(right_pointer, left_pointer);

            if left_depset.order() != right_depset.order()
                || left_depset.element_type() != right_depset.element_type()
            {
                return false;
            }
            let mut left = left_depset.successors();
            let mut right = right_depset.successors();
            loop {
                match (left.next(), right.next()) {
                    (None, None) => break,
                    (
                        Some(AnalysisDepsetSuccessor::Direct(left)),
                        Some(AnalysisDepsetSuccessor::Direct(right)),
                    ) if left.publication_eq_with(right, state) => {}
                    (
                        Some(AnalysisDepsetSuccessor::Transitive(left)),
                        Some(AnalysisDepsetSuccessor::Transitive(right)),
                    ) => stack.push((left, right)),
                    _ => return false,
                }
            }
        }
        true
    }
}

impl PartialEq for AnalysisDepset {
    fn eq(&self, other: &Self) -> bool {
        self.shares_occurrence_with(other)
    }
}

impl Eq for AnalysisDepset {}

impl Hash for AnalysisDepset {
    fn hash<H: Hasher>(&self, state: &mut H) {
        if self.is_empty() {
            0u8.hash(state);
            self.order().hash(state);
        } else {
            1u8.hash(state);
            self.0.metadata().occurrence.pointer().hash(state);
        }
    }
}

fn merge_depset_type(
    current: &mut AnalysisValueType,
    candidate: AnalysisValueType,
) -> Result<(), AnalysisValueError> {
    if *current == AnalysisValueType::Empty {
        *current = candidate;
    } else if *current != candidate {
        return Err(AnalysisValueError::HeterogeneousDepset {
            existing: *current,
            candidate,
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Dupe, Allocative)]
pub struct AnalysisValue(Arc<AnalysisValueData>);

/// Allocates exact backing ordinals for native source Files in one workspace.
/// An ordinal is minted with its AnalysisValue allocation and cloned with it.
#[derive(Debug)]
pub struct SourceArtifactOrdinals {
    scope: Option<NonZeroU32>,
    lanes: [AtomicU32; SOURCE_ORDINAL_LANES],
}

const SOURCE_ORDINAL_LANE_BITS: u32 = 6;
const SOURCE_ORDINAL_LANES: usize = 1 << SOURCE_ORDINAL_LANE_BITS;
const SOURCE_ORDINAL_OFFSET_BITS: u32 = u32::BITS - SOURCE_ORDINAL_LANE_BITS;

impl Default for SourceArtifactOrdinals {
    fn default() -> Self {
        use std::sync::atomic::Ordering::Relaxed;

        // Sealed values may outlive their workspace. Never recycle a scope
        // number while any allocation from that scope could still be live.
        static NEXT_SCOPE: AtomicU32 = AtomicU32::new(1);
        let scope = NEXT_SCOPE
            .fetch_update(Relaxed, Relaxed, |next| next.checked_add(1))
            .ok()
            .and_then(NonZeroU32::new);
        Self {
            scope,
            lanes: [const { AtomicU32::new(0) }; SOURCE_ORDINAL_LANES],
        }
    }
}

impl SourceArtifactOrdinals {
    fn allocate(&self, label: &CanonicalLabel) -> Option<NonZeroU64> {
        use std::sync::atomic::Ordering::Relaxed;

        let scope = u64::from(self.scope?.get());
        // Independent packages often allocate Files in parallel. Keep each
        // package's ordinals close so its sealed proofs reuse whole words.
        let lane =
            (fxhash::hash64(label.package()) >> (u64::BITS - SOURCE_ORDINAL_LANE_BITS)) as usize;
        let offset = self.lanes[lane]
            .fetch_update(Relaxed, Relaxed, |next| {
                (next < 1 << SOURCE_ORDINAL_OFFSET_BITS).then(|| next + 1)
            })
            .ok()?;
        let ordinal = (lane as u32) << SOURCE_ORDINAL_OFFSET_BITS | offset;
        NonZeroU64::new(scope << u32::BITS | u64::from(ordinal))
    }
}

#[cfg(test)]
#[test]
fn interleaved_packages_can_keep_source_artifacts_in_separate_words() {
    let first = CanonicalLabel::parse("@@//first:file").unwrap();
    let probe = SourceArtifactOrdinals::default();
    let lane = |label: &CanonicalLabel| {
        (probe.allocate(label).unwrap().get() as u32 >> SOURCE_ORDINAL_OFFSET_BITS) as usize
    };
    let first_lane = lane(&first);
    let second = (0..SOURCE_ORDINAL_LANES)
        .map(|index| CanonicalLabel::parse(&format!("@@//other{index}:file")).unwrap())
        .find(|label| lane(label) != first_lane)
        .unwrap();

    let ordinals = SourceArtifactOrdinals::default();
    let base = ordinals.allocate(&first).unwrap().get();
    let other = ordinals.allocate(&second).unwrap().get();
    assert_ne!(base >> 6, other >> 6);
    for offset in 1..u64::from(u64::BITS) {
        assert_eq!(ordinals.allocate(&first).unwrap().get(), base + offset);
        assert_eq!(ordinals.allocate(&second).unwrap().get(), other + offset);
    }
    let limit = 1 << SOURCE_ORDINAL_OFFSET_BITS;
    ordinals.lanes[first_lane].store(limit - 1, std::sync::atomic::Ordering::Relaxed);
    assert!(ordinals.allocate(&first).is_some());
    assert!(ordinals.allocate(&first).is_none());
    assert!(ordinals.allocate(&second).is_some());
}

/// Owning allocation-identity key for transient Starlark value projection.
///
/// This key retains the native Arc to prevent address reuse while it is in a
/// phase-local map. Its hash is scratch identity only: never persist it, use it
/// as semantic result identity, or include it in action/cache fingerprints.
#[derive(Debug, Clone, Dupe, Allocative)]
pub struct AnalysisProjectionIdentity(AnalysisValue);

impl PartialEq for AnalysisProjectionIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.0.shares_storage_with(&other.0)
    }
}
impl Eq for AnalysisProjectionIdentity {}
impl Hash for AnalysisProjectionIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (Arc::as_ptr(&self.0.0) as usize).hash(state);
    }
}

#[derive(Debug, Allocative)]
enum AnalysisValueData {
    Runfiles(crate::RunfilesValue),
    Function(crate::PublishedFunctionSymbol),
    ProviderConstructor(crate::PublishedProviderConstructorSymbol),
    RawProviderConstructor(crate::PublishedRawProviderConstructorSymbol),
    Published {
        projected: AnalysisValue,
        original: crate::PublishedValueRef,
    },
    TemplateVariableInfo(crate::TemplateVariableInfo),
    RunEnvironmentInfo(crate::RunEnvironmentInfo),
    PackageSpecificationInfo(crate::PackageSpecificationInfo),
    CppFragment(crate::RetainedCppFragment),
    CcHeaderInfo(crate::CcHeaderInfo),
    CcToolchainFeatures(crate::cc_features::CcToolchainFeatures),
    CcFeatureConfiguration(crate::cc_features::CcFeatureConfiguration),
    CcToolchainVariables(crate::cc_variables::CcToolchainVariables),
    DottedVersion(crate::DottedVersion),
    None,
    Boolean(bool),
    Number(AnalysisNumber),
    String(CompactString),
    Label(CanonicalLabel),
    ConfiguredTarget(ConfiguredTargetValue),
    Artifact(AnalysisArtifact, Option<NonZeroU64>),
    ArtifactRoot(crate::AnalysisArtifactRoot),
    List(Arc<[AnalysisValue]>),
    Tuple(Arc<[AnalysisValue]>),
    Dictionary(Arc<[(AnalysisValue, AnalysisValue)]>),
    Struct(SmallMap<CompactString, AnalysisValue>),
    Provider(ProviderOccurrence),
    Depset(AnalysisDepset),
}

#[derive(Debug, Clone, Copy)]
pub enum AnalysisValueKind<'a> {
    Runfiles(&'a crate::RunfilesValue),
    Function(&'a crate::PublishedFunctionSymbol),
    ProviderConstructor(&'a crate::PublishedProviderConstructorSymbol),
    RawProviderConstructor(&'a crate::PublishedRawProviderConstructorSymbol),
    TemplateVariableInfo(&'a crate::TemplateVariableInfo),
    RunEnvironmentInfo(&'a crate::RunEnvironmentInfo),
    PackageSpecificationInfo(&'a crate::PackageSpecificationInfo),
    CppFragment(&'a crate::RetainedCppFragment),
    CcHeaderInfo(&'a crate::CcHeaderInfo),
    CcToolchainFeatures(&'a crate::cc_features::CcToolchainFeatures),
    CcFeatureConfiguration(&'a crate::cc_features::CcFeatureConfiguration),
    CcToolchainVariables(&'a crate::cc_variables::CcToolchainVariables),
    DottedVersion(&'a crate::DottedVersion),
    None,
    Boolean(bool),
    Number(&'a AnalysisNumber),
    String(&'a str),
    Label(&'a CanonicalLabel),
    ConfiguredTarget(&'a ConfiguredTargetValue),
    Artifact(&'a AnalysisArtifact),
    ArtifactRoot(&'a crate::AnalysisArtifactRoot),
    List(&'a [AnalysisValue]),
    Tuple(&'a [AnalysisValue]),
    Dictionary(&'a [(AnalysisValue, AnalysisValue)]),
    Struct(&'a SmallMap<CompactString, AnalysisValue>),
    Provider(&'a ProviderOccurrence),
    Depset(&'a AnalysisDepset),
}

impl AnalysisValue {
    fn new(value: AnalysisValueData) -> Self {
        Self(Arc::new(value))
    }

    pub fn runfiles(value: crate::RetainedRunfiles, occurrence: crate::RunfilesOccurrence) -> Self {
        Self::from_runfiles(crate::RunfilesValue::new(value, occurrence))
    }
    pub fn from_runfiles(value: crate::RunfilesValue) -> Self {
        Self::new(AnalysisValueData::Runfiles(value))
    }
    pub fn function_symbol(symbol: crate::PublishedFunctionSymbol) -> Self {
        Self::new(AnalysisValueData::Function(symbol))
    }
    pub fn provider_constructor_symbol(symbol: crate::PublishedProviderConstructorSymbol) -> Self {
        Self::new(AnalysisValueData::ProviderConstructor(symbol))
    }
    pub fn raw_provider_constructor_symbol(
        id: crate::PublishedRawProviderConstructorSymbol,
    ) -> Self {
        Self::new(AnalysisValueData::RawProviderConstructor(id))
    }
    pub fn original_origin(&self) -> Option<&crate::PublishedValueRef> {
        match self.0.as_ref() {
            AnalysisValueData::Published { original, .. } => Some(original),
            AnalysisValueData::Provider(p) => p.original_origin(),
            _ => None,
        }
    }
    pub fn with_original_origin(
        projected: Self,
        original: crate::PublishedValueRef,
    ) -> Result<Self, crate::PublishedValueError> {
        if let Some(prior) = projected.original_origin() {
            if prior.same_original(&original) {
                return Ok(projected);
            }
            return Err(crate::PublishedValueError::Invalid(
                "conflicting projection origin",
            ));
        }
        crate::published_value::projection::validate_value(&projected, &original)?;
        if let AnalysisValueKind::Provider(p) = projected.kind() {
            return Ok(Self::provider(ProviderOccurrence::with_original_origin(
                p.clone(),
                original,
            )?));
        }
        Ok(Self::new(AnalysisValueData::Published {
            projected,
            original,
        }))
    }

    /// Reconstruct a target from its sealed provider rows and exact projected occurrences.
    #[doc(hidden)]
    pub fn project_exact_target<E>(
        original: crate::PublishedValueRef,
        source_identity: Option<AnalysisTargetIdentity>,
        mut project_occurrence: impl FnMut(&crate::PublishedValueRef) -> Result<ProviderOccurrence, E>,
    ) -> Result<Self, PublishedTargetProjectionError<E>> {
        use PublishedTargetProjectionError as Error;

        use crate::ProviderValue;
        use crate::published_value::PublishedNode;
        use crate::published_value::PublishedTargetIdentityRef;
        use crate::published_value::PublishedTargetProvider;

        let invalid = |reason| Error::Value(crate::PublishedValueError::Invalid(reason));
        if original.original_slot().is_none() {
            return Err(invalid("projection type/origin"));
        }
        let arena = original.arena();
        let (identity, providers) = match original.node() {
            PublishedNode::ConfiguredTarget {
                identity,
                providers,
            } => {
                let mut values = Vec::with_capacity(providers.len());
                for provider in &**providers {
                    values.push(match provider {
                        PublishedTargetProvider::Native { provider, .. } => {
                            provider.value().clone()
                        }
                        PublishedTargetProvider::FileDefault(default) => {
                            default.project(arena).map_err(Error::Value)?
                        }
                        PublishedTargetProvider::Occurrence(edge) => {
                            let expected = arena.resolve(*edge).map_err(Error::Value)?;
                            let occurrence = project_occurrence(&expected).map_err(Error::Child)?;
                            if occurrence
                                .original_origin()
                                .is_none_or(|actual| !actual.same_original(&expected))
                            {
                                return Err(invalid("target occurrence origin"));
                            }
                            ProviderValue::Occurrence(occurrence)
                        }
                    });
                }
                (identity.clone(), values)
            }
            PublishedNode::FileTarget(target) => {
                let identity = match target.identity(arena).map_err(Error::Value)? {
                    PublishedTargetIdentityRef::Full(identity) => identity.clone(),
                    PublishedTargetIdentityRef::SourceFile(label) => source_identity
                        .filter(|identity| {
                            identity.repr_kind() == AnalysisTargetReprKind::SourceFile
                                && identity.label() == label
                        })
                        .ok_or_else(|| invalid("target projection"))?,
                };
                (
                    identity,
                    vec![target.project_default(arena).map_err(Error::Value)?],
                )
            }
            _ => return Err(invalid("target projection")),
        };
        let providers = ProviderCollection::new(providers).map_err(Error::Providers)?;
        Ok(Self::new(AnalysisValueData::Published {
            projected: Self::configured_target(ConfiguredTargetValue::new(identity, providers)),
            original,
        }))
    }

    /// Validate the actual depset while charging its temporary scratch to the caller.
    #[doc(hidden)]
    pub fn with_depset_original_origin_budgeted(
        depset: AnalysisDepset,
        original: crate::PublishedValueRef,
        reserve: impl FnMut(usize) -> Result<(), crate::PublishedValueError>,
    ) -> Result<Self, crate::PublishedValueError> {
        if original.original_slot().is_none() || original.value_type() != AnalysisValueType::Depset
        {
            return Err(crate::PublishedValueError::Invalid(
                "projection type/origin",
            ));
        }
        original.validate_depset_projection(&depset, reserve)?;
        Ok(Self::new(AnalysisValueData::Published {
            projected: Self::depset(depset),
            original,
        }))
    }
    pub(crate) fn projected(&self) -> &Self {
        match self.0.as_ref() {
            AnalysisValueData::Published { projected, .. } => projected,
            _ => self,
        }
    }

    pub(crate) fn projected_string_capacity(&self) -> Option<usize> {
        match self.projected().0.as_ref() {
            AnalysisValueData::String(value) => Some(value.capacity()),
            _ => None,
        }
    }

    pub fn package_specification_info(info: crate::PackageSpecificationInfo) -> Self {
        Self::new(AnalysisValueData::PackageSpecificationInfo(info))
    }

    pub fn run_environment_info(info: crate::RunEnvironmentInfo) -> Self {
        Self::new(AnalysisValueData::RunEnvironmentInfo(info))
    }

    pub fn template_variable_info(info: crate::TemplateVariableInfo) -> Self {
        Self::new(AnalysisValueData::TemplateVariableInfo(info))
    }

    pub fn cc_header_info(info: crate::CcHeaderInfo) -> Self {
        Self::new(AnalysisValueData::CcHeaderInfo(info))
    }

    pub fn cpp_fragment(value: crate::RetainedCppFragment) -> Self {
        Self::new(AnalysisValueData::CppFragment(value))
    }

    pub fn cc_toolchain_features(value: crate::cc_features::CcToolchainFeatures) -> Self {
        Self::new(AnalysisValueData::CcToolchainFeatures(value))
    }

    pub fn cc_feature_configuration(value: crate::cc_features::CcFeatureConfiguration) -> Self {
        Self::new(AnalysisValueData::CcFeatureConfiguration(value))
    }

    pub fn cc_toolchain_variables(value: crate::cc_variables::CcToolchainVariables) -> Self {
        Self::new(AnalysisValueData::CcToolchainVariables(value))
    }

    pub fn dotted_version(value: crate::DottedVersion) -> Self {
        Self::new(AnalysisValueData::DottedVersion(value))
    }

    pub fn none() -> Self {
        Self::new(AnalysisValueData::None)
    }

    pub fn boolean(value: bool) -> Self {
        Self::new(AnalysisValueData::Boolean(value))
    }

    pub fn integer(value: i64) -> Self {
        Self::new(AnalysisValueData::Number(AnalysisNumber::integer(value)))
    }

    pub fn integer_from_magnitude(negative: bool, magnitude: impl AsRef<[u8]>) -> Self {
        Self::new(AnalysisValueData::Number(
            AnalysisNumber::integer_from_magnitude(negative, magnitude),
        ))
    }

    pub fn float(value: f64) -> Self {
        Self::new(AnalysisValueData::Number(AnalysisNumber::float(value)))
    }

    pub fn string(value: impl Into<CompactString>) -> Self {
        Self::new(AnalysisValueData::String(value.into()))
    }

    pub fn label(value: CanonicalLabel) -> Self {
        Self::new(AnalysisValueData::Label(value))
    }

    pub fn configured_target(value: ConfiguredTargetValue) -> Self {
        Self::new(AnalysisValueData::ConfiguredTarget(value))
    }

    pub fn artifact(value: AnalysisArtifact) -> Self {
        let ordinal = if matches!(value, AnalysisArtifact::Derived { .. }) {
            use std::sync::atomic::Ordering::Relaxed;

            // An output can appear in independently allocated native values.
            // Each value gets its own ordinal, and exhaustion never reuses one.
            static NEXT_DERIVED_ARTIFACT: AtomicU32 = AtomicU32::new(1);
            NEXT_DERIVED_ARTIFACT
                .fetch_update(Relaxed, Relaxed, |next| next.checked_add(1))
                .ok()
                .and_then(|ordinal| NonZeroU64::new(u64::from(ordinal)))
        } else {
            None
        };
        Self::new(AnalysisValueData::Artifact(value, ordinal))
    }

    pub(crate) fn native_source_artifact(
        label: CanonicalLabel,
        ordinals: Option<&SourceArtifactOrdinals>,
    ) -> Self {
        let ordinal = ordinals.and_then(|ordinals| ordinals.allocate(&label));
        Self::new(AnalysisValueData::Artifact(
            AnalysisArtifact::Source(label),
            ordinal,
        ))
    }

    pub(crate) fn source_artifact_ordinal(&self) -> Option<(usize, u32)> {
        match self.0.as_ref() {
            AnalysisValueData::Artifact(AnalysisArtifact::Source(_), Some(slot)) => {
                Some(((slot.get() >> u32::BITS) as usize, slot.get() as u32))
            }
            _ => None,
        }
    }

    pub(crate) fn derived_artifact_ordinal(&self) -> Option<u32> {
        match self.0.as_ref() {
            AnalysisValueData::Artifact(AnalysisArtifact::Derived { .. }, Some(slot)) => {
                Some(slot.get() as u32)
            }
            _ => None,
        }
    }

    /// Fixed allocation for an owned artifact, excluding any cloned text.
    pub fn artifact_storage_bytes() -> usize {
        arc_allocation_bytes::<AnalysisValueData>()
    }

    pub(crate) fn source_artifact_backing(&self) -> Option<(usize, &CanonicalLabel)> {
        match self.0.as_ref() {
            AnalysisValueData::Artifact(AnalysisArtifact::Source(label), _) => {
                Some((Arc::as_ptr(&self.0) as usize, label))
            }
            _ => None,
        }
    }

    pub fn artifact_root(value: crate::AnalysisArtifactRoot) -> Self {
        Self::new(AnalysisValueData::ArtifactRoot(value))
    }

    pub fn list(values: impl Into<Arc<[AnalysisValue]>>) -> Self {
        Self::new(AnalysisValueData::List(values.into()))
    }

    pub fn tuple(values: impl Into<Arc<[AnalysisValue]>>) -> Self {
        Self::new(AnalysisValueData::Tuple(values.into()))
    }

    pub fn dictionary(
        values: impl IntoIterator<Item = (AnalysisValue, AnalysisValue)>,
    ) -> Result<Self, AnalysisValueError> {
        let mut entries = SmallMap::new();
        for (key, value) in values {
            if !key.is_starlark_hashable() {
                return Err(AnalysisValueError::UnhashableDictionaryKey {
                    value_type: key.value_type(),
                });
            }
            if entries.insert(key, value).is_some() {
                return Err(AnalysisValueError::DuplicateDictionaryKey);
            }
        }
        Ok(Self::new(AnalysisValueData::Dictionary(
            entries.into_iter().collect::<Vec<_>>().into(),
        )))
    }

    pub fn strukt(
        fields: impl IntoIterator<Item = (impl Into<CompactString>, AnalysisValue)>,
    ) -> Self {
        let mut fields = fields
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect::<SmallMap<_, _>>();
        fields.sort_keys();
        Self::new(AnalysisValueData::Struct(fields))
    }

    pub fn provider(value: ProviderOccurrence) -> Self {
        Self::new(AnalysisValueData::Provider(value))
    }

    pub fn depset(value: AnalysisDepset) -> Self {
        Self::new(AnalysisValueData::Depset(value))
    }

    pub fn kind(&self) -> AnalysisValueKind<'_> {
        match self.0.as_ref() {
            AnalysisValueData::Runfiles(value) => AnalysisValueKind::Runfiles(value),
            AnalysisValueData::Published { projected, .. } => projected.kind(),
            AnalysisValueData::Function(v) => AnalysisValueKind::Function(v),
            AnalysisValueData::ProviderConstructor(v) => AnalysisValueKind::ProviderConstructor(v),
            AnalysisValueData::RawProviderConstructor(v) => {
                AnalysisValueKind::RawProviderConstructor(v)
            }
            AnalysisValueData::TemplateVariableInfo(info) => {
                AnalysisValueKind::TemplateVariableInfo(info)
            }
            AnalysisValueData::RunEnvironmentInfo(info) => {
                AnalysisValueKind::RunEnvironmentInfo(info)
            }
            AnalysisValueData::PackageSpecificationInfo(value) => {
                AnalysisValueKind::PackageSpecificationInfo(value)
            }
            AnalysisValueData::CppFragment(value) => AnalysisValueKind::CppFragment(value),
            AnalysisValueData::CcHeaderInfo(value) => AnalysisValueKind::CcHeaderInfo(value),
            AnalysisValueData::CcToolchainFeatures(value) => {
                AnalysisValueKind::CcToolchainFeatures(value)
            }
            AnalysisValueData::CcFeatureConfiguration(value) => {
                AnalysisValueKind::CcFeatureConfiguration(value)
            }
            AnalysisValueData::CcToolchainVariables(value) => {
                AnalysisValueKind::CcToolchainVariables(value)
            }
            AnalysisValueData::DottedVersion(value) => AnalysisValueKind::DottedVersion(value),
            AnalysisValueData::None => AnalysisValueKind::None,
            AnalysisValueData::Boolean(value) => AnalysisValueKind::Boolean(*value),
            AnalysisValueData::Number(value) => AnalysisValueKind::Number(value),
            AnalysisValueData::String(value) => AnalysisValueKind::String(value),
            AnalysisValueData::Label(value) => AnalysisValueKind::Label(value),
            AnalysisValueData::ConfiguredTarget(value) => {
                AnalysisValueKind::ConfiguredTarget(value)
            }
            AnalysisValueData::Artifact(value, _) => AnalysisValueKind::Artifact(value),
            AnalysisValueData::ArtifactRoot(value) => AnalysisValueKind::ArtifactRoot(value),
            AnalysisValueData::List(value) => AnalysisValueKind::List(value),
            AnalysisValueData::Tuple(value) => AnalysisValueKind::Tuple(value),
            AnalysisValueData::Dictionary(value) => AnalysisValueKind::Dictionary(value),
            AnalysisValueData::Struct(value) => AnalysisValueKind::Struct(value),
            AnalysisValueData::Provider(value) => AnalysisValueKind::Provider(value),
            AnalysisValueData::Depset(value) => AnalysisValueKind::Depset(value),
        }
    }

    pub fn value_type(&self) -> AnalysisValueType {
        match self.0.as_ref() {
            AnalysisValueData::Runfiles(_) => AnalysisValueType::Runfiles,
            AnalysisValueData::Published { projected, .. } => projected.value_type(),
            AnalysisValueData::Function(_) => AnalysisValueType::Function,
            AnalysisValueData::ProviderConstructor(_) => AnalysisValueType::ProviderConstructor,
            AnalysisValueData::RawProviderConstructor(_) => {
                AnalysisValueType::RawProviderConstructor
            }
            AnalysisValueData::TemplateVariableInfo(_) => AnalysisValueType::TemplateVariableInfo,
            AnalysisValueData::RunEnvironmentInfo(_) => AnalysisValueType::RunEnvironmentInfo,
            AnalysisValueData::PackageSpecificationInfo(_) => {
                AnalysisValueType::PackageSpecificationInfo
            }
            AnalysisValueData::CppFragment(_) => AnalysisValueType::CppFragment,
            AnalysisValueData::CcHeaderInfo(_) => AnalysisValueType::CcHeaderInfo,
            AnalysisValueData::CcToolchainFeatures(_) => AnalysisValueType::CcToolchainFeatures,
            AnalysisValueData::CcFeatureConfiguration(_) => {
                AnalysisValueType::CcFeatureConfiguration
            }
            AnalysisValueData::CcToolchainVariables(_) => AnalysisValueType::CcToolchainVariables,
            AnalysisValueData::DottedVersion(_) => AnalysisValueType::DottedVersion,
            AnalysisValueData::None => AnalysisValueType::None,
            AnalysisValueData::Boolean(_) => AnalysisValueType::Boolean,
            AnalysisValueData::Number(AnalysisNumber::Integer(_)) => AnalysisValueType::Integer,
            AnalysisValueData::Number(AnalysisNumber::Float(_)) => AnalysisValueType::Float,
            AnalysisValueData::String(_) => AnalysisValueType::String,
            AnalysisValueData::Label(_) => AnalysisValueType::Label,
            AnalysisValueData::ConfiguredTarget(_) => AnalysisValueType::ConfiguredTarget,
            AnalysisValueData::Artifact(..) => AnalysisValueType::Artifact,
            AnalysisValueData::ArtifactRoot(_) => AnalysisValueType::ArtifactRoot,
            AnalysisValueData::List(_) => AnalysisValueType::List,
            AnalysisValueData::Tuple(_) => AnalysisValueType::Tuple,
            AnalysisValueData::Dictionary(_) => AnalysisValueType::Dictionary,
            AnalysisValueData::Struct(_) => AnalysisValueType::Struct,
            AnalysisValueData::Provider(value) => value.value_type(),
            AnalysisValueData::Depset(_) => AnalysisValueType::Depset,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self.0.as_ref() {
            AnalysisValueData::Published { projected, .. } => projected.as_str(),
            AnalysisValueData::String(value) => Some(value.as_str()),
            _ => None,
        }
    }

    pub fn is_starlark_immutable(&self) -> bool {
        match self.0.as_ref() {
            AnalysisValueData::Runfiles(_) => true,
            AnalysisValueData::RawProviderConstructor(_) => false,
            AnalysisValueData::Published { projected, .. } => projected.is_starlark_immutable(),
            AnalysisValueData::CcToolchainVariables(value) => value.is_hashable(),
            // Bazel's native wrappers inherit isImmutable=false even though the
            // underlying Rust semantic payload is immutable and owned.
            AnalysisValueData::CcToolchainFeatures(_)
            | AnalysisValueData::CcFeatureConfiguration(_) => false,
            AnalysisValueData::Tuple(values) => values.iter().all(Self::is_starlark_immutable),
            AnalysisValueData::Struct(fields) => fields.values().all(Self::is_starlark_immutable),
            AnalysisValueData::Provider(value) => value.is_starlark_immutable(),
            _ => true,
        }
    }

    pub fn is_starlark_hashable(&self) -> bool {
        match self.0.as_ref() {
            AnalysisValueData::Runfiles(_) => true,
            AnalysisValueData::Published { projected, .. } => projected.is_starlark_hashable(),
            AnalysisValueData::RawProviderConstructor(_) => false,
            AnalysisValueData::CcToolchainVariables(value) => value.is_hashable(),
            AnalysisValueData::CcToolchainFeatures(_)
            | AnalysisValueData::CcFeatureConfiguration(_) => false,
            AnalysisValueData::List(_) | AnalysisValueData::Dictionary(_) => false,
            AnalysisValueData::Tuple(values) => values.iter().all(Self::is_starlark_hashable),
            AnalysisValueData::Struct(fields) => fields.values().all(Self::is_starlark_immutable),
            AnalysisValueData::Provider(value) => value.is_starlark_immutable(),
            _ => true,
        }
    }

    pub fn starlark_hash(&self) -> Result<u64, AnalysisValueError> {
        if !self.is_starlark_hashable() {
            return Err(AnalysisValueError::UnhashableDictionaryKey {
                value_type: self.value_type(),
            });
        }
        let mut hasher = StarlarkHasher::default();
        self.hash(&mut hasher);
        Ok(hasher.finish())
    }

    pub fn shares_storage_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.projected().0, &other.projected().0)
    }

    /// Address for comparing guarded native descriptors within publication.
    pub(crate) fn storage_address(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    #[doc(hidden)]
    pub const fn storage_allocation_bytes() -> usize {
        std::mem::size_of::<AnalysisValueData>() + 2 * std::mem::size_of::<usize>()
    }

    /// Retain a phase-local identity key for an ordinary native container.
    /// Shared keys allow materializers to restore aliases across publication
    /// roots. FrozenHeap may canonically intern empty lists and tuples; this
    /// key does not promise distinct frozen occurrences for such empty values.
    pub fn container_identity(&self) -> Option<AnalysisProjectionIdentity> {
        if let AnalysisValueData::Published { projected, .. } = self.0.as_ref() {
            return projected.container_identity();
        }
        matches!(
            self.0.as_ref(),
            AnalysisValueData::List(_)
                | AnalysisValueData::Tuple(_)
                | AnalysisValueData::Dictionary(_)
                | AnalysisValueData::Struct(_)
        )
        .then(|| AnalysisProjectionIdentity(self.dupe()))
    }

    /// Preserve backing aliases when ordinary native values enter one heap.
    /// Exact original roots have their own replay path.
    pub fn projection_identity(&self) -> Option<AnalysisProjectionIdentity> {
        if matches!(
            self.0.as_ref(),
            AnalysisValueData::Artifact(AnalysisArtifact::Source(_), _)
        ) {
            return Some(AnalysisProjectionIdentity(self.dupe()));
        }
        self.container_identity()
    }

    pub fn is_valid_depset_leaf(&self) -> bool {
        if let AnalysisValueData::Published { projected, .. } = self.0.as_ref() {
            return projected.is_valid_depset_leaf();
        }
        self.is_starlark_immutable()
            && !matches!(
                self.0.as_ref(),
                AnalysisValueData::List(_) | AnalysisValueData::Dictionary(_)
            )
    }

    pub fn publication_eq(&self, other: &Self) -> bool {
        self.publication_eq_with(other, &mut PublicationEqState::default())
    }

    pub(crate) fn publication_eq_with(&self, other: &Self, state: &mut PublicationEqState) -> bool {
        match (self.original_origin(), other.original_origin()) {
            (Some(left), Some(right)) => return left.publication_eq_with(right, state),
            (None, None) => {}
            _ => return false,
        }
        if matches!(
            self.0.as_ref(),
            AnalysisValueData::List(_)
                | AnalysisValueData::Tuple(_)
                | AnalysisValueData::Dictionary(_)
                | AnalysisValueData::Struct(_)
        ) && matches!(
            other.0.as_ref(),
            AnalysisValueData::List(_)
                | AnalysisValueData::Tuple(_)
                | AnalysisValueData::Dictionary(_)
                | AnalysisValueData::Struct(_)
        ) {
            let left = Arc::as_ptr(&self.0) as usize;
            let right = Arc::as_ptr(&other.0) as usize;
            if !PublicationEqState::enter_occurrence_pair(
                &mut state.left_native_containers,
                &mut state.right_native_containers,
                left,
                right,
            ) {
                return false;
            }
        }
        match (self.0.as_ref(), other.0.as_ref()) {
            (AnalysisValueData::DottedVersion(a), AnalysisValueData::DottedVersion(b)) => a == b,
            (AnalysisValueData::Runfiles(a), AnalysisValueData::Runfiles(b)) => {
                a.publication_eq_with(b, state)
            }
            (AnalysisValueData::Published { .. }, _) | (_, AnalysisValueData::Published { .. }) => {
                false
            }
            (AnalysisValueData::Function(a), AnalysisValueData::Function(b)) => a == b,
            (
                AnalysisValueData::ProviderConstructor(a),
                AnalysisValueData::ProviderConstructor(b),
            ) => a == b,
            (
                AnalysisValueData::RawProviderConstructor(a),
                AnalysisValueData::RawProviderConstructor(b),
            ) => a == b,
            (
                AnalysisValueData::RunEnvironmentInfo(left),
                AnalysisValueData::RunEnvironmentInfo(right),
            ) => left == right,
            (
                AnalysisValueData::TemplateVariableInfo(left),
                AnalysisValueData::TemplateVariableInfo(right),
            ) => left.publication_eq_with(right, state),
            (
                AnalysisValueData::PackageSpecificationInfo(left),
                AnalysisValueData::PackageSpecificationInfo(right),
            ) => left == right,
            (AnalysisValueData::CppFragment(left), AnalysisValueData::CppFragment(right)) => {
                left.publication_eq_with(right, state)
            }
            (
                AnalysisValueData::CcToolchainVariables(left),
                AnalysisValueData::CcToolchainVariables(right),
            ) => left.publication_eq_with(right, state),
            (AnalysisValueData::CcHeaderInfo(left), AnalysisValueData::CcHeaderInfo(right)) => {
                left.publication_eq_with(right, state)
            }
            (
                AnalysisValueData::CcToolchainFeatures(left),
                AnalysisValueData::CcToolchainFeatures(right),
            ) => {
                left.model() == right.model()
                    && state.enter_cc_feature_pair(
                        left.occurrence().pointer(),
                        right.occurrence().pointer(),
                    )
            }
            (
                AnalysisValueData::CcFeatureConfiguration(left),
                AnalysisValueData::CcFeatureConfiguration(right),
            ) => {
                left.model() == right.model()
                    && state.enter_cc_feature_pair(
                        left.occurrence().pointer(),
                        right.occurrence().pointer(),
                    )
            }
            (AnalysisValueData::None, AnalysisValueData::None) => true,
            (AnalysisValueData::Boolean(left), AnalysisValueData::Boolean(right)) => left == right,
            (AnalysisValueData::Number(left), AnalysisValueData::Number(right)) => {
                left.publication_eq(right)
            }
            (AnalysisValueData::String(left), AnalysisValueData::String(right)) => left == right,
            (AnalysisValueData::Label(left), AnalysisValueData::Label(right)) => left == right,
            (
                AnalysisValueData::ConfiguredTarget(left),
                AnalysisValueData::ConfiguredTarget(right),
            ) => {
                left.identity.publication_eq(&right.identity)
                    && left.providers.publication_eq_with(&right.providers, state)
            }
            (AnalysisValueData::Artifact(left, _), AnalysisValueData::Artifact(right, _)) => {
                left == right
            }
            (AnalysisValueData::ArtifactRoot(left), AnalysisValueData::ArtifactRoot(right)) => {
                left == right
            }
            (AnalysisValueData::List(left), AnalysisValueData::List(right))
            | (AnalysisValueData::Tuple(left), AnalysisValueData::Tuple(right)) => {
                publication_slice_eq(left, right, state)
            }
            (AnalysisValueData::Dictionary(left), AnalysisValueData::Dictionary(right)) => {
                left.len() == right.len()
                    && left.iter().zip(right.iter()).all(
                        |((left_key, left_value), (right_key, right_value))| {
                            left_key.publication_eq_with(right_key, state)
                                && left_value.publication_eq_with(right_value, state)
                        },
                    )
            }
            (AnalysisValueData::Struct(left), AnalysisValueData::Struct(right)) => {
                publication_fields_eq(left, right, state)
            }
            (AnalysisValueData::Provider(left), AnalysisValueData::Provider(right)) => {
                left.publication_eq_with(right, state)
            }
            (AnalysisValueData::Depset(left), AnalysisValueData::Depset(right)) => {
                left.publication_eq_with(right, state)
            }
            _ => false,
        }
    }
}

type DependencyValues<'a, T = ProviderCollection> = (&'a T, Option<&'a FilesToRunProvider>);

/// Compare the value roots of ordered dependency rows and other rule inputs
/// in one alias bijection. The caller checks the dependency keys and metadata.
#[doc(hidden)]
pub fn publication_eq_dependency_inputs<'a>(
    pairs: impl IntoIterator<Item = (DependencyValues<'a>, DependencyValues<'a>)>,
    remaining: (&AnalysisValue, &AnalysisValue),
) -> bool {
    publication_eq_dependency_inputs_with(pairs, remaining, ProviderCollection::publication_eq_with)
}

/// Compare the configured owner's retained equality witnesses in one alias state.
#[doc(hidden)]
pub fn publication_eq_owner_dependency_inputs<'a>(
    pairs: impl IntoIterator<
        Item = (
            DependencyValues<'a, crate::OwnerDependencyProviderWitnesses>,
            DependencyValues<'a, crate::OwnerDependencyProviderWitnesses>,
        ),
    >,
    remaining: (&AnalysisValue, &AnalysisValue),
) -> bool {
    publication_eq_dependency_inputs_with(
        pairs,
        remaining,
        crate::OwnerDependencyProviderWitnesses::publication_eq_with,
    )
}

fn publication_eq_dependency_inputs_with<'a, T: 'a>(
    pairs: impl IntoIterator<Item = (DependencyValues<'a, T>, DependencyValues<'a, T>)>,
    remaining: (&AnalysisValue, &AnalysisValue),
    providers_eq: impl Fn(&T, &T, &mut PublicationEqState) -> bool,
) -> bool {
    let mut state = PublicationEqState::default();
    pairs
        .into_iter()
        .all(|((left, left_run), (right, right_run))| {
            providers_eq(left, right, &mut state)
                && match (left_run, right_run) {
                    // The synthetic provider's files field uses the depset in
                    // this body. Its other fields project the same artifacts.
                    (Some(left), Some(right)) => left.publication_eq_with(right, &mut state),
                    (None, None) => true,
                    _ => false,
                }
        })
        && remaining.0.publication_eq_with(remaining.1, &mut state)
}

fn publication_slice_eq(
    left: &[AnalysisValue],
    right: &[AnalysisValue],
    state: &mut PublicationEqState,
) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| left.publication_eq_with(right, state))
}

fn publication_fields_eq(
    left: &SmallMap<CompactString, AnalysisValue>,
    right: &SmallMap<CompactString, AnalysisValue>,
    state: &mut PublicationEqState,
) -> bool {
    left.len() == right.len()
        && left.iter().all(|(name, value)| {
            right
                .get(name)
                .is_some_and(|right| value.publication_eq_with(right, state))
        })
}

impl PartialEq for AnalysisValue {
    fn eq(&self, other: &Self) -> bool {
        match (self.0.as_ref(), other.0.as_ref()) {
            (AnalysisValueData::DottedVersion(a), AnalysisValueData::DottedVersion(b)) => {
                a.normalized_cmp(b) == std::cmp::Ordering::Equal
            }
            (AnalysisValueData::Runfiles(a), AnalysisValueData::Runfiles(b)) => a == b,
            (AnalysisValueData::Published { projected, .. }, _) => projected == other.projected(),
            (_, AnalysisValueData::Published { projected, .. }) => self.projected() == projected,
            (AnalysisValueData::Function(a), AnalysisValueData::Function(b)) => a == b,
            (
                AnalysisValueData::ProviderConstructor(a),
                AnalysisValueData::ProviderConstructor(b),
            ) => a == b,
            (
                AnalysisValueData::RawProviderConstructor(a),
                AnalysisValueData::RawProviderConstructor(b),
            ) => a == b,
            (
                AnalysisValueData::RunEnvironmentInfo(left),
                AnalysisValueData::RunEnvironmentInfo(right),
            ) => left.field_eq(right),
            (
                AnalysisValueData::TemplateVariableInfo(left),
                AnalysisValueData::TemplateVariableInfo(right),
            ) => left == right,
            // NativeInfo excludes callable fields from equality: contains is
            // the only field. Hidden group semantics still participate above
            // in publication equality, including nested containers/depsets.
            (
                AnalysisValueData::PackageSpecificationInfo(_),
                AnalysisValueData::PackageSpecificationInfo(_),
            ) => true,
            (AnalysisValueData::CppFragment(left), AnalysisValueData::CppFragment(right)) => {
                left == right
            }
            (
                AnalysisValueData::CcToolchainVariables(left),
                AnalysisValueData::CcToolchainVariables(right),
            ) => left == right,
            (AnalysisValueData::CcHeaderInfo(left), AnalysisValueData::CcHeaderInfo(right)) => {
                left == right
            }
            (
                AnalysisValueData::CcToolchainFeatures(left),
                AnalysisValueData::CcToolchainFeatures(right),
            ) => left == right,
            (
                AnalysisValueData::CcFeatureConfiguration(left),
                AnalysisValueData::CcFeatureConfiguration(right),
            ) => left == right,
            (AnalysisValueData::None, AnalysisValueData::None) => true,
            (AnalysisValueData::Boolean(left), AnalysisValueData::Boolean(right)) => left == right,
            (AnalysisValueData::Number(left), AnalysisValueData::Number(right)) => left == right,
            (AnalysisValueData::String(left), AnalysisValueData::String(right)) => left == right,
            (AnalysisValueData::Label(left), AnalysisValueData::Label(right)) => left == right,
            (
                AnalysisValueData::ConfiguredTarget(left),
                AnalysisValueData::ConfiguredTarget(right),
            ) => left.identity == right.identity,
            (AnalysisValueData::Artifact(left, _), AnalysisValueData::Artifact(right, _)) => {
                left == right
            }
            (AnalysisValueData::ArtifactRoot(left), AnalysisValueData::ArtifactRoot(right)) => {
                left == right
            }
            (AnalysisValueData::List(left), AnalysisValueData::List(right))
            | (AnalysisValueData::Tuple(left), AnalysisValueData::Tuple(right)) => left == right,
            (AnalysisValueData::Dictionary(left), AnalysisValueData::Dictionary(right)) => {
                left.len() == right.len()
                    && left.iter().all(|(key, value)| {
                        right
                            .iter()
                            .find(|(candidate, _)| candidate == key)
                            .is_some_and(|(_, candidate)| candidate == value)
                    })
            }
            (AnalysisValueData::Struct(left), AnalysisValueData::Struct(right)) => left == right,
            (AnalysisValueData::Provider(left), AnalysisValueData::Provider(right)) => {
                left == right
            }
            (AnalysisValueData::Depset(left), AnalysisValueData::Depset(right)) => left == right,
            _ => false,
        }
    }
}

impl Eq for AnalysisValue {}

impl Hash for AnalysisValue {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self.0.as_ref() {
            AnalysisValueData::DottedVersion(value) => {
                28u8.hash(state);
                value.hash_normalized(state);
            }
            AnalysisValueData::Runfiles(_) => 27u8.hash(state),
            AnalysisValueData::Published { projected, .. } => projected.hash(state),
            AnalysisValueData::Function(value) => {
                24u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::ProviderConstructor(value) => {
                25u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::RawProviderConstructor(_) => {
                26u8.hash(state);
            }
            AnalysisValueData::RunEnvironmentInfo(info) => {
                23u8.hash(state);
                info.hash_fields(state);
            }
            AnalysisValueData::TemplateVariableInfo(info) => {
                21u8.hash(state);
                info.hash(state);
            }
            AnalysisValueData::PackageSpecificationInfo(_) => 20u8.hash(state),
            AnalysisValueData::ArtifactRoot(value) => {
                19u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::CppFragment(value) => {
                18u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::CcToolchainVariables(value) => {
                16u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::CcHeaderInfo(value) => {
                13u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::CcToolchainFeatures(value) => {
                14u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::CcFeatureConfiguration(value) => {
                15u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::None => 0u8.hash(state),
            AnalysisValueData::Boolean(value) => {
                1u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::Number(value) => {
                2u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::String(value) => {
                3u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::Label(value) => {
                4u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::ConfiguredTarget(value) => {
                5u8.hash(state);
                value.identity.hash(state);
            }
            AnalysisValueData::Artifact(value, _) => {
                6u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::List(value) => {
                7u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::Tuple(value) => {
                8u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::Dictionary(value) => {
                9u8.hash(state);
                hash_unordered_entries(value, state);
            }
            AnalysisValueData::Struct(value) => {
                10u8.hash(state);
                value.len().hash(state);
                for field in value {
                    field.hash(state);
                }
            }
            AnalysisValueData::Provider(value) => {
                11u8.hash(state);
                value.hash(state);
            }
            AnalysisValueData::Depset(value) => {
                12u8.hash(state);
                value.hash(state);
            }
        }
    }
}

fn hash_unordered_entries<H: Hasher>(entries: &[(AnalysisValue, AnalysisValue)], state: &mut H) {
    let mut xor = 0u64;
    let mut sum = 0u64;
    for entry in entries {
        let mut hasher = StarlarkHasher::default();
        entry.hash(&mut hasher);
        let hash = hasher.finish();
        xor ^= hash.rotate_left(17);
        sum = sum.wrapping_add(hash);
    }
    entries.len().hash(state);
    xor.hash(state);
    sum.hash(state);
}

#[derive(Default)]
pub(crate) struct PublicationEqState {
    left_runfiles_wrappers: fxhash::FxHashMap<usize, usize>,
    right_runfiles_wrappers: fxhash::FxHashMap<usize, usize>,
    left_raw_providers: FxHashMap<usize, usize>,
    right_raw_providers: FxHashMap<usize, usize>,
    left_depset_occurrences: FxHashMap<usize, usize>,
    right_depset_occurrences: FxHashMap<usize, usize>,
    left_native_containers: FxHashMap<usize, usize>,
    right_native_containers: FxHashMap<usize, usize>,
    pub(crate) callable_nodes: crate::published_value::OriginalComparison,
    left_template_variables: FxHashMap<usize, usize>,
    right_template_variables: FxHashMap<usize, usize>,
    left_cpp_fragments: FxHashMap<usize, usize>,
    right_cpp_fragments: FxHashMap<usize, usize>,
    left_cc_variables: FxHashMap<usize, usize>,
    right_cc_variables: FxHashMap<usize, usize>,
    left_cc_features: FxHashMap<usize, usize>,
    right_cc_features: FxHashMap<usize, usize>,
    left_header_infos: FxHashMap<usize, usize>,
    right_header_infos: FxHashMap<usize, usize>,
    left_depsets: FxHashMap<(usize, u32), (usize, u32)>,
    right_depsets: FxHashMap<(usize, u32), (usize, u32)>,
    left_runfiles_depsets: FxHashMap<(usize, u32), (usize, u32)>,
    right_runfiles_depsets: FxHashMap<(usize, u32), (usize, u32)>,
}

impl PublicationEqState {
    pub(crate) fn enter_runfiles_wrapper_pair(&mut self, left: usize, right: usize) -> bool {
        Self::enter_occurrence_pair(
            &mut self.left_runfiles_wrappers,
            &mut self.right_runfiles_wrappers,
            left,
            right,
        )
    }
    pub(crate) fn enter_raw_provider_pair(&mut self, left: usize, right: usize) -> bool {
        Self::enter_occurrence_pair(
            &mut self.left_raw_providers,
            &mut self.right_raw_providers,
            left,
            right,
        )
    }
    pub(crate) fn enter_depset_occurrence_pair(&mut self, left: usize, right: usize) -> bool {
        Self::enter_occurrence_pair(
            &mut self.left_depset_occurrences,
            &mut self.right_depset_occurrences,
            left,
            right,
        )
    }

    pub(crate) fn enter_template_variable_pair(&mut self, left: usize, right: usize) -> bool {
        Self::enter_occurrence_pair(
            &mut self.left_template_variables,
            &mut self.right_template_variables,
            left,
            right,
        )
    }

    pub(crate) fn enter_cpp_fragment_pair(&mut self, left: usize, right: usize) -> bool {
        Self::enter_occurrence_pair(
            &mut self.left_cpp_fragments,
            &mut self.right_cpp_fragments,
            left,
            right,
        )
    }

    fn enter_occurrence_pair(
        lefts: &mut FxHashMap<usize, usize>,
        rights: &mut FxHashMap<usize, usize>,
        left: usize,
        right: usize,
    ) -> bool {
        if let Some(previous) = lefts.get(&left) {
            return *previous == right;
        }
        if rights.contains_key(&right) {
            return false;
        }
        lefts.insert(left, right);
        rights.insert(right, left);
        true
    }
    pub(crate) fn enter_cc_variables_pair(
        &mut self,
        left: usize,
        right: usize,
    ) -> Result<bool, ()> {
        if let Some(previous) = self.left_cc_variables.get(&left) {
            return (*previous == right).then_some(false).ok_or(());
        }
        if self.right_cc_variables.contains_key(&right) {
            return Err(());
        }
        self.left_cc_variables.insert(left, right);
        self.right_cc_variables.insert(right, left);
        Ok(true)
    }

    pub(crate) fn enter_cc_feature_pair(&mut self, left: usize, right: usize) -> bool {
        if let Some(previous) = self.left_cc_features.get(&left) {
            return *previous == right;
        }
        if self.right_cc_features.contains_key(&right) {
            return false;
        }
        self.left_cc_features.insert(left, right);
        self.right_cc_features.insert(right, left);
        true
    }

    pub(crate) fn enter_header_info_pair(&mut self, left: usize, right: usize) -> Result<bool, ()> {
        if let Some(previous) = self.left_header_infos.get(&left) {
            return (*previous == right).then_some(false).ok_or(());
        }
        if self.right_header_infos.contains_key(&right) {
            return Err(());
        }
        self.left_header_infos.insert(left, right);
        self.right_header_infos.insert(right, left);
        Ok(true)
    }

    pub(crate) fn enter_runfiles_depset_pair(
        &mut self,
        left: (usize, u32),
        right: (usize, u32),
    ) -> Result<bool, ()> {
        if let Some(previous) = self.left_runfiles_depsets.get(&left) {
            return (*previous == right).then_some(false).ok_or(());
        }
        if let Some(previous) = self.right_runfiles_depsets.get(&right) {
            return (*previous == left).then_some(false).ok_or(());
        }
        self.left_runfiles_depsets.insert(left, right);
        self.right_runfiles_depsets.insert(right, left);
        Ok(true)
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum AnalysisValueError {
    UnhashableDictionaryKey {
        value_type: AnalysisValueType,
    },
    DuplicateDictionaryKey,
    InvalidDepsetLeaf {
        value_type: AnalysisValueType,
    },
    HeterogeneousDepset {
        existing: AnalysisValueType,
        candidate: AnalysisValueType,
    },
    Depset(DepsetError),
}

impl fmt::Display for AnalysisValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnhashableDictionaryKey { value_type } => {
                write!(f, "unhashable type: '{value_type}'")
            }
            Self::DuplicateDictionaryKey => f.write_str("dictionary key specified twice"),
            Self::InvalidDepsetLeaf { value_type } => {
                write!(f, "depsets cannot contain items of type '{value_type}'")
            }
            Self::HeterogeneousDepset {
                existing,
                candidate,
            } => write!(
                f,
                "cannot add an item of type '{candidate}' to a depset of '{existing}'"
            ),
            Self::Depset(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl Error for AnalysisValueError {}

impl From<DepsetError> for AnalysisValueError {
    fn from(value: DepsetError) -> Self {
        Self::Depset(value)
    }
}

#[cfg(test)]
#[path = "analysis_value/container_identity_tests.rs"]
mod container_identity_tests;

#[cfg(test)]
#[path = "analysis_value/dotted_version_tests.rs"]
mod dotted_version_tests;

/// Conservative per-row base: projected payload, outward wrapper, two Arc
/// allocation headers and provider projection header. Variable child arrays and
/// strings are charged separately by arena row metadata/edges.
pub(crate) fn published_projection_forecast() -> usize {
    2 * std::mem::size_of::<AnalysisValueData>()
        + 4 * std::mem::size_of::<usize>()
        + std::mem::size_of::<ProviderOccurrence>()
}
