//! Slug-native structural configuration identity.
//!
//! This deliberately does not reproduce Bazel's configuration checksum or
//! output-directory bytes.  It records the typed configuration values and
//! projects them through a versioned, domain-separated Slug format instead.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fmt;
use std::hash::Hash;
use std::hash::Hasher;
use std::sync::Arc;
use std::sync::LazyLock;

use allocative::Allocative;
use compact_str::CompactString;
use dupe::Dupe;
use num_bigint::BigInt;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::OptionLabelContext;
use slug_identity_v2::ResolvedOptionLabel;
use slug_identity_v2::serialization::StableSerialize;
use strong_hash::StrongHash;

use super::configuration_field::ConfigurationField;
use super::configuration_field::ConfigurationFieldIdentity;
use super::configuration_field::CoverageConfigurationField;
use super::configuration_field::CppConfigurationField;
use super::convert::ConvertError;
use super::defaults::materialize_default;
use super::host::ActionEnvironmentHost;
use super::host::ActionEnvironmentHostOs;
use super::host::AutoCpuToken;
use super::host::HostConversionInputs;
use super::host::HostPathFlavor;
use super::label_convert;
use super::label_convert::LabelConvertError;
use super::label_convert::LabelValue;
use super::label_convert::LabelValues;
use super::label_convert::MixedValue;
use super::registry::NATIVE_OPTION_DESCRIPTORS;
use super::registry::NativeOptionDescriptor;
use super::value::*;
use crate::CommandConfigurationOccurrence;
use crate::CommandConfigurationOverlay;
use crate::NativeCommandOption;

const PROJECTION_CONTEXT: &str = "slug.build/configuration-projection/v2";
const PROJECTION_MAGIC: &[u8] = b"slugcfg\0";
const PROJECTION_VERSION: u16 = 2;
const PLATFORM_OPTIONS: &str = "com.google.devtools.build.lib.analysis.PlatformOptions";
const CPP_OPTIONS: &str = "com.google.devtools.build.lib.rules.cpp.CppOptions";
const APPLE_OPTIONS: &str = "com.google.devtools.build.lib.rules.apple.AppleCommandLineOptions";
const CORE_OPTIONS: &str = "com.google.devtools.build.lib.analysis.config.CoreOptions";
const SHELL_OPTIONS: &str = "com.google.devtools.build.lib.analysis.ShellConfiguration.Options";
const COVERAGE_OPTIONS: &str =
    "com.google.devtools.build.lib.analysis.test.CoverageConfiguration.CoverageOptions";
const STRICT_ACTION_ENV_OPTIONS: &str =
    "com.google.devtools.build.lib.bazel.rules.BazelRuleClassProvider.StrictActionEnvOptions";
const HOST_PLATFORM: &str = "host_platform";
const TARGET_PLATFORMS: &str = "platforms";

/// The semantic role of a configuration.  Its byte spelling is Slug-native.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Allocative)]
pub enum SlugConfigurationKind {
    Target,
    Exec,
    HostLike,
    NoConfig,
}

impl SlugConfigurationKind {
    fn tag(self) -> u16 {
        match self {
            Self::Target => 0x0020,
            Self::Exec => 0x0021,
            Self::HostLike => 0x0022,
            Self::NoConfig => 0x0023,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Target => "target",
            Self::Exec => "exec",
            Self::HostLike => "host-like",
            Self::NoConfig => "no-config",
        }
    }
}

impl fmt::Display for SlugConfigurationKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Scope declared by a Starlark build setting.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Allocative)]
pub enum StarlarkOptionScope {
    Default,
    Universal,
    Target,
    Project,
}

impl StarlarkOptionScope {
    fn tag(self) -> u16 {
        match self {
            Self::Default => 0x0630,
            Self::Universal => 0x0631,
            Self::Target => 0x0632,
            Self::Project => 0x0633,
        }
    }
}

/// Typed value of a Starlark build setting.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Allocative)]
pub enum StarlarkOptionValue {
    Integer(BigInt),
    Boolean(bool),
    Label(CanonicalLabel),
    String(CompactString),
    StringList(Arc<[CompactString]>),
    StringSet(Arc<[CompactString]>),
}

impl StarlarkOptionValue {
    pub fn string(value: impl Into<CompactString>) -> Self {
        Self::String(value.into())
    }

    pub fn string_list(values: impl IntoIterator<Item = impl Into<CompactString>>) -> Self {
        Self::StringList(Arc::from(
            values.into_iter().map(Into::into).collect::<Vec<_>>(),
        ))
    }

    pub fn string_set(values: impl IntoIterator<Item = impl Into<CompactString>>) -> Self {
        let mut values = values.into_iter().map(Into::into).collect::<Vec<_>>();
        values.sort_unstable();
        values.dedup();
        Self::StringSet(Arc::from(values))
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }
}

/// One canonical Starlark build-setting entry.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Allocative)]
pub struct StarlarkOption {
    label: CanonicalLabel,
    value: StarlarkOptionValue,
    scope: StarlarkOptionScope,
}

impl StarlarkOption {
    pub fn new(
        label: CanonicalLabel,
        value: StarlarkOptionValue,
        scope: StarlarkOptionScope,
    ) -> Self {
        Self {
            label,
            value,
            scope,
        }
    }

    pub fn string(
        label: CanonicalLabel,
        value: impl Into<CompactString>,
        scope: StarlarkOptionScope,
    ) -> Self {
        Self::new(label, StarlarkOptionValue::string(value), scope)
    }

    pub fn label(&self) -> &CanonicalLabel {
        &self.label
    }

    pub fn value(&self) -> &StarlarkOptionValue {
        &self.value
    }

    pub fn scope(&self) -> StarlarkOptionScope {
        self.scope
    }
}

/// Immutable canonical-label-sorted Starlark option map.
#[derive(Clone, Debug, Default, Eq, PartialEq, Allocative, Dupe)]
pub struct StarlarkOptions(Arc<[StarlarkOption]>);

impl StarlarkOptions {
    pub fn try_from_entries(
        mut entries: Vec<StarlarkOption>,
    ) -> Result<Self, SlugConfigurationError> {
        for entry in &mut entries {
            normalize_starlark_option(entry);
        }
        entries.sort_unstable_by(|left, right| left.label.cmp(&right.label));
        if entries
            .windows(2)
            .any(|pair| pair[0].label == pair[1].label)
        {
            return Err(SlugConfigurationError::DuplicateStarlarkOption);
        }
        Ok(Self(Arc::from(entries)))
    }

    pub fn get(&self, label: &CanonicalLabel) -> Option<&StarlarkOption> {
        self.0
            .binary_search_by(|entry| entry.label.cmp(label))
            .ok()
            .map(|index| &self.0[index])
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &StarlarkOption> {
        self.0.iter()
    }

    pub fn with(&self, mut entry: StarlarkOption) -> Self {
        normalize_starlark_option(&mut entry);
        let mut entries = self.0.to_vec();
        match entries.binary_search_by(|existing| existing.label.cmp(&entry.label)) {
            Ok(index) if entries[index] == entry => return self.dupe(),
            Ok(index) => entries[index] = entry,
            Err(index) => entries.insert(index, entry),
        }
        Self(Arc::from(entries))
    }

    pub fn without(&self, label: &CanonicalLabel) -> Self {
        let mut entries = self.0.to_vec();
        if let Ok(index) = entries.binary_search_by(|entry| entry.label.cmp(label)) {
            entries.remove(index);
        } else {
            return self.dupe();
        }
        Self(Arc::from(entries))
    }

    fn to_exec(&self) -> Result<Self, SlugConfigurationError> {
        let mut entries = Vec::with_capacity(self.0.len());
        for entry in self.iter() {
            match entry.scope {
                StarlarkOptionScope::Default
                | StarlarkOptionScope::Universal
                | StarlarkOptionScope::Project => {
                    entries.push(entry.clone());
                }
                StarlarkOptionScope::Target => {}
            }
        }
        Ok(Self(Arc::from(entries)))
    }
}

fn normalize_starlark_option(entry: &mut StarlarkOption) {
    if let StarlarkOptionValue::Label(label) = &entry.value {
        // Mapping provenance belongs to observed resolution, not the resolved
        // Bazel Label value or its configuration identity.
        entry.value = StarlarkOptionValue::Label(
            slug_identity_v2::ResolvedOptionLabel::from_canonical(label)
                .canonical()
                .expect("visible canonical label"),
        );
    }
    if let StarlarkOptionValue::StringSet(values) = &entry.value {
        entry.value = StarlarkOptionValue::string_set(values.iter().cloned());
    }
}

impl Hash for StarlarkOptions {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl PartialOrd for StarlarkOptions {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for StarlarkOptions {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

/// Full, domain-separated configuration digest.  It is neither a Bazel
/// checksum nor a REAPI/CAS digest.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Allocative)]
pub struct SlugConfigurationProjection([u8; 32]);

impl SlugConfigurationProjection {
    /// Commit the supplied bytes in the native configuration projection domain.
    /// Returns the digest only; callers own any validation of the byte format.
    #[doc(hidden)]
    pub fn commitment_for_bytes(bytes: &[u8]) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new_derive_key(PROJECTION_CONTEXT);
        hasher.update(bytes);
        *hasher.finalize().as_bytes()
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Stable display token for diagnostics only.
    pub fn display_token(&self) -> String {
        format!("slugcfg-v2:{}", hex::encode(self.0))
    }

    /// Versioned, namespaced component for Slug-owned output paths.
    pub fn path_component(&self) -> String {
        format!("slugcfg-v2-{}", hex::encode(self.0))
    }
}

impl fmt::Display for SlugConfigurationProjection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.display_token())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Allocative)]
pub enum SlugConfigurationError {
    MissingAutoCpu,
    MissingPathFlavor,
    MissingExecutionHostOs,
    UnsupportedDescriptor { ordinal: u32 },
    InvalidDefault { ordinal: u32 },
    InvalidLabelDefault { ordinal: u32 },
    UnexpectedDescriptorCount { actual: usize },
    DuplicateDescriptor { ordinal: u32 },
    DescriptorOrdinalOverflow,
    ExecProjectionRequiresTarget { actual: SlugConfigurationKind },
    DuplicateStarlarkOption,
    UnknownNativeOption,
    InvalidCommandNativeOption { option: &'static str },
    UnsupportedMakeVariableOption { option: &'static str },
    UnexpectedMakeVariableOption { option: &'static str },
    UnexpectedNativeStringList { option: &'static str },
    UnexpectedNativeBoolean { option: &'static str },
    UnexpectedNativeInteger { option: &'static str },
    UnexpectedNativeLabel { option: &'static str },
    NonVisibleNativeLabel { option: &'static str },
    InvalidCppConfiguration { reason: &'static str },
    UnsupportedAppleConfiguration { option: &'static str },
    UnsupportedJavaConfigurationField { field: ConfigurationField },
    UnsupportedProtoConfigurationField { field: ConfigurationField },
    ActionEnvironment { reason: &'static str },
}

impl fmt::Display for SlugConfigurationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingAutoCpu => formatter.write_str("native configuration requires AutoCPU"),
            Self::MissingExecutionHostOs => {
                formatter.write_str("execution OS fallback requires structural Host OS")
            }
            Self::MissingPathFlavor => {
                formatter.write_str("native configuration requires a host path flavor")
            }
            Self::UnsupportedDescriptor { ordinal } => {
                write!(
                    formatter,
                    "unsupported native configuration descriptor {ordinal}"
                )
            }
            Self::InvalidDefault { ordinal } => {
                write!(
                    formatter,
                    "invalid native configuration default at descriptor {ordinal}"
                )
            }
            Self::InvalidLabelDefault { ordinal } => {
                write!(
                    formatter,
                    "invalid label configuration default at descriptor {ordinal}"
                )
            }
            Self::UnexpectedDescriptorCount { actual } => {
                write!(formatter, "expected 341 native descriptors, found {actual}")
            }
            Self::DuplicateDescriptor { ordinal } => {
                write!(
                    formatter,
                    "duplicate native descriptor at ordinal {ordinal}"
                )
            }
            Self::DescriptorOrdinalOverflow => {
                formatter.write_str("native descriptor ordinal does not fit u32")
            }
            Self::ExecProjectionRequiresTarget { actual } => {
                write!(
                    formatter,
                    "exec projection requires a target configuration, got {actual}"
                )
            }
            Self::DuplicateStarlarkOption => {
                formatter.write_str("duplicate canonical Starlark option label")
            }
            Self::UnknownNativeOption => formatter.write_str("unknown native configuration option"),
            Self::InvalidCommandNativeOption { option } => {
                write!(
                    formatter,
                    "invalid command value for native option {option}"
                )
            }
            Self::UnsupportedMakeVariableOption { option } => {
                write!(formatter, "ctx.var does not support native option {option}")
            }
            Self::UnexpectedMakeVariableOption { option } => {
                write!(
                    formatter,
                    "ctx.var requires a valid retained value for native option {option}"
                )
            }
            Self::UnexpectedNativeStringList { option } => {
                write!(formatter, "native option {option} is not a string list")
            }
            Self::UnexpectedNativeBoolean { option } => {
                write!(formatter, "native option {option} is not a Boolean")
            }
            Self::UnexpectedNativeInteger { option } => {
                write!(formatter, "native option {option} is not an integer")
            }
            Self::UnexpectedNativeLabel { option } => {
                write!(formatter, "native option {option} is not a label value")
            }
            Self::NonVisibleNativeLabel { option } => {
                write!(
                    formatter,
                    "native option {option} names a non-visible repository"
                )
            }
            Self::InvalidCppConfiguration { reason } => {
                write!(formatter, "invalid C++ configuration: {reason}")
            }
            Self::UnsupportedAppleConfiguration { option } => {
                write!(
                    formatter,
                    "Apple configuration option {option} is unsupported"
                )
            }
            Self::UnsupportedJavaConfigurationField { field } => write!(
                formatter,
                "configuration_field(fragment = \"java\", name = \"{}\") configured resolution is unsupported",
                field.field_name()
            ),
            Self::UnsupportedProtoConfigurationField { field } => write!(
                formatter,
                "configuration_field(fragment = \"proto\", name = \"{}\") configured resolution is unsupported",
                field.field_name()
            ),
            Self::ActionEnvironment { reason } => {
                write!(formatter, "invalid action environment: {reason}")
            }
        }
    }
}

impl std::error::Error for SlugConfigurationError {}

#[derive(Clone, Debug, Eq, PartialEq, Allocative)]
pub(super) enum OptionValue {
    Native(NativeOccurrence),
    Label(Option<LabelValue>),
    Mixed(Option<MixedValue>),
}

#[derive(Clone, Debug, Eq, PartialEq, Allocative)]
pub(super) struct OptionRecord {
    pub(super) ordinal: u32,
    pub(super) class_name: &'static str,
    pub(super) canonical_name: &'static str,
    pub(super) value: OptionValue,
}

#[derive(Clone, Debug, Eq, PartialEq, Allocative)]
struct SlugConfigurationData {
    kind: SlugConfigurationKind,
    options: Arc<[OptionRecord]>,
    starlark_options: StarlarkOptions,
    action_environment_host: Option<ActionEnvironmentHost>,
    canonical_bytes: Arc<[u8]>,
    projection: SlugConfigurationProjection,
}

/// Immutable typed configuration.  The `Arc` makes cloning a graph identity a
/// cheap refcount increment, while equality remains fully structural.
#[derive(Clone, Debug, Eq, PartialEq, Allocative, Dupe)]
pub struct SlugConfiguration(Arc<SlugConfigurationData>);

/// Opaque phase-scratch native updates converted before contextual Starlark
/// declaration preparation completes.
#[derive(Debug)]
pub struct PreparedCommandNativeOptions {
    base: SlugConfiguration,
    updates: Vec<(usize, OptionValue)>,
}

/// Borrowed projection of a string-list value retained in the sole native
/// option vector.
#[derive(Clone, Copy, Debug)]
pub struct NativeStringListOption<'a> {
    values: &'a [NativeValue],
}

impl<'a> NativeStringListOption<'a> {
    pub fn iter(self) -> impl ExactSizeIterator<Item = &'a str> {
        self.values.iter().map(|value| match value {
            NativeValue::Text(value) => value.as_str(),
            _ => unreachable!("NativeStringListOption validates every member"),
        })
    }

    pub fn len(self) -> usize {
        self.values.len()
    }

    pub fn is_empty(self) -> bool {
        self.values.is_empty()
    }
}

mod cpp_compile;

impl SlugConfiguration {
    pub fn new_default(
        kind: SlugConfigurationKind,
        host: &HostConversionInputs,
    ) -> Result<Self, SlugConfigurationError> {
        if kind == SlugConfigurationKind::NoConfig {
            return Ok(Self::no_config());
        }
        let auto_cpu = host
            .auto_cpu()
            .ok_or(SlugConfigurationError::MissingAutoCpu)?;
        let path_flavor = host
            .path_flavor()
            .ok_or(SlugConfigurationError::MissingPathFlavor)?;
        if NATIVE_OPTION_DESCRIPTORS.len() != 341 {
            return Err(SlugConfigurationError::UnexpectedDescriptorCount {
                actual: NATIVE_OPTION_DESCRIPTORS.len(),
            });
        }
        let mut seen = BTreeSet::new();
        let mut options = Vec::with_capacity(NATIVE_OPTION_DESCRIPTORS.len());
        for (index, descriptor) in NATIVE_OPTION_DESCRIPTORS.iter().enumerate() {
            let ordinal = u32::try_from(index)
                .map_err(|_| SlugConfigurationError::DescriptorOrdinalOverflow)?;
            if !seen.insert((descriptor.class_name, descriptor.canonical_name)) {
                return Err(SlugConfigurationError::DuplicateDescriptor { ordinal });
            }
            options.push(OptionRecord {
                ordinal,
                class_name: descriptor.class_name,
                canonical_name: descriptor.canonical_name,
                value: default_option(descriptor, ordinal, auto_cpu, path_flavor)?,
            });
        }
        Ok(finish_configuration(
            kind,
            Arc::from(options),
            StarlarkOptions::default(),
            host.action_environment_host().cloned(),
        ))
    }

    /// Structural identity for admitted actionless native rules that read no options.
    #[doc(hidden)]
    pub fn no_config() -> Self {
        static CONFIGURATION: LazyLock<SlugConfiguration> = LazyLock::new(|| {
            finish_configuration(
                SlugConfigurationKind::NoConfig,
                Arc::from([]),
                StarlarkOptions::default(),
                None,
            )
        });
        CONFIGURATION.dupe()
    }

    pub fn default_target(host: &HostConversionInputs) -> Result<Self, SlugConfigurationError> {
        Self::new_default(SlugConfigurationKind::Target, host)
    }

    pub fn default_exec(host: &HostConversionInputs) -> Result<Self, SlugConfigurationError> {
        Self::new_default(SlugConfigurationKind::Exec, host)
    }

    pub fn default_host_like(host: &HostConversionInputs) -> Result<Self, SlugConfigurationError> {
        Self::new_default(SlugConfigurationKind::HostLike, host)
    }

    pub fn kind(&self) -> SlugConfigurationKind {
        self.0.kind
    }

    pub fn stamp_binaries(&self) -> Result<bool, SlugConfigurationError> {
        self.core_bool("stamp")
    }

    /// Native fallback for rules that do not declare `_use_auto_exec_groups`.
    pub fn incompatible_auto_exec_groups(&self) -> Result<bool, SlugConfigurationError> {
        self.core_bool("incompatible_auto_exec_groups")
    }

    pub fn with_incompatible_auto_exec_groups(&self, enabled: bool) -> Self {
        let mut options = self.0.options.to_vec();
        let record = options
            .iter_mut()
            .find(|record| {
                record.class_name == CORE_OPTIONS
                    && record.canonical_name == "incompatible_auto_exec_groups"
            })
            .expect("automatic execution-group descriptor exists");
        record.value = OptionValue::Native(NativeOccurrence::Scalar(NativeValue::Bool(enabled)));
        finish_configuration(
            self.0.kind,
            options.into(),
            self.0.starlark_options.dupe(),
            self.0.action_environment_host.dupe(),
        )
    }

    pub fn to_exec(&self) -> Result<Self, SlugConfigurationError> {
        if self.0.kind != SlugConfigurationKind::Target {
            return Err(SlugConfigurationError::ExecProjectionRequiresTarget {
                actual: self.0.kind,
            });
        }
        let mut options = self.0.options.to_vec();
        self.project_core_exec_options(&mut options)?;
        self.project_cc_feature_exec_options(&mut options)?;
        Ok(finish_configuration(
            SlugConfigurationKind::Exec,
            options.into(),
            self.0.starlark_options.to_exec()?,
            self.0.action_environment_host.dupe(),
        ))
    }

    pub fn target_platform_label(&self) -> Result<CanonicalLabel, SlugConfigurationError> {
        let platforms = self.native_label_value(TARGET_PLATFORMS)?;
        let selected = match platforms {
            LabelValue::Labels(values) => values.0.first().map(Ok).unwrap_or_else(|| match self
                .native_label_value(HOST_PLATFORM)?
            {
                LabelValue::Label(label) => Ok(label),
                _ => Err(SlugConfigurationError::UnexpectedNativeLabel {
                    option: HOST_PLATFORM,
                }),
            })?,
            _ => {
                return Err(SlugConfigurationError::UnexpectedNativeLabel {
                    option: TARGET_PLATFORMS,
                });
            }
        };
        selected
            .canonical()
            .ok_or(SlugConfigurationError::NonVisibleNativeLabel {
                option: if matches!(platforms, LabelValue::Labels(values) if values.0.is_empty()) {
                    HOST_PLATFORM
                } else {
                    TARGET_PLATFORMS
                },
            })
    }

    /// Effective value exposed to the admitted Starlark transition native
    /// option. Slug's empty retained list denotes the Host fallback, so the
    /// evaluator always observes the effective one-member label list.
    pub fn transition_target_platforms(
        &self,
    ) -> Result<Arc<[CanonicalLabel]>, SlugConfigurationError> {
        Ok(Arc::from([self.target_platform_label()?]))
    }

    /// Functional update for `//command_line_option:platforms`. Bazel's list
    /// option is normalized to its first member; `None` and explicit Host use
    /// Slug's existing empty-list Host-fallback representation.
    pub fn with_transition_target_platform(
        &self,
        platform: Option<&CanonicalLabel>,
    ) -> Result<Self, SlugConfigurationError> {
        let host =
            self.host_platform_label()
                .ok_or(SlugConfigurationError::UnexpectedNativeLabel {
                    option: HOST_PLATFORM,
                })?;
        let platform = platform.filter(|platform| *platform != &host);
        let wants_fallback = platform.is_none();
        let current_fallback = matches!(
            self.native_label_value(TARGET_PLATFORMS)?,
            LabelValue::Labels(values) if values.0.is_empty()
        );
        let current = self.target_platform_label()?;
        let selected = platform.unwrap_or(&host);
        if current == *selected && current_fallback == wants_fallback {
            return Ok(self.dupe());
        }
        let mut options = self.0.options.to_vec();
        let record = options
            .iter_mut()
            .find(|record| {
                record.class_name == PLATFORM_OPTIONS && record.canonical_name == TARGET_PLATFORMS
            })
            .ok_or(SlugConfigurationError::UnknownNativeOption)?;
        record.value = OptionValue::Label(Some(LabelValue::Labels(LabelValues(
            platform
                .map(|platform| Arc::from([ResolvedOptionLabel::from_canonical(platform)]))
                .unwrap_or_else(|| Arc::from([])),
        ))));
        Ok(finish_configuration(
            self.0.kind,
            options.into(),
            self.0.starlark_options.dupe(),
            self.0.action_environment_host.dupe(),
        ))
    }

    pub fn compilation_mode(&self) -> Result<&str, SlugConfigurationError> {
        match self.option_value(CORE_OPTIONS, "compilation_mode")? {
            OptionValue::Native(NativeOccurrence::Scalar(NativeValue::Enum(value)))
                if value.family == EnumFamily::Compilation =>
            {
                Ok(value.member.as_str())
            }
            _ => Err(SlugConfigurationError::InvalidCppConfiguration {
                reason: "compilation_mode has an invalid retained value",
            }),
        }
    }

    /// Update the typed Starlark compilation-mode option without reprojecting
    /// the configuration kind, host values, platform or other options.
    pub fn with_transition_compilation_mode(
        &self,
        mode: &str,
    ) -> Result<Self, SlugConfigurationError> {
        let (index, descriptor) =
            typed_native_command_descriptor(NativeCommandOption::CompilationMode)?;
        let value = super::convert::convert_occurrence(descriptor, mode).map_err(|_| {
            SlugConfigurationError::InvalidCommandNativeOption {
                option: "compilation_mode",
            }
        })?;
        let value = OptionValue::Native(value);
        if self.0.options[index].value == value {
            return Ok(self.dupe());
        }
        let mut options = self.0.options.to_vec();
        options[index].value = value;
        Ok(finish_configuration(
            self.0.kind,
            options.into(),
            self.0.starlark_options.dupe(),
            self.0.action_environment_host.dupe(),
        ))
    }

    pub fn host_platform_label(&self) -> Option<CanonicalLabel> {
        let LabelValue::Label(label) = self.native_label_value(HOST_PLATFORM).ok()? else {
            return None;
        };
        label.canonical()
    }

    pub fn with_host_platform_label(&self, platform: &CanonicalLabel) -> Self {
        let mut options = self.0.options.to_vec();
        let record = options
            .iter_mut()
            .find(|record| {
                record.class_name == PLATFORM_OPTIONS && record.canonical_name == HOST_PLATFORM
            })
            .expect("host platform descriptor exists");
        record.value = OptionValue::Label(Some(LabelValue::Label(
            ResolvedOptionLabel::from_canonical(platform),
        )));
        finish_configuration(
            self.0.kind,
            options.into(),
            self.0.starlark_options.dupe(),
            self.0.action_environment_host.dupe(),
        )
    }

    pub fn to_exec_for_platform(
        &self,
        platform: &CanonicalLabel,
    ) -> Result<Self, SlugConfigurationError> {
        let starlark_options = match self.0.kind {
            SlugConfigurationKind::Target => self.0.starlark_options.to_exec()?,
            SlugConfigurationKind::Exec => self.0.starlark_options.dupe(),
            actual => return Err(SlugConfigurationError::ExecProjectionRequiresTarget { actual }),
        };
        let mut options = self.0.options.to_vec();
        let mut found_platform = false;
        for record in &mut options {
            if record.class_name == PLATFORM_OPTIONS && record.canonical_name == TARGET_PLATFORMS {
                found_platform = true;
                record.value =
                    OptionValue::Label(Some(LabelValue::Labels(LabelValues(Arc::from([
                        ResolvedOptionLabel::from_canonical(platform),
                    ])))));
            }
        }
        if !found_platform {
            return Err(SlugConfigurationError::UnknownNativeOption);
        }
        self.project_core_exec_options(&mut options)?;
        self.project_cc_feature_exec_options(&mut options)?;
        Ok(finish_configuration(
            SlugConfigurationKind::Exec,
            options.into(),
            starlark_options,
            self.0.action_environment_host.dupe(),
        ))
    }

    /// Both exec projection paths use Core's retained host options. Bazel 9.2
    /// 8220c619: builtin_exec_platforms.bzl223–227 projects compilation_mode and
    /// action_env from their host counterparts, independently of facade getters.
    fn project_core_exec_options(
        &self,
        options: &mut [OptionRecord],
    ) -> Result<(), SlugConfigurationError> {
        for (name, host_name) in [
            ("compilation_mode", "host_compilation_mode"),
            ("action_env", "host_action_env"),
        ] {
            let host_value = self.option_value(CORE_OPTIONS, host_name)?;
            let record = options
                .iter_mut()
                .find(|record| record.class_name == CORE_OPTIONS && record.canonical_name == name)
                .ok_or(SlugConfigurationError::UnknownNativeOption)?;
            record.value = host_value.clone();
        }
        Ok(())
    }

    /// Only the C++ projection slices admitted by WP759/WP761/WP764. Bazel's exec
    /// transition starts from defaults, then propagates explicit source fields.
    /// Leave unrelated, previously admitted transition behavior unchanged.
    fn project_cc_feature_exec_options(
        &self,
        options: &mut [OptionRecord],
    ) -> Result<(), SlugConfigurationError> {
        let host_features = self.option_value(CORE_OPTIONS, "host_features")?.clone();
        let host_linkopts = self.option_value(CPP_OPTIONS, "host_linkopt")?.clone();
        let host_grte_top = self.option_value(CPP_OPTIONS, "host_grte_top")?.clone();
        let add_g0 = self.execution_host_os()? != ActionEnvironmentHostOs::Windows;
        let host_compile_flags = |name| -> Result<OptionValue, SlugConfigurationError> {
            let values = self.native_string_list_option(CPP_OPTIONS, name)?;
            let values = values
                .iter()
                .map(|value| NativeValue::Text(value.into()))
                .chain(add_g0.then(|| NativeValue::Text("-g0".into())))
                .collect::<Vec<_>>();
            Ok(OptionValue::Native(NativeOccurrence::List(NativeValues(
                values.into(),
            ))))
        };
        let host_copts = host_compile_flags("host_copt")?;
        let host_cxxopts = host_compile_flags("host_cxxopt")?;
        let host_conlyopts = self.option_value(CPP_OPTIONS, "host_conlyopt")?.clone();
        let host_per_file_copts = self
            .option_value(CPP_OPTIONS, "host_per_file_copt")?
            .clone();
        for record in options {
            match (record.class_name, record.canonical_name) {
                (CORE_OPTIONS, "features") => record.value = host_features.clone(),
                (CORE_OPTIONS, "collect_code_coverage" | "stamp")
                | (
                    CPP_OPTIONS,
                    "force_pic"
                    | "apple_generate_dsym"
                    | "save_temps"
                    | "process_headers_in_dependencies",
                ) => {
                    record.value =
                        OptionValue::Native(NativeOccurrence::Scalar(NativeValue::Bool(false)));
                }
                (CPP_OPTIONS, "fdo_instrument" | "cs_fdo_instrument" | "minimum_os_version") => {
                    record.value = OptionValue::Native(NativeOccurrence::Absent);
                }
                (CPP_OPTIONS, "fdo_prefetch_hints") => record.value = OptionValue::Label(None),
                // builtin_exec_platforms.bzl maps this from the host option,
                // including None, rather than propagating the target sysroot.
                (CPP_OPTIONS, "grte_top") => record.value = host_grte_top.clone(),
                (CPP_OPTIONS, "linkopt") => record.value = host_linkopts.clone(),
                (CPP_OPTIONS, "copt") => record.value = host_copts.clone(),
                (CPP_OPTIONS, "cxxopt") => record.value = host_cxxopts.clone(),
                (CPP_OPTIONS, "conlyopt") => record.value = host_conlyopts.clone(),
                (CPP_OPTIONS, "per_file_copt") => record.value = host_per_file_copts.clone(),
                (CPP_OPTIONS, "fission") => {
                    record.value = OptionValue::Native(NativeOccurrence::Scalar(
                        NativeValue::List(NativeValues(Arc::from([]))),
                    ));
                }
                (CPP_OPTIONS, "strip") => {
                    record.value = OptionValue::Native(NativeOccurrence::Scalar(
                        NativeValue::Enum(EnumValue {
                            family: EnumFamily::Strip,
                            member: "always".into(),
                        }),
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn native_label_value(
        &self,
        canonical_name: &'static str,
    ) -> Result<&LabelValue, SlugConfigurationError> {
        let record = self
            .0
            .options
            .iter()
            .find(|record| {
                record.class_name == PLATFORM_OPTIONS && record.canonical_name == canonical_name
            })
            .ok_or(SlugConfigurationError::UnknownNativeOption)?;
        match &record.value {
            OptionValue::Label(Some(value)) => Ok(value),
            _ => Err(SlugConfigurationError::UnexpectedNativeLabel {
                option: canonical_name,
            }),
        }
    }

    pub fn starlark_options(&self) -> &StarlarkOptions {
        &self.0.starlark_options
    }

    pub fn with_starlark_option(&self, value: StarlarkOption) -> Self {
        if self.0.starlark_options.get(value.label()) == Some(&value) {
            return self.dupe();
        }
        finish_configuration(
            self.0.kind,
            self.0.options.dupe(),
            self.0.starlark_options.with(value),
            self.0.action_environment_host.dupe(),
        )
    }

    pub fn without_starlark_option(&self, label: &CanonicalLabel) -> Self {
        if self.0.starlark_options.get(label).is_none() {
            return self.dupe();
        }
        finish_configuration(
            self.0.kind,
            self.0.options.dupe(),
            self.0.starlark_options.without(label),
            self.0.action_environment_host.dupe(),
        )
    }

    /// Convert every native command occurrence into phase scratch without
    /// publishing a partial configuration.
    pub fn prepare_command_native_options(
        &self,
        overlay: &CommandConfigurationOverlay,
    ) -> Result<PreparedCommandNativeOptions, SlugConfigurationError> {
        self.prepare_command_native_options_with_context(
            overlay,
            OptionLabelContext::FirstRoundCanonical,
        )
    }

    /// Contextual variant used by the DICE-owned root command preparation.
    pub fn prepare_command_native_options_with_context(
        &self,
        overlay: &CommandConfigurationOverlay,
        label_context: OptionLabelContext<'_>,
    ) -> Result<PreparedCommandNativeOptions, SlugConfigurationError> {
        const EXTRA_TOOLCHAINS: &str = "extra_toolchains";
        const EXTRA_EXECUTION_PLATFORMS: &str = "extra_execution_platforms";

        let (toolchain_index, toolchain_descriptor) = command_native_descriptor(EXTRA_TOOLCHAINS)?;
        let (execution_index, execution_descriptor) =
            command_native_descriptor(EXTRA_EXECUTION_PLATFORMS)?;
        debug_assert_eq!(toolchain_descriptor.class_name, PLATFORM_OPTIONS);
        debug_assert_eq!(execution_descriptor.class_name, PLATFORM_OPTIONS);

        let mut toolchain_values = None;
        let mut execution_value = None;
        let mut updates = Vec::new();
        let mut first_error = None;
        for occurrence in overlay.iter() {
            match occurrence {
                CommandConfigurationOccurrence::Starlark { .. } => {}
                CommandConfigurationOccurrence::ExtraToolchains { raw_value } => {
                    let converted =
                        match super::convert::convert_occurrence(toolchain_descriptor, raw_value) {
                            Ok(converted) => converted,
                            Err(_) => {
                                first_error.get_or_insert(
                                    SlugConfigurationError::InvalidCommandNativeOption {
                                        option: EXTRA_TOOLCHAINS,
                                    },
                                );
                                continue;
                            }
                        };
                    let NativeOccurrence::List(values) = converted else {
                        first_error.get_or_insert(
                            SlugConfigurationError::UnexpectedNativeStringList {
                                option: EXTRA_TOOLCHAINS,
                            },
                        );
                        continue;
                    };
                    if toolchain_values.is_none() {
                        toolchain_values = Some(match &self.0.options[toolchain_index].value {
                            OptionValue::Native(NativeOccurrence::Absent) => Vec::new(),
                            OptionValue::Native(NativeOccurrence::List(values))
                            | OptionValue::Native(NativeOccurrence::Scalar(NativeValue::List(
                                values,
                            ))) => values.0.to_vec(),
                            _ => {
                                first_error.get_or_insert(
                                    SlugConfigurationError::UnexpectedNativeStringList {
                                        option: EXTRA_TOOLCHAINS,
                                    },
                                );
                                Vec::new()
                            }
                        });
                    }
                    toolchain_values
                        .as_mut()
                        .expect("toolchain rows initialize the accumulator")
                        .extend(values.0.iter().cloned());
                }
                CommandConfigurationOccurrence::ExtraExecutionPlatforms { raw_value } => {
                    match super::convert::convert_occurrence(execution_descriptor, raw_value) {
                        Ok(converted) => execution_value = Some(converted),
                        Err(_) => {
                            first_error.get_or_insert(
                                SlugConfigurationError::InvalidCommandNativeOption {
                                    option: EXTRA_EXECUTION_PLATFORMS,
                                },
                            );
                        }
                    }
                }
                CommandConfigurationOccurrence::Native {
                    option,
                    raw_value,
                    negated,
                } => {
                    if let Err(error) = apply_typed_native_command_occurrence(
                        self,
                        &mut updates,
                        *option,
                        raw_value.as_deref(),
                        *negated,
                        label_context,
                    ) {
                        first_error.get_or_insert(error);
                    }
                }
            }
        }
        if let Some(mut values) = toolchain_values {
            dedupe_keeping_last(&mut values);
            updates.push((
                toolchain_index,
                OptionValue::Native(NativeOccurrence::List(NativeValues(Arc::from(values)))),
            ));
        }
        if let Some(value) = execution_value {
            updates.push((execution_index, OptionValue::Native(value)));
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(PreparedCommandNativeOptions {
            base: self.dupe(),
            updates,
        })
    }

    /// Publish one final configuration from preconverted native scratch and
    /// the complete Starlark option map.
    pub fn with_prepared_command_configuration(
        prepared: PreparedCommandNativeOptions,
        starlark_options: StarlarkOptions,
    ) -> Self {
        let PreparedCommandNativeOptions { base, updates } = prepared;
        if updates.is_empty() && starlark_options == base.0.starlark_options {
            return base;
        }
        let mut options = base.0.options.to_vec();
        for (index, value) in updates {
            options[index].value = value;
        }
        super::make_variables::normalize_defines(&mut options);
        if options.as_slice() == base.0.options.as_ref()
            && starlark_options == base.0.starlark_options
        {
            return base;
        }
        finish_configuration(
            base.0.kind,
            Arc::from(options),
            starlark_options,
            base.0.action_environment_host.dupe(),
        )
    }

    /// Apply the contextual command rows and complete Starlark map in one
    /// structural publication. Every native occurrence is converted even when
    /// a later occurrence replaces it.
    pub fn with_command_configuration(
        &self,
        starlark_options: StarlarkOptions,
        overlay: &CommandConfigurationOverlay,
    ) -> Result<Self, SlugConfigurationError> {
        self.with_command_configuration_context(
            starlark_options,
            overlay,
            OptionLabelContext::FirstRoundCanonical,
        )
    }

    pub fn with_command_configuration_context(
        &self,
        starlark_options: StarlarkOptions,
        overlay: &CommandConfigurationOverlay,
        label_context: OptionLabelContext<'_>,
    ) -> Result<Self, SlugConfigurationError> {
        Ok(Self::with_prepared_command_configuration(
            self.prepare_command_native_options_with_context(overlay, label_context)?,
            starlark_options,
        ))
    }

    /// Project a typed string list without adding a parallel retained store.
    pub fn native_string_list_option(
        &self,
        class_name: &str,
        canonical_name: &'static str,
    ) -> Result<NativeStringListOption<'_>, SlugConfigurationError> {
        let record = self
            .0
            .options
            .iter()
            .find(|record| {
                record.class_name == class_name && record.canonical_name == canonical_name
            })
            .ok_or(SlugConfigurationError::UnknownNativeOption)?;
        let values = match &record.value {
            OptionValue::Native(NativeOccurrence::List(values))
            | OptionValue::Native(NativeOccurrence::Scalar(NativeValue::List(values))) => {
                values.0.as_ref()
            }
            _ => {
                return Err(SlugConfigurationError::UnexpectedNativeStringList {
                    option: canonical_name,
                });
            }
        };
        if !values
            .iter()
            .all(|value| matches!(value, NativeValue::Text(_)))
        {
            return Err(SlugConfigurationError::UnexpectedNativeStringList {
                option: canonical_name,
            });
        }
        Ok(NativeStringListOption { values })
    }

    /// Project one admitted Bazel 9.2 configuration field from the sole
    /// structural native option vector.
    pub fn configuration_field_label(
        &self,
        identity: &ConfigurationFieldIdentity,
    ) -> Result<Option<CanonicalLabel>, SlugConfigurationError> {
        if identity.field().java_field().is_some() {
            return Err(SlugConfigurationError::UnsupportedJavaConfigurationField {
                field: identity.field(),
            });
        }
        if identity.field() == ConfigurationField::AppleXcodeConfigLabel {
            return self.native_label(APPLE_OPTIONS, "xcode_version_config");
        }
        if matches!(
            identity.field(),
            ConfigurationField::ProtoToolchainForJavaLite
                | ConfigurationField::ProtoToolchainForJava
                | ConfigurationField::ProtoToolchainForCc
                | ConfigurationField::ProtoCompiler
        ) {
            return Err(SlugConfigurationError::UnsupportedProtoConfigurationField {
                field: identity.field(),
            });
        }
        let Some(field) = identity.field().cpp_field() else {
            return match identity.field().coverage_field() {
                Some(CoverageConfigurationField::OutputGenerator) => {
                    self.coverage_output_generator_label()
                }
                None => Err(SlugConfigurationError::UnknownNativeOption),
            };
        };
        self.validate_cpp_field_state()?;
        match field {
            CppConfigurationField::FdoOptimize => self.cpp_fdo_optimize_label(),
            CppConfigurationField::XbinaryFdo => self.effective_xbinary_label(),
            CppConfigurationField::FdoProfile => self.cpp_label("fdo_profile"),
            CppConfigurationField::CsFdoProfile => self.cpp_label("cs_fdo_profile"),
            CppConfigurationField::CustomMalloc => self.cpp_label("custom_malloc"),
            CppConfigurationField::FdoPrefetchHints => self.cpp_label("fdo_prefetch_hints"),
            CppConfigurationField::PropellerOptimize => {
                if self.cpp_text_present("fdo_instrument")?
                    || self.cpp_text_present("cs_fdo_instrument")?
                {
                    Ok(None)
                } else {
                    self.cpp_label("propeller_optimize")
                }
            }
            CppConfigurationField::MemprofProfile => self.cpp_label("memprof_profile"),
            CppConfigurationField::ProtoProfilePath => self.cpp_label("proto_profile_path"),
            CppConfigurationField::LibcTop => self.cpp_label("grte_top"),
            CppConfigurationField::Zipper => {
                if self.cpp_fdo_optimize_label()?.is_some()
                    || self.cpp_label("fdo_profile")?.is_some()
                    || self.cpp_label("memprof_profile")?.is_some()
                    || self.effective_xbinary_label()?.is_some()
                {
                    let spelling = format!("{}//tools/zip:unzip_fdo", identity.tools_repository());
                    CanonicalLabel::parse(&spelling).map(Some).map_err(|_| {
                        SlugConfigurationError::InvalidCppConfiguration {
                            reason: "tools repository does not form the FDO zipper label",
                        }
                    })
                } else {
                    Ok(None)
                }
            }
        }
    }

    /// Project Bazel's public coverage fragment field from the same native
    /// option vector used by `configuration_field` late-bound defaults.
    pub fn coverage_output_generator_label(
        &self,
    ) -> Result<Option<CanonicalLabel>, SlugConfigurationError> {
        if !self.native_bool(CORE_OPTIONS, "collect_code_coverage")? {
            return Ok(None);
        }
        self.native_label(COVERAGE_OPTIONS, "coverage_output_generator")
    }

    pub fn coverage_enabled(&self) -> Result<bool, SlugConfigurationError> {
        self.core_bool("collect_code_coverage")
    }

    /// CoreOptions policy consumed by native filegroup's data-runfiles builder.
    pub fn filegroup_runfiles_for_data(&self) -> Result<bool, SlugConfigurationError> {
        self.core_bool("incompatible_filegroup_runfiles_for_data")
    }

    /// CoreOptions policy for native data prerequisites, independent of srcs runfiles.
    pub fn always_include_files_in_data(&self) -> Result<bool, SlugConfigurationError> {
        self.core_bool("incompatible_always_include_files_in_data")
    }

    pub fn check_visibility(&self) -> Result<bool, SlugConfigurationError> {
        self.core_bool("check_visibility")
    }

    pub fn min_param_file_size(&self) -> Result<i32, SlugConfigurationError> {
        const OPTION: &str = "min_param_file_size";
        match self.option_value(CORE_OPTIONS, OPTION)? {
            OptionValue::Native(NativeOccurrence::Scalar(NativeValue::Int(value))) => Ok(*value),
            _ => Err(SlugConfigurationError::UnexpectedNativeInteger { option: OPTION }),
        }
    }

    /// The admitted artifact layout merges genfiles into the bin root.
    pub fn merge_genfiles_directory(&self) -> Result<bool, SlugConfigurationError> {
        self.native_bool(CORE_OPTIONS, "incompatible_merge_genfiles_directory")
    }

    /// The tracked Host observation is used only when the selected platform
    /// supplies no OS constraint. Do not infer it from target CPU/path flavor.
    pub fn execution_host_os(&self) -> Result<ActionEnvironmentHostOs, SlugConfigurationError> {
        self.0
            .action_environment_host
            .as_ref()
            .map(ActionEnvironmentHost::os)
            .ok_or(SlugConfigurationError::MissingExecutionHostOs)
    }

    /// Admit only the selected platform's default shell. Bazel's shell option
    /// and process-latched BAZEL_SH both override that default, so neither can
    /// be silently ignored when retaining a configured shell action.
    pub fn require_unoverridden_shell(&self) -> Result<(), SlugConfigurationError> {
        if !matches!(
            self.option_value(SHELL_OPTIONS, "shell_executable")?,
            OptionValue::Native(NativeOccurrence::Absent)
        ) {
            return Err(SlugConfigurationError::ActionEnvironment {
                reason: "explicit shell_executable is deferred",
            });
        }
        let host = self.0.action_environment_host.as_ref().ok_or(
            SlugConfigurationError::ActionEnvironment {
                reason: "missing retained Host facts",
            },
        )?;
        if host.bazel_sh().is_some() {
            return Err(SlugConfigurationError::ActionEnvironment {
                reason: "BAZEL_SH shell override is deferred",
            });
        }
        Ok(())
    }

    pub fn cpp_custom_malloc_label(
        &self,
    ) -> Result<Option<CanonicalLabel>, SlugConfigurationError> {
        self.validate_cpp_field_state()?;
        self.native_label(CPP_OPTIONS, "custom_malloc")
    }

    pub fn projection(&self) -> SlugConfigurationProjection {
        self.0.projection
    }

    /// Exact bytes fed to the Slug-native configuration projection.  These are
    /// not Bazel checksum or ActionKey bytes.
    pub fn canonical_bytes(&self) -> &[u8] {
        self.canonical_bytes_backing()
    }

    /// Borrow the allocation that owns the complete canonical encoding.
    pub fn canonical_bytes_backing(&self) -> &Arc<[u8]> {
        &self.0.canonical_bytes
    }

    /// Share the retained bytes returned by [`Self::canonical_bytes`].
    pub fn shared_canonical_bytes(&self) -> Arc<[u8]> {
        Arc::clone(self.canonical_bytes_backing())
    }

    pub fn option_count(&self) -> usize {
        self.0.options.len()
    }

    pub(super) fn action_environment_host(&self) -> Option<&ActionEnvironmentHost> {
        self.0.action_environment_host.as_ref()
    }

    #[cfg(test)]
    pub(super) fn option_records(&self) -> &[OptionRecord] {
        &self.0.options
    }

    /// Match Bazel `config_setting(values=..., define_values=...)` predicates
    /// against the already-retained typed native configuration.
    pub fn matches_config_setting(
        &self,
        values: &[(CompactString, CompactString)],
        define_values: &[(CompactString, CompactString)],
    ) -> Result<bool, super::matching::NativeConfigSettingMatchError> {
        super::matching::matches(&self.0.options, values, define_values)
    }

    pub(super) fn validate_cpp_field_state(&self) -> Result<(), SlugConfigurationError> {
        let optimize = self.cpp_text("fdo_optimize")?;
        if optimize.is_some_and(|value| !value.starts_with("//")) {
            return Err(SlugConfigurationError::InvalidCppConfiguration {
                reason: "fdo_optimize must be a // label while absolute profiles are disabled",
            });
        }
        let profile = self.cpp_label("fdo_profile")?.is_some();
        if optimize.is_some() && profile {
            return Err(SlugConfigurationError::InvalidCppConfiguration {
                reason: "fdo_optimize and fdo_profile may not both be set",
            });
        }
        if self.cpp_text_present("fdo_instrument")? && (optimize.is_some() || profile) {
            return Err(SlugConfigurationError::InvalidCppConfiguration {
                reason: "fdo_instrument may not be combined with FDO optimization",
            });
        }
        Ok(())
    }

    fn cpp_fdo_optimize_label(&self) -> Result<Option<CanonicalLabel>, SlugConfigurationError> {
        self.cpp_text("fdo_optimize")?
            .map(|value| CanonicalLabel::parse(&format!("@@{value}")))
            .transpose()
            .map_err(|_| SlugConfigurationError::InvalidCppConfiguration {
                reason: "fdo_optimize is not a valid // label",
            })
    }

    fn effective_xbinary_label(&self) -> Result<Option<CanonicalLabel>, SlugConfigurationError> {
        if self.cpp_text_present("fdo_optimize")?
            || self.cpp_text_present("fdo_instrument")?
            || self.cpp_label("fdo_profile")?.is_some()
            || self.core_bool("collect_code_coverage")?
        {
            Ok(None)
        } else {
            self.cpp_label("xbinary_fdo")
        }
    }

    pub(super) fn cpp_text(
        &self,
        name: &'static str,
    ) -> Result<Option<&str>, SlugConfigurationError> {
        match self.option_value(CPP_OPTIONS, name)? {
            OptionValue::Native(NativeOccurrence::Absent) => Ok(None),
            OptionValue::Native(NativeOccurrence::Scalar(NativeValue::Text(value))) => {
                Ok(Some(value.as_str()))
            }
            _ => Err(SlugConfigurationError::InvalidCppConfiguration {
                reason: "a C++ text option has an invalid retained value",
            }),
        }
    }

    fn cpp_text_present(&self, name: &'static str) -> Result<bool, SlugConfigurationError> {
        self.cpp_text(name).map(|value| value.is_some())
    }

    pub(super) fn cpp_label(
        &self,
        name: &'static str,
    ) -> Result<Option<CanonicalLabel>, SlugConfigurationError> {
        self.native_label(CPP_OPTIONS, name)
    }

    fn native_label(
        &self,
        class_name: &'static str,
        name: &'static str,
    ) -> Result<Option<CanonicalLabel>, SlugConfigurationError> {
        match self.option_value(class_name, name)? {
            OptionValue::Label(None) => Ok(None),
            OptionValue::Label(Some(LabelValue::Label(value))) => value
                .canonical()
                .ok_or(SlugConfigurationError::NonVisibleNativeLabel { option: name })
                .map(Some),
            _ => Err(SlugConfigurationError::UnexpectedNativeLabel { option: name }),
        }
    }

    fn core_bool(&self, name: &'static str) -> Result<bool, SlugConfigurationError> {
        self.native_bool(CORE_OPTIONS, name)
    }

    pub(super) fn native_bool(
        &self,
        class_name: &'static str,
        name: &'static str,
    ) -> Result<bool, SlugConfigurationError> {
        match self.option_value(class_name, name)? {
            OptionValue::Native(NativeOccurrence::Scalar(NativeValue::Bool(value))) => Ok(*value),
            _ => Err(SlugConfigurationError::UnexpectedNativeBoolean { option: name }),
        }
    }

    pub(super) fn option_value(
        &self,
        class_name: &'static str,
        canonical_name: &'static str,
    ) -> Result<&OptionValue, SlugConfigurationError> {
        self.0
            .options
            .iter()
            .find(|record| {
                record.class_name == class_name && record.canonical_name == canonical_name
            })
            .map(|record| &record.value)
            .ok_or(SlugConfigurationError::UnknownNativeOption)
    }
}

fn command_native_descriptor(
    canonical_name: &'static str,
) -> Result<(usize, &'static NativeOptionDescriptor), SlugConfigurationError> {
    NATIVE_OPTION_DESCRIPTORS
        .iter()
        .enumerate()
        .find(|(_, descriptor)| {
            descriptor.class_name == "com.google.devtools.build.lib.analysis.PlatformOptions"
                && descriptor.canonical_name == canonical_name
        })
        .ok_or(SlugConfigurationError::UnknownNativeOption)
}

fn typed_native_command_descriptor(
    option: NativeCommandOption,
) -> Result<(usize, &'static NativeOptionDescriptor), SlugConfigurationError> {
    let class_name = match option {
        NativeCommandOption::Define
        | NativeCommandOption::CollectCodeCoverage
        | NativeCommandOption::CheckVisibility
        | NativeCommandOption::IncompatibleFilegroupRunfilesForData
        | NativeCommandOption::IncompatibleAlwaysIncludeFilesInData
        | NativeCommandOption::CompilationMode
        | NativeCommandOption::HostCompilationMode
        | NativeCommandOption::Features
        | NativeCommandOption::HostFeatures
        | NativeCommandOption::Stamp
        | NativeCommandOption::ActionEnv
        | NativeCommandOption::HostActionEnv => CORE_OPTIONS,
        NativeCommandOption::CoverageOutputGenerator => COVERAGE_OPTIONS,
        NativeCommandOption::IncompatibleStrictActionEnv => STRICT_ACTION_ENV_OPTIONS,
        _ => CPP_OPTIONS,
    };
    NATIVE_OPTION_DESCRIPTORS
        .iter()
        .enumerate()
        .find(|(_, descriptor)| {
            descriptor.class_name == class_name
                && descriptor.canonical_name == option.canonical_name()
        })
        .ok_or(SlugConfigurationError::UnknownNativeOption)
}

fn native_command_input<'a>(
    option: NativeCommandOption,
    raw_value: Option<&'a str>,
    negated: bool,
) -> Result<&'a str, SlugConfigurationError> {
    let invalid = || SlugConfigurationError::InvalidCommandNativeOption {
        option: option.canonical_name(),
    };
    match (option.is_boolean(), raw_value, negated) {
        (true, None, false) => Ok("true"),
        (true, None, true) => Ok("false"),
        (true, Some(value), false) => Ok(value),
        (false, Some(value), false) => Ok(value),
        _ => Err(invalid()),
    }
}

fn apply_typed_native_command_occurrence(
    base: &SlugConfiguration,
    updates: &mut Vec<(usize, OptionValue)>,
    option: NativeCommandOption,
    raw_value: Option<&str>,
    negated: bool,
    label_context: OptionLabelContext<'_>,
) -> Result<(), SlugConfigurationError> {
    let input = native_command_input(option, raw_value, negated)?;
    apply_native_command_option(base, updates, option, input, label_context)?;
    let (_, descriptor) = typed_native_command_descriptor(option)?;
    let mut first_error = None;
    for (implicit, input) in implicit_command_requirements(descriptor)? {
        if let Err(error) =
            apply_native_command_option(base, updates, implicit, input, label_context)
        {
            first_error.get_or_insert(error);
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn apply_native_command_option(
    base: &SlugConfiguration,
    updates: &mut Vec<(usize, OptionValue)>,
    option: NativeCommandOption,
    input: &str,
    label_context: OptionLabelContext<'_>,
) -> Result<(), SlugConfigurationError> {
    let (index, descriptor) = typed_native_command_descriptor(option)?;
    let value = if label_convert::classify(descriptor).is_some() {
        OptionValue::Label(
            label_convert::convert_label_occurrence(descriptor, input, label_context).map_err(
                |_| SlugConfigurationError::InvalidCommandNativeOption {
                    option: option.canonical_name(),
                },
            )?,
        )
    } else {
        OptionValue::Native(
            super::convert::convert_occurrence(descriptor, input).map_err(|_| {
                SlugConfigurationError::InvalidCommandNativeOption {
                    option: option.canonical_name(),
                }
            })?,
        )
    };
    let value = if descriptor.allow_multiple {
        let current = updates
            .iter()
            .rev()
            .find_map(|(candidate, value)| (*candidate == index).then_some(value))
            .unwrap_or(&base.0.options[index].value);
        append_native_command_occurrence(current, value, option.canonical_name())?
    } else {
        value
    };
    updates.push((index, value));
    Ok(())
}

fn append_native_command_occurrence(
    current: &OptionValue,
    next: OptionValue,
    option: &'static str,
) -> Result<OptionValue, SlugConfigurationError> {
    let mut values = match current {
        OptionValue::Native(NativeOccurrence::Absent) => Vec::new(),
        OptionValue::Native(NativeOccurrence::Scalar(value)) => vec![value.clone()],
        OptionValue::Native(NativeOccurrence::List(values)) => values.0.to_vec(),
        _ => return Err(SlugConfigurationError::InvalidCommandNativeOption { option }),
    };
    match next {
        OptionValue::Native(NativeOccurrence::Absent) => {}
        OptionValue::Native(NativeOccurrence::Scalar(value)) => values.push(value),
        OptionValue::Native(NativeOccurrence::List(next)) => values.extend(next.0.iter().cloned()),
        _ => return Err(SlugConfigurationError::InvalidCommandNativeOption { option }),
    }
    Ok(OptionValue::Native(NativeOccurrence::List(NativeValues(
        Arc::from(values),
    ))))
}

fn implicit_command_requirements(
    descriptor: &'static NativeOptionDescriptor,
) -> Result<Vec<(NativeCommandOption, &'static str)>, SlugConfigurationError> {
    let Some(raw) = descriptor.implicit_requirements else {
        return Ok(Vec::new());
    };
    let body = raw
        .strip_prefix('{')
        .and_then(|value| value.strip_suffix('}'))
        .ok_or(SlugConfigurationError::InvalidCommandNativeOption {
            option: descriptor.canonical_name,
        })?;
    let mut requirements = Vec::new();
    for quoted in body.split(',') {
        let flag = quoted
            .trim()
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .and_then(|value| value.strip_prefix("--"))
            .ok_or(SlugConfigurationError::InvalidCommandNativeOption {
                option: descriptor.canonical_name,
            })?;
        let (name, input) =
            flag.split_once('=')
                .ok_or(SlugConfigurationError::InvalidCommandNativeOption {
                    option: descriptor.canonical_name,
                })?;
        let option = NativeCommandOption::from_name(name).ok_or(
            SlugConfigurationError::InvalidCommandNativeOption {
                option: descriptor.canonical_name,
            },
        )?;
        requirements.push((option, input));
    }
    Ok(requirements)
}

fn dedupe_keeping_last(values: &mut Vec<NativeValue>) {
    let mut unique = Vec::with_capacity(values.len());
    for value in values.drain(..).rev() {
        if !unique.contains(&value) {
            unique.push(value);
        }
    }
    unique.reverse();
    *values = unique;
}

impl Hash for SlugConfiguration {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // This is a structural hash, not the projection's digest.  Writing the
        // exact canonical bytes also preserves the RegexFilter semantic Eq.
        state.write(self.canonical_bytes());
    }
}

impl PartialOrd for SlugConfiguration {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SlugConfiguration {
    fn cmp(&self, other: &Self) -> Ordering {
        self.canonical_bytes().cmp(other.canonical_bytes())
    }
}

impl StrongHash for SlugConfiguration {
    fn strong_hash<H: Hasher>(&self, state: &mut H) {
        // strong_hash is deliberately just an adapter around the reviewed
        // canonical byte grammar; its derive grammar is not this identity.
        state.write(self.canonical_bytes());
    }
}

fn default_option(
    descriptor: &NativeOptionDescriptor,
    ordinal: u32,
    auto_cpu: AutoCpuToken,
    path_flavor: HostPathFlavor,
) -> Result<OptionValue, SlugConfigurationError> {
    match (descriptor.class_name, descriptor.canonical_name) {
        ("com.google.devtools.build.lib.analysis.PlatformOptions", "platform_mappings") => {
            // The empty PlatformMappingKey has no path separators to normalize,
            // but requiring the flavor preserves the converter's fail-closed
            // Host boundary for future non-empty admitted values.
            let _ = path_flavor;
            Ok(OptionValue::Native(NativeOccurrence::Scalar(
                NativeValue::Text(CompactString::new("")),
            )))
        }
        (
            "com.google.devtools.build.lib.analysis.ShellConfiguration.Options",
            "shell_executable",
        ) => Ok(OptionValue::Native(NativeOccurrence::Absent)),
        ("com.google.devtools.build.lib.analysis.config.CoreOptions", "cpu" | "host_cpu") => {
            Ok(OptionValue::Native(NativeOccurrence::Scalar(
                NativeValue::Text(CompactString::new(auto_cpu.as_str())),
            )))
        }
        (
            "com.google.devtools.build.lib.analysis.test.TestConfiguration.TestOptions",
            "default_test_resources",
        ) => Ok(OptionValue::Native(NativeOccurrence::Absent)),
        (
            _,
            "modify_execution_info"
            | "host_per_file_copt"
            | "per_file_copt"
            | "per_file_ltobackendopt",
        ) if descriptor.raw_default == "\"null\"" && descriptor.allow_multiple => Ok(
            OptionValue::Native(NativeOccurrence::List(NativeValues(Arc::from([])))),
        ),
        _ if label_convert::classify(descriptor).is_some() => {
            let value = label_convert::materialize_label_default(
                descriptor,
                OptionLabelContext::FirstRoundCanonical,
            )
            .map_err(|error| match error {
                LabelConvertError::Invalid | LabelConvertError::Unsupported => {
                    SlugConfigurationError::InvalidLabelDefault { ordinal }
                }
            })?;
            Ok(OptionValue::Label(value))
        }
        _ if label_convert::classify_mixed(descriptor).is_some() => {
            let value = label_convert::materialize_mixed_default(
                descriptor,
                OptionLabelContext::FirstRoundCanonical,
            )
            .map_err(|_| SlugConfigurationError::InvalidLabelDefault { ordinal })?;
            Ok(OptionValue::Mixed(value))
        }
        _ => materialize_default(descriptor)
            .map_err(|error| match error {
                ConvertError::Unsupported => {
                    SlugConfigurationError::UnsupportedDescriptor { ordinal }
                }
                ConvertError::Invalid => SlugConfigurationError::InvalidDefault { ordinal },
            })
            .map(|value| {
                OptionValue::Native(match value {
                    None => NativeOccurrence::Absent,
                    Some(NativeValue::List(values)) if descriptor.allow_multiple => {
                        NativeOccurrence::List(values)
                    }
                    Some(value) => NativeOccurrence::Scalar(value),
                })
            }),
    }
}

fn finish_configuration(
    kind: SlugConfigurationKind,
    options: Arc<[OptionRecord]>,
    starlark_options: StarlarkOptions,
    action_environment_host: Option<ActionEnvironmentHost>,
) -> SlugConfiguration {
    let provisional = SlugConfigurationData {
        kind,
        options: options.dupe(),
        starlark_options: starlark_options.clone(),
        action_environment_host: action_environment_host.dupe(),
        canonical_bytes: Arc::from([]),
        projection: SlugConfigurationProjection([0; 32]),
    };
    let canonical_bytes: Arc<[u8]> = Arc::from(canonical_bytes(&provisional));
    let projection = SlugConfigurationProjection(
        SlugConfigurationProjection::commitment_for_bytes(&canonical_bytes),
    );
    SlugConfiguration(Arc::new(SlugConfigurationData {
        kind,
        options,
        starlark_options,
        action_environment_host,
        canonical_bytes,
        projection,
    }))
}

fn canonical_bytes(data: &SlugConfigurationData) -> Vec<u8> {
    let mut encoder = Encoder::default();
    encoder.bytes(PROJECTION_MAGIC);
    encoder.u16(PROJECTION_VERSION);
    encoder.field(0x0001, |root| {
        root.field(0x0010, |kind| kind.field(data.kind.tag(), |_| {}));
        root.field(0x0011, |options| {
            options.u64(u64::try_from(data.options.len()).expect("option count fits u64"));
            for record in data.options.iter() {
                options.field(0x0100, |entry| {
                    entry.field(0x0101, |value| value.u32(record.ordinal));
                    entry.field(0x0102, |value| value.raw_text(record.class_name));
                    entry.field(0x0103, |value| value.raw_text(record.canonical_name));
                    entry.field(0x0104, |value| value.option_value(&record.value));
                });
            }
        });
        root.field(0x0012, |options| {
            options.u64(
                u64::try_from(data.starlark_options.iter().len())
                    .expect("Starlark option count fits u64"),
            );
            for option in data.starlark_options.iter() {
                options.field(0x0600, |entry| {
                    entry.field(0x0610, |label| {
                        label.raw_text(&option.label.stable_serialize())
                    });
                    entry.field(0x0611, |value| value.starlark_option_value(&option.value));
                    entry.field(0x0612, |scope| scope.field(option.scope.tag(), |_| {}));
                });
            }
        });
        if let Some(host) = &data.action_environment_host {
            root.field(0x0013, |field| field.action_environment_host(host));
        }
    });
    encoder.into_bytes()
}

#[derive(Default)]
struct Encoder(Vec<u8>);

impl Encoder {
    fn into_bytes(self) -> Vec<u8> {
        self.0
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    fn u16(&mut self, value: u16) {
        self.bytes(&value.to_be_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.bytes(&value.to_be_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes(&value.to_be_bytes());
    }

    fn i32(&mut self, value: i32) {
        self.bytes(&value.to_be_bytes());
    }

    fn i64(&mut self, value: i64) {
        self.bytes(&value.to_be_bytes());
    }

    fn raw_text(&mut self, value: &str) {
        self.bytes(value.as_bytes());
    }

    fn field(&mut self, tag: u16, write: impl FnOnce(&mut Self)) {
        self.u16(tag);
        // Keep offsets because nested field writers can grow the buffer.
        let length_start = self.0.len();
        self.u64(0);
        let payload_start = self.0.len();
        write(self);
        let length = u64::try_from(self.0.len() - payload_start).expect("payload length fits u64");
        self.0[length_start..payload_start].copy_from_slice(&length.to_be_bytes());
    }

    fn option_value(&mut self, value: &OptionValue) {
        match value {
            OptionValue::Native(value) => {
                self.field(0x0200, |field| field.native_occurrence(value))
            }
            OptionValue::Label(value) => {
                self.field(0x0201, |field| field.label_occurrence(value.as_ref()))
            }
            OptionValue::Mixed(value) => {
                self.field(0x0202, |field| field.mixed_occurrence(value.as_ref()))
            }
        }
    }

    fn starlark_option_value(&mut self, value: &StarlarkOptionValue) {
        match value {
            StarlarkOptionValue::Label(value) => {
                self.field(0x0625, |field| field.raw_text(&value.stable_serialize()))
            }
            StarlarkOptionValue::Integer(value) => {
                self.field(0x0620, |field| field.bytes(&value.to_signed_bytes_be()))
            }
            StarlarkOptionValue::Boolean(value) => {
                self.field(0x0621, |field| field.bytes(&[u8::from(*value)]))
            }
            StarlarkOptionValue::String(value) => self.field(0x0622, |field| field.raw_text(value)),
            StarlarkOptionValue::StringList(values) => self.field(0x0623, |field| {
                field.sequence(values, 0x0640, |item, value| item.raw_text(value));
            }),
            StarlarkOptionValue::StringSet(values) => self.field(0x0624, |field| {
                field.sequence(values, 0x0640, |item, value| item.raw_text(value));
            }),
        }
    }

    fn action_environment_host(&mut self, host: &ActionEnvironmentHost) {
        self.field(0x0700, |field| field.field(host.os() as u16, |_| {}));
        if let Some(value) = host.bazel_sh() {
            self.field(0x0701, |field| field.raw_text(value));
        }
        if let Some(value) = host.path() {
            self.field(0x0702, |field| field.raw_text(value));
        }
        if let Some(value) = host.system_root() {
            self.field(0x0703, |field| field.raw_text(value));
        }
    }

    fn sequence<T>(&mut self, values: &[T], tag: u16, write: impl Fn(&mut Self, &T)) {
        self.u64(u64::try_from(values.len()).expect("sequence length fits u64"));
        for value in values {
            self.field(tag, |field| write(field, value));
        }
    }

    fn native_occurrence(&mut self, value: &NativeOccurrence) {
        match value {
            NativeOccurrence::Absent => self.field(0x0210, |_| {}),
            NativeOccurrence::Scalar(value) => {
                self.field(0x0211, |field| field.native_value(value))
            }
            NativeOccurrence::List(values) => self.field(0x0212, |field| {
                field.u64(u64::try_from(values.len()).expect("list length fits u64"));
                for value in values.iter() {
                    field.field(0x0370, |item| item.native_value(value));
                }
            }),
        }
    }

    fn native_value(&mut self, value: &NativeValue) {
        match value {
            NativeValue::Bool(value) => {
                self.field(0x0300, |field| field.bytes(&[u8::from(*value)]))
            }
            NativeValue::Int(value) => self.field(0x0301, |field| field.i32(*value)),
            NativeValue::Text(value) => self.field(0x0302, |field| field.raw_text(value)),
            NativeValue::Tri(value) => self.field(0x0303, |field| {
                field.field(
                    match value {
                        TriState::Auto => 0x0310,
                        TriState::Yes => 0x0311,
                        TriState::No => 0x0312,
                    },
                    |_| {},
                )
            }),
            NativeValue::Enum(value) => self.field(0x0304, |field| {
                field.field(enum_family_tag(value.family), |_| {});
                field.field(0x0330, |member| member.raw_text(&value.member));
            }),
            NativeValue::Duration(value) => self.field(0x0305, |field| {
                field.field(0x0380, |seconds| seconds.i64(value.seconds));
                field.field(0x0381, |nanos| nanos.u32(value.nanos));
            }),
            NativeValue::Dotted(value) => self.field(0x0306, |field| field.raw_text(value)),
            NativeValue::Entry(key, value) => self.field(0x0307, |field| {
                field.field(0x0390, |key_field| key_field.raw_text(key));
                field.field(0x0391, |value_field| value_field.raw_text(value));
            }),
            NativeValue::Env(value) => self.field(0x0308, |field| match value {
                EnvValue::Set(key, value) => field.field(0x0340, |set| {
                    set.field(0x0343, |key_field| key_field.raw_text(key));
                    set.field(0x0344, |value_field| value_field.raw_text(value));
                }),
                EnvValue::Inherit(value) => field.field(0x0341, |inherit| {
                    inherit.field(0x0345, |name| name.raw_text(value));
                }),
                EnvValue::Unset(value) => field.field(0x0342, |unset| {
                    unset.field(0x0345, |name| name.raw_text(value));
                }),
            }),
            NativeValue::Shard(value) => self.field(0x0309, |field| match value {
                ShardValue::Explicit => field.field(0x0350, |_| {}),
                ShardValue::Disabled => field.field(0x0351, |_| {}),
                ShardValue::Forced(value) => field.field(0x0352, |forced| {
                    forced.field(0x0353, |number| number.i32(*value));
                }),
            }),
            NativeValue::Runs(value) => self.field(0x030a, |field| {
                field.field(0x03a0, |runs| runs.i32(value.positive_runs().get()));
            }),
            NativeValue::RegexFilterDefault(value) => self.field(0x030b, |field| {
                // Eq/Ord are semantic-only, so source spelling is intentionally omitted.
                field.field(
                    match value.semantic {
                        RegexFilterDefaultSemantic::ExcludeAll => 0x0360,
                        RegexFilterDefaultSemantic::InstrumentationDefault => 0x0361,
                    },
                    |_| {},
                );
            }),
            NativeValue::List(values) => self.field(0x030c, |field| {
                field.sequence(values, 0x0370, |item, value| item.native_value(value));
            }),
            NativeValue::OrderedMap(values) => self.field(0x030d, |field| {
                field.u64(u64::try_from(values.len()).expect("map length fits u64"));
                for (key, value) in values.iter() {
                    field.field(0x0371, |pair| {
                        pair.field(0x0372, |key_field| key_field.native_value(key));
                        pair.field(0x0373, |value_field| value_field.native_value(value));
                    });
                }
            }),
        }
    }

    fn label_occurrence(&mut self, value: Option<&LabelValue>) {
        match value {
            None => self.field(0x0400, |_| {}),
            Some(value) => self.field(0x0401, |field| field.label_value(value)),
        }
    }

    fn label_value(&mut self, value: &LabelValue) {
        match value {
            LabelValue::Label(value) => self.field(0x0410, |field| {
                field.field(0x0420, |label| label.raw_text(&value.unambiguous_form()));
            }),
            LabelValue::Labels(values) => self.field(0x0411, |field| {
                field.u64(u64::try_from(values.0.len()).expect("label count fits u64"));
                for value in values.0.iter() {
                    field.field(0x0421, |item| {
                        item.field(0x0420, |label| label.raw_text(&value.unambiguous_form()));
                    });
                }
            }),
            LabelValue::LabelToStringEntry(value) => self.field(0x0412, |field| {
                field.field(0x0422, |label| {
                    label.raw_text(&value.label.unambiguous_form())
                });
                field.field(0x0423, |text| text.raw_text(&value.value));
            }),
            LabelValue::LabelMap(values) => self.field(0x0413, |field| {
                field.u64(u64::try_from(values.0.len()).expect("map length fits u64"));
                for (key, value) in values.0.iter() {
                    field.field(0x0424, |pair| {
                        pair.field(0x0425, |key_field| key_field.raw_text(key));
                        match value {
                            None => pair.field(0x0426, |_| {}),
                            Some(label) => pair.field(0x0427, |present| {
                                present
                                    .field(0x0420, |item| item.raw_text(&label.unambiguous_form()));
                            }),
                        }
                    });
                }
            }),
            LabelValue::FlagAlias(value) => self.field(0x0414, |field| {
                field.field(0x0428, |entry| {
                    entry.field(0x0429, |alias| alias.raw_text(&value.alias));
                    entry.field(0x042a, |label| {
                        label.raw_text(&value.label.unambiguous_form())
                    });
                });
            }),
        }
    }

    fn mixed_occurrence(&mut self, value: Option<&MixedValue>) {
        match value {
            None => self.field(0x0500, |_| {}),
            Some(value) => self.field(0x0501, |field| field.mixed_value(value)),
        }
    }

    fn mixed_value(&mut self, value: &MixedValue) {
        match value {
            MixedValue::CustomFlag(value) => self.field(0x0511, |field| field.raw_text(value)),
            MixedValue::RunUnder(value) => self.field(0x0510, |field| match value {
                label_convert::RunUnder::Label {
                    original,
                    suffix,
                    label,
                } => field.field(0x0520, |label_variant| {
                    label_variant.field(0x0522, |field| field.raw_text(original));
                    label_variant.field(0x0523, |field| {
                        field.sequence(&suffix.0, 0x0526, |item, value| item.raw_text(value));
                    });
                    label_variant.field(0x0524, |field| field.raw_text(&label.unambiguous_form()));
                }),
                label_convert::RunUnder::Command {
                    original,
                    suffix,
                    command,
                } => field.field(0x0521, |command_variant| {
                    command_variant.field(0x0522, |field| field.raw_text(original));
                    command_variant.field(0x0523, |field| {
                        field.sequence(&suffix.0, 0x0526, |item, value| item.raw_text(value));
                    });
                    command_variant.field(0x0525, |field| field.raw_text(command));
                }),
            }),
        }
    }
}

fn enum_family_tag(value: EnumFamily) -> u16 {
    match value {
        EnumFamily::StrictDeps => 0x0320,
        EnumFamily::Exec => 0x0321,
        EnumFamily::OutputName => 0x0322,
        EnumFamily::OutputPaths => 0x0323,
        EnumFamily::Include => 0x0324,
        EnumFamily::Android => 0x0325,
        EnumFamily::Apk => 0x0326,
        EnumFamily::Merger => 0x0327,
        EnumFamily::MergerOrder => 0x0328,
        EnumFamily::Apple => 0x0329,
        EnumFamily::Dynamic => 0x032a,
        EnumFamily::Classpath => 0x032b,
        EnumFamily::OneVersion => 0x032c,
        EnumFamily::Cancel => 0x032d,
        EnumFamily::Compilation => 0x032e,
        EnumFamily::Strip => 0x032f,
    }
}

#[cfg(test)]
mod compile_input_tests;

#[cfg(test)]
mod toolchain_provider_tests;

#[cfg(test)]
mod tests {
    use std::hash::Hash;
    use std::hash::Hasher;
    use std::sync::Arc;

    use super::*;
    use crate::native::host::HostConversionInputs;

    #[derive(Default)]
    struct RecordingHasher(Vec<u8>);

    impl Hasher for RecordingHasher {
        fn finish(&self) -> u64 {
            0
        }

        fn write(&mut self, bytes: &[u8]) {
            self.0.extend_from_slice(bytes);
        }
    }

    fn host(auto_cpu: AutoCpuToken, path_flavor: HostPathFlavor) -> HostConversionInputs {
        HostConversionInputs::new(
            Some(auto_cpu),
            Some(path_flavor),
            None,
            Arc::from([]),
            Arc::from([]),
        )
        .unwrap()
    }

    #[test]
    fn default_configuration_materializes_all_pinned_descriptors() {
        let configuration =
            SlugConfiguration::default_target(&host(AutoCpuToken::K8, HostPathFlavor::Unix))
                .unwrap();
        assert_eq!(configuration.option_count(), 341);
        assert_eq!(configuration.kind(), SlugConfigurationKind::Target);
    }

    #[test]
    fn merge_genfiles_projection_reads_structural_boolean() {
        let base = SlugConfiguration::default_target(&host(AutoCpuToken::K8, HostPathFlavor::Unix))
            .unwrap();
        assert!(base.merge_genfiles_directory().unwrap());
        let mut options = base.0.options.to_vec();
        options
            .iter_mut()
            .find(|option| {
                option.class_name == CORE_OPTIONS
                    && option.canonical_name == "incompatible_merge_genfiles_directory"
            })
            .unwrap()
            .value = OptionValue::Native(NativeOccurrence::Scalar(NativeValue::Bool(false)));
        let split = finish_configuration(
            base.0.kind,
            options.into(),
            base.0.starlark_options.dupe(),
            base.0.action_environment_host.dupe(),
        );
        assert!(!split.merge_genfiles_directory().unwrap());
        assert_ne!(base, split);
    }

    #[test]
    fn canonical_field_lengths_cover_only_their_payload() {
        let payload = [0x5a; 513];
        let mut encoder = Encoder::default();
        encoder.bytes(b"prefix");
        encoder.field(0x1234, |outer| {
            outer.bytes(b"A");
            outer.field(0x1235, |child| child.bytes(&payload));
            outer.field(0x1236, |_| {});
            outer.bytes(b"Z");
        });
        encoder.field(0x1237, |sibling| sibling.bytes(b"B"));

        let expected = [
            b"prefix".as_slice(),
            &0x1234u16.to_be_bytes(),
            &535u64.to_be_bytes(),
            b"A",
            &0x1235u16.to_be_bytes(),
            &513u64.to_be_bytes(),
            &payload,
            &0x1236u16.to_be_bytes(),
            &0u64.to_be_bytes(),
            b"Z",
            &0x1237u16.to_be_bytes(),
            &1u64.to_be_bytes(),
            b"B",
        ]
        .concat();
        assert_eq!(encoder.into_bytes(), expected);
    }

    #[test]
    fn projection_is_full_namespaced_and_stable_for_equal_structure() {
        let first =
            SlugConfiguration::default_target(&host(AutoCpuToken::K8, HostPathFlavor::Unix))
                .unwrap();
        let second =
            SlugConfiguration::default_target(&host(AutoCpuToken::K8, HostPathFlavor::Unix))
                .unwrap();
        assert_eq!(first, second);
        assert_eq!(first.projection(), second.projection());
        assert_eq!(
            hex::encode(first.projection().as_bytes()),
            "fffe28602c6d30adb3f8bb9e72adfcabad773522f5dc6bc3c719167f60b1cd43"
        );
        assert_eq!(&first.canonical_bytes()[..10], b"slugcfg\0\0\x02");
        assert_eq!(&first.canonical_bytes()[10..12], &0x0001u16.to_be_bytes());
        assert_eq!(
            first.projection().display_token().len(),
            "slugcfg-v2:".len() + 64
        );
        assert_eq!(
            first.projection().path_component().len(),
            "slugcfg-v2-".len() + 64
        );
        assert!(
            first
                .projection()
                .display_token()
                .starts_with("slugcfg-v2:")
        );
    }

    #[test]
    fn cpu_kind_and_starlark_options_are_structural_and_domain_separated() {
        let base = SlugConfiguration::default_target(&host(AutoCpuToken::K8, HostPathFlavor::Unix))
            .unwrap();
        let cpu_changed =
            SlugConfiguration::default_target(&host(AutoCpuToken::Aarch64, HostPathFlavor::Unix))
                .unwrap();
        let setting = base.with_starlark_option(StarlarkOption::string(
            CanonicalLabel::parse("@@//:setting").unwrap(),
            "command",
            StarlarkOptionScope::Default,
        ));
        let other_label = CanonicalLabel::parse("@@//attr:base_string_setting").unwrap();
        let other_setting = base.with_starlark_option(StarlarkOption::string(
            other_label.clone(),
            "command",
            StarlarkOptionScope::Default,
        ));
        assert_ne!(base.projection(), cpu_changed.projection());
        assert_ne!(base.projection(), setting.projection());
        assert_ne!(setting.projection(), other_setting.projection());
        assert_eq!(
            other_setting
                .starlark_options()
                .get(&other_label)
                .unwrap()
                .label(),
            &other_label
        );
        assert_ne!(
            base.projection(),
            SlugConfiguration::default_exec(&host(AutoCpuToken::K8, HostPathFlavor::Unix))
                .unwrap()
                .projection()
        );
    }

    #[test]
    fn role_projection_preserves_structural_options_without_host_reobservation() {
        let target = SlugConfiguration::default_target(
            &host(AutoCpuToken::K8, HostPathFlavor::Unix).with_action_environment_host(
                ActionEnvironmentHost::without_environment(ActionEnvironmentHostOs::Linux),
            ),
        )
        .unwrap()
        .with_starlark_option(StarlarkOption::string(
            CanonicalLabel::parse("@@//settings:mode").unwrap(),
            "fast",
            StarlarkOptionScope::Universal,
        ));
        let exec = target.to_exec().unwrap();

        assert_eq!(exec.kind(), SlugConfigurationKind::Exec);
        assert_eq!(exec.option_count(), target.option_count());
        assert_eq!(exec.starlark_options(), target.starlark_options());
        assert_ne!(exec.projection(), target.projection());
        assert_eq!(exec, target.to_exec().unwrap());
        assert_eq!(
            exec.to_exec(),
            Err(SlugConfigurationError::ExecProjectionRequiresTarget {
                actual: SlugConfigurationKind::Exec,
            })
        );
    }

    #[test]
    fn starlark_option_map_is_sorted_typed_and_set_normalized() {
        let a = CanonicalLabel::parse("@@//settings:a").unwrap();
        let b = CanonicalLabel::parse("@@//settings:b").unwrap();
        let options = StarlarkOptions::try_from_entries(vec![
            StarlarkOption::new(
                b.clone(),
                StarlarkOptionValue::StringList(Arc::from([
                    CompactString::new("x"),
                    CompactString::new("x"),
                ])),
                StarlarkOptionScope::Target,
            ),
            StarlarkOption::new(
                a.clone(),
                StarlarkOptionValue::StringSet(Arc::from([
                    CompactString::new("z"),
                    CompactString::new("a"),
                    CompactString::new("z"),
                ])),
                StarlarkOptionScope::Universal,
            ),
        ])
        .unwrap();
        assert_eq!(
            options
                .iter()
                .map(StarlarkOption::label)
                .collect::<Vec<_>>(),
            vec![&a, &b]
        );
        assert_eq!(
            options.get(&a).unwrap().value(),
            &StarlarkOptionValue::string_set(["a", "z"])
        );
        assert_eq!(
            options.get(&b).unwrap().value(),
            &StarlarkOptionValue::string_list(["x", "x"])
        );
        assert_eq!(
            StarlarkOptions::try_from_entries(vec![
                StarlarkOption::string(a.clone(), "first", StarlarkOptionScope::Default),
                StarlarkOption::string(a.clone(), "second", StarlarkOptionScope::Default),
            ]),
            Err(SlugConfigurationError::DuplicateStarlarkOption)
        );

        let forward = StarlarkOptions::try_from_entries(vec![
            StarlarkOption::string(a.clone(), "a", StarlarkOptionScope::Default),
            StarlarkOption::string(b.clone(), "b", StarlarkOptionScope::Universal),
        ])
        .unwrap();
        let reverse = StarlarkOptions::try_from_entries(vec![
            StarlarkOption::string(b, "b", StarlarkOptionScope::Universal),
            StarlarkOption::string(a, "a", StarlarkOptionScope::Default),
        ])
        .unwrap();
        assert_eq!(forward, reverse);
        assert_eq!(forward.cmp(&reverse), Ordering::Equal);
        let mut forward_hash = RecordingHasher::default();
        let mut reverse_hash = RecordingHasher::default();
        forward.hash(&mut forward_hash);
        reverse.hash(&mut reverse_hash);
        assert_eq!(forward_hash.0, reverse_hash.0);
    }

    #[test]
    fn all_starlark_value_and_scope_tags_are_structurally_distinct() {
        let base = SlugConfiguration::default_target(
            &host(AutoCpuToken::K8, HostPathFlavor::Unix).with_action_environment_host(
                ActionEnvironmentHost::without_environment(ActionEnvironmentHostOs::Linux),
            ),
        )
        .unwrap();
        let label = CanonicalLabel::parse("@@//settings:value").unwrap();
        let values = [
            StarlarkOptionValue::Integer(
                BigInt::parse_bytes(b"1234567890123456789012345678901234567890", 10).unwrap(),
            ),
            StarlarkOptionValue::Boolean(false),
            StarlarkOptionValue::Label(CanonicalLabel::parse("@@//pkg:target").unwrap()),
            StarlarkOptionValue::string(""),
            StarlarkOptionValue::string_list(std::iter::empty::<&str>()),
            StarlarkOptionValue::string_set(std::iter::empty::<&str>()),
        ];
        let projections = values.map(|value| {
            base.with_starlark_option(StarlarkOption::new(
                label.clone(),
                value,
                StarlarkOptionScope::Default,
            ))
            .projection()
        });
        for (index, left) in projections.iter().enumerate() {
            for right in projections.iter().skip(index + 1) {
                assert_ne!(left, right);
            }
        }
        let scopes = [
            StarlarkOptionScope::Default,
            StarlarkOptionScope::Universal,
            StarlarkOptionScope::Target,
            StarlarkOptionScope::Project,
        ];
        let scope_projections = scopes.map(|scope| {
            base.with_starlark_option(StarlarkOption::string(label.clone(), "value", scope))
                .projection()
        });
        for (index, left) in scope_projections.iter().enumerate() {
            for right in scope_projections.iter().skip(index + 1) {
                assert_ne!(left, right);
            }
        }
        for scope in [StarlarkOptionScope::Default, StarlarkOptionScope::Universal] {
            let carried =
                base.with_starlark_option(StarlarkOption::string(label.clone(), "value", scope));
            assert!(
                carried
                    .to_exec()
                    .unwrap()
                    .starlark_options()
                    .get(&label)
                    .is_some()
            );
        }
        let target = base.with_starlark_option(StarlarkOption::string(
            label.clone(),
            "value",
            StarlarkOptionScope::Target,
        ));
        assert!(
            target
                .to_exec()
                .unwrap()
                .starlark_options()
                .get(&label)
                .is_none()
        );
        let project = base.with_starlark_option(StarlarkOption::string(
            label.clone(),
            "value",
            StarlarkOptionScope::Project,
        ));
        assert!(
            project
                .to_exec()
                .unwrap()
                .starlark_options()
                .get(&label)
                .is_some()
        );
    }

    #[test]
    fn label_options_preserve_typed_identity_and_exec_restoration() {
        let base = SlugConfiguration::default_target(
            &host(AutoCpuToken::K8, HostPathFlavor::Unix).with_action_environment_host(
                ActionEnvironmentHost::without_environment(ActionEnvironmentHostOs::Linux),
            ),
        )
        .unwrap();
        let flag = CanonicalLabel::parse("@@//settings:flag").unwrap();
        let value = CanonicalLabel::parse("@@repo+//pkg:tool").unwrap();
        let make = |value, scope| {
            base.with_starlark_option(StarlarkOption::new(flag.clone(), value, scope))
        };
        let label = make(
            StarlarkOptionValue::Label(value.clone()),
            StarlarkOptionScope::Default,
        );
        let same_text = make(
            StarlarkOptionValue::string(value.stable_serialize()),
            StarlarkOptionScope::Default,
        );
        assert_ne!(label, same_text);
        assert_ne!(label.canonical_bytes(), same_text.canonical_bytes());
        for other in ["@@repo+//pkg:other", "@@other+//pkg:tool"] {
            let other = make(
                StarlarkOptionValue::Label(CanonicalLabel::parse(other).unwrap()),
                StarlarkOptionScope::Default,
            );
            assert_ne!(label, other);
            assert_ne!(label.canonical_bytes(), other.canonical_bytes());
        }
        for scope in [StarlarkOptionScope::Default, StarlarkOptionScope::Universal] {
            let configured = make(StarlarkOptionValue::Label(value.clone()), scope);
            for exec in [
                configured.to_exec().unwrap(),
                configured
                    .to_exec_for_platform(&configured.host_platform_label().unwrap())
                    .unwrap(),
            ] {
                assert_eq!(
                    exec.starlark_options().get(&flag),
                    configured.starlark_options().get(&flag)
                );
            }
            assert_eq!(configured.without_starlark_option(&flag), base);
        }
        let mut mapping = slug_identity_v2::RepositoryMapping::new(
            slug_identity_v2::RepositoryMappingId::new("label-option-provenance").unwrap(),
        );
        mapping.insert(
            slug_identity_v2::ApparentRepoName::parse("@visible").unwrap(),
            slug_identity_v2::CanonicalRepoName::parse("@@repo+").unwrap(),
        );
        let mapped = slug_identity_v2::ApparentLabel::parse("@visible//pkg:tool")
            .unwrap()
            .resolve(&mapping);
        assert!(mapped.mapping_id().is_some());
        assert_eq!(
            make(
                StarlarkOptionValue::Label(mapped),
                StarlarkOptionScope::Default
            ),
            label
        );
    }

    #[test]
    fn starlark_option_maps_are_compact_and_clone_the_arc() {
        assert_eq!(
            std::mem::size_of::<StarlarkOptions>(),
            std::mem::size_of::<Arc<[StarlarkOption]>>()
        );
        let label = CanonicalLabel::parse("@@//settings:value").unwrap();
        let empty = StarlarkOptions::default();
        let singleton = empty.with(StarlarkOption::string(
            label.clone(),
            "value",
            StarlarkOptionScope::Default,
        ));
        let mixed = singleton.with(StarlarkOption::new(
            CanonicalLabel::parse("@@//settings:list").unwrap(),
            StarlarkOptionValue::string_list(["a", "a"]),
            StarlarkOptionScope::Universal,
        ));
        for options in [&empty, &singleton, &mixed] {
            let cloned = options.dupe();
            assert_eq!(options.0.as_ptr(), cloned.0.as_ptr());
        }
        let normalized = empty.with(StarlarkOption::new(
            label,
            StarlarkOptionValue::StringSet(Arc::from([
                CompactString::new("z"),
                CompactString::new("a"),
                CompactString::new("z"),
            ])),
            StarlarkOptionScope::Default,
        ));
        assert_eq!(
            normalized.iter().next().unwrap().value(),
            &StarlarkOptionValue::string_set(["a", "z"])
        );
    }

    #[test]
    fn semantic_regex_seed_does_not_leak_original_spelling_into_identity() {
        let descriptor = &NATIVE_OPTION_DESCRIPTORS[6];
        let base = SlugConfiguration::default_target(&host(AutoCpuToken::K8, HostPathFlavor::Unix))
            .unwrap();
        let mut data = (*base.0).clone();
        let mut options = data.options.as_ref().to_vec();
        let OptionValue::Native(NativeOccurrence::Scalar(NativeValue::RegexFilterDefault(seed))) =
            &options[6].value
        else {
            panic!("expected regex seed");
        };
        assert_eq!(descriptor.canonical_name, "toolchain_resolution_debug");
        options[6].value =
            OptionValue::Native(NativeOccurrence::Scalar(NativeValue::RegexFilterDefault(
                RegexFilterDefaultSeed::new("different spelling", seed.semantic),
            )));
        data.options = Arc::from(options);
        let changed = finish_configuration(
            data.kind,
            data.options,
            data.starlark_options,
            data.action_environment_host,
        );
        assert_eq!(base, changed);
        assert_eq!(base.projection(), changed.projection());
        let mut first = RecordingHasher::default();
        let mut second = RecordingHasher::default();
        base.hash(&mut first);
        changed.hash(&mut second);
        assert_eq!(first.0, base.canonical_bytes());
        assert_eq!(first.0, second.0);
    }

    #[test]
    fn absent_required_host_facts_fail_closed() {
        let missing =
            HostConversionInputs::new(None, None, None, Arc::from([]), Arc::from([])).unwrap();
        assert_eq!(
            SlugConfiguration::default_target(&missing),
            Err(SlugConfigurationError::MissingAutoCpu)
        );
    }

    #[test]
    fn configured_action_environment_rejects_deferred_option_mutation() {
        let host = host(AutoCpuToken::K8, HostPathFlavor::Unix).with_action_environment_host(
            super::super::host::ActionEnvironmentHost::without_environment(
                super::super::host::ActionEnvironmentHostOs::Linux,
            ),
        );
        let base = SlugConfiguration::default_target(&host).unwrap();
        let mutate = |class_name, canonical_name, value| {
            let mut data = base.0.as_ref().clone();
            let mut options = data.options.as_ref().to_vec();
            options
                .iter_mut()
                .find(|record| {
                    record.class_name == class_name && record.canonical_name == canonical_name
                })
                .unwrap()
                .value = OptionValue::Native(NativeOccurrence::Scalar(value));
            data.options = Arc::from(options);
            finish_configuration(
                data.kind,
                data.options,
                data.starlark_options,
                data.action_environment_host,
            )
        };
        let runfiles = mutate(
            CORE_OPTIONS,
            "enable_runfiles",
            NativeValue::Tri(TriState::Yes),
        );
        assert_eq!(
            runfiles.configured_action_environment(),
            Err(SlugConfigurationError::ActionEnvironment {
                reason: "explicit enable_runfiles is deferred",
            })
        );
        let shell = mutate(
            "com.google.devtools.build.lib.analysis.ShellConfiguration.Options",
            "shell_executable",
            NativeValue::Text("/bin/sh".into()),
        );
        assert_eq!(
            shell.configured_action_environment(),
            Err(SlugConfigurationError::ActionEnvironment {
                reason: "explicit shell_executable is deferred",
            })
        );
        assert_eq!(base.require_unoverridden_shell(), Ok(()));
        assert_eq!(
            shell.require_unoverridden_shell(),
            Err(SlugConfigurationError::ActionEnvironment {
                reason: "explicit shell_executable is deferred",
            })
        );
    }

    #[test]
    fn process_latched_bazel_sh_is_structural_and_default_shell_requires_absence() {
        use super::super::host::ActionEnvironmentHost;
        use super::super::host::ActionEnvironmentHostOs;

        let base_host = host(AutoCpuToken::K8, HostPathFlavor::Unix);
        let make = |bazel_sh| {
            SlugConfiguration::default_target(&base_host.with_action_environment_host(
                ActionEnvironmentHost::non_windows(ActionEnvironmentHostOs::Linux, bazel_sh),
            ))
            .unwrap()
        };
        let absent_a = make(None);
        let present = make(Some("/bin/bash"));
        let empty = make(Some(""));
        let absent_c = make(None);

        assert_eq!(absent_a, absent_c);
        assert_eq!(absent_a.canonical_bytes(), absent_c.canonical_bytes());
        assert_eq!(absent_a.projection(), absent_c.projection());
        assert_ne!(absent_a, present);
        assert_ne!(absent_a.canonical_bytes(), present.canonical_bytes());
        assert_ne!(absent_a.projection(), present.projection());
        assert_ne!(absent_a, empty);
        assert_ne!(present, empty);
        assert_eq!(absent_a.require_unoverridden_shell(), Ok(()));
        for configuration in [&present, &empty] {
            assert_eq!(
                configuration.require_unoverridden_shell(),
                Err(SlugConfigurationError::ActionEnvironment {
                    reason: "BAZEL_SH shell override is deferred",
                })
            );
        }
    }
}

#[cfg(test)]
#[path = "cpp_grte_top_tests.rs"]
mod cpp_grte_top_tests;

#[cfg(test)]
#[path = "cpp_implementation_deps_tests.rs"]
mod cpp_implementation_deps_tests;

#[cfg(test)]
#[path = "cpp_start_end_lib_tests.rs"]
mod cpp_start_end_lib_tests;

#[cfg(test)]
#[path = "configuration/make_variable_tests.rs"]
mod make_variable_tests;
