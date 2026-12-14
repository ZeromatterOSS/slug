/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

//! Loading-owned, unconfigured attribute metadata.
//!
//! These values deliberately retain configurable structure.  In particular,
//! they are not an alternate spelling of a rule's aggregate dependency list:
//! Stage 8 will project reachable labels from this representation.

use std::fmt;
use std::sync::Arc;

use allocative::Allocative;
use compact_str::CompactString;
use slug_build_api_v2::ProviderIdentity;
use slug_configuration_v2::HostPathFlavor;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;
use starlark::values::FrozenValue;

use crate::bzl_module::BzlModuleIdentity;
use crate::bzl_module::BzlModuleSourceProvenance;

pub(crate) mod owner_metadata;
pub(crate) mod owner_witness;
#[doc(hidden)]
pub use owner_witness::{write_attribute_kind, write_coerced_attribute};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative)]
pub enum AttributeKind {
    Label,
    LabelList,
    StringKeyedLabelDict,
    LabelKeyedStringDict,
    LabelListDict,
    Output,
    OutputList,
    String,
    StringList,
    StringListDict,
    Boolean,
    Integer,
    IntegerList,
    StringDict,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
enum FileTypes {
    NoFiles,
    AnyFile,
    Suffixes(Arc<[CompactString]>),
}

/// Immutable direct-file and single-artifact policy for label-bearing attributes.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct FileAdmissibility {
    file_types: FileTypes,
    single_artifact: bool,
}

impl FileAdmissibility {
    pub(crate) fn no_files() -> Self {
        Self {
            file_types: FileTypes::NoFiles,
            single_artifact: false,
        }
    }

    pub(crate) fn any_file() -> Self {
        Self {
            file_types: FileTypes::AnyFile,
            single_artifact: false,
        }
    }

    pub(crate) fn ordered_suffixes(suffixes: Arc<[CompactString]>) -> Self {
        Self {
            file_types: FileTypes::Suffixes(suffixes),
            single_artifact: false,
        }
    }

    pub(crate) fn with_single_artifact(mut self) -> Self {
        self.single_artifact = true;
        self
    }

    /// Whether direct-file validation is applicable.  Suffix matching remains
    /// the authority for a particular file, including an empty suffix list.
    pub fn admits_direct_file(&self) -> bool {
        !self.is_no_files()
    }

    pub fn single_artifact(&self) -> bool {
        self.single_artifact
    }

    pub fn is_no_files(&self) -> bool {
        matches!(self.file_types, FileTypes::NoFiles)
    }

    pub fn is_any_file(&self) -> bool {
        matches!(self.file_types, FileTypes::AnyFile)
    }

    pub fn suffixes(&self) -> Option<&[CompactString]> {
        match &self.file_types {
            FileTypes::Suffixes(suffixes) => Some(suffixes),
            FileTypes::NoFiles | FileTypes::AnyFile => None,
        }
    }

    pub fn matches_filename(&self, flavor: HostPathFlavor, filename: &str) -> bool {
        match &self.file_types {
            FileTypes::NoFiles => false,
            FileTypes::AnyFile => true,
            FileTypes::Suffixes(suffixes) => suffixes.iter().any(|suffix| match flavor {
                HostPathFlavor::Unix => filename.ends_with(suffix.as_str()),
                HostPathFlavor::Windows => filename
                    .get(filename.len().saturating_sub(suffix.len())..)
                    .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix.as_str())),
            }),
        }
    }
}

impl Default for FileAdmissibility {
    fn default() -> Self {
        Self::no_files()
    }
}

/// Bazel's rule-class predicate distinguishes an unspecified predicate from
/// an explicitly empty set. The retained slice is sorted and deduplicated so
/// declaration order and duplicate spellings do not affect semantic identity.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum RuleClassAdmissibility {
    Any,
    Only(Arc<[CompactString]>),
}

impl RuleClassAdmissibility {
    pub(crate) fn only(mut classes: Vec<CompactString>) -> Self {
        classes.sort_unstable();
        classes.dedup();
        Self::Only(classes.into())
    }

    pub(crate) fn classes(&self) -> Option<&Arc<[CompactString]>> {
        match self {
            Self::Any => None,
            Self::Only(classes) => Some(classes),
        }
    }
}

impl Default for RuleClassAdmissibility {
    fn default() -> Self {
        Self::Any
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum AllowedAttributeValues {
    None,
    Integer(Arc<[i32]>),
    String(Arc<[CompactString]>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative)]
#[repr(u8)]
pub(crate) enum AttributePropertyFlag {
    Mandatory,
    Executable,
    Undocumented,
    Taggable,
    OrderIndependent,
    StrictLabelChecking,
    DirectCompileTimeInput,
    NonEmpty,
    SingleArtifact,
    SilentRuleclassFilter,
    SkipAnalysisTimeFiletypeCheck,
    CheckAllowedValues,
    Nonconfigurable,
    ConfigurableAttrWasUserSet,
    SkipPrereqValidatorChecks,
    CheckConstraintsOverride,
    SkipConstraintsOverride,
    OutputLicenses,
    HasStarlarkDefinedTransition,
    HasAnalysisTestTransition,
    IsToolDependency,
    StarlarkDefined,
    SkipValidations,
    ForDependencyResolution,
    ForDependencyResolutionExplicitlySet,
}

impl AttributePropertyFlag {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "MANDATORY" => Self::Mandatory,
            "EXECUTABLE" => Self::Executable,
            "UNDOCUMENTED" => Self::Undocumented,
            "TAGGABLE" => Self::Taggable,
            "ORDER_INDEPENDENT" => Self::OrderIndependent,
            "STRICT_LABEL_CHECKING" => Self::StrictLabelChecking,
            "DIRECT_COMPILE_TIME_INPUT" => Self::DirectCompileTimeInput,
            "NON_EMPTY" => Self::NonEmpty,
            "SINGLE_ARTIFACT" => Self::SingleArtifact,
            "SILENT_RULECLASS_FILTER" => Self::SilentRuleclassFilter,
            "SKIP_ANALYSIS_TIME_FILETYPE_CHECK" => Self::SkipAnalysisTimeFiletypeCheck,
            "CHECK_ALLOWED_VALUES" => Self::CheckAllowedValues,
            "NONCONFIGURABLE" => Self::Nonconfigurable,
            "CONFIGURABLE_ATTR_WAS_USER_SET" => Self::ConfigurableAttrWasUserSet,
            "SKIP_PREREQ_VALIDATOR_CHECKS" => Self::SkipPrereqValidatorChecks,
            "CHECK_CONSTRAINTS_OVERRIDE" => Self::CheckConstraintsOverride,
            "SKIP_CONSTRAINTS_OVERRIDE" => Self::SkipConstraintsOverride,
            "OUTPUT_LICENSES" => Self::OutputLicenses,
            "HAS_STARLARK_DEFINED_TRANSITION" => Self::HasStarlarkDefinedTransition,
            "HAS_ANALYSIS_TEST_TRANSITION" => Self::HasAnalysisTestTransition,
            "IS_TOOL_DEPENDENCY" => Self::IsToolDependency,
            "STARLARK_DEFINED" => Self::StarlarkDefined,
            "SKIP_VALIDATIONS" => Self::SkipValidations,
            "FOR_DEPENDENCY_RESOLUTION" => Self::ForDependencyResolution,
            "FOR_DEPENDENCY_RESOLUTION_EXPLICITLY_SET" => {
                Self::ForDependencyResolutionExplicitlySet
            }
            _ => return None,
        })
    }

    const fn bit(self) -> u32 {
        1 << self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Allocative)]
pub(crate) struct AttributePropertyFlags(u32);

impl AttributePropertyFlags {
    pub(crate) fn insert(&mut self, flag: AttributePropertyFlag) {
        self.0 |= flag.bit();
    }

    pub(crate) fn remove(&mut self, flag: AttributePropertyFlag) {
        self.0 &= !flag.bit();
    }

    pub(crate) fn contains(self, flag: AttributePropertyFlag) -> bool {
        self.0 & flag.bit() != 0
    }

    #[cfg(test)]
    pub(crate) fn direct_compile_time_input(self) -> bool {
        self.contains(AttributePropertyFlag::DirectCompileTimeInput)
    }

    pub(crate) fn has_any_except(self, supported: &[AttributePropertyFlag]) -> bool {
        let supported = supported.iter().fold(0, |bits, flag| bits | flag.bit());
        self.0 & !supported != 0
    }

    #[cfg(test)]
    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub enum AttributeDependencyConfiguration {
    Target,
    Exec,
    ExecGroup(CompactString),
    Starlark(TransitionDefinition),
}

impl AttributeKind {
    pub(crate) fn reaches_labels(self) -> bool {
        !matches!(
            self,
            Self::String
                | Self::StringList
                | Self::StringListDict
                | Self::Boolean
                | Self::Integer
                | Self::IntegerList
                | Self::StringDict
        )
    }

    pub(crate) fn contributes_ordinary_dependencies(self) -> bool {
        matches!(
            self,
            Self::Label
                | Self::LabelList
                | Self::StringKeyedLabelDict
                | Self::LabelKeyedStringDict
                | Self::LabelListDict
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct AttributeSchema {
    declaration_name: CompactString,
    query_name: CompactString,
    kind: AttributeKind,
    mandatory: bool,
    configurable: bool,
    label_reachable: bool,
    order_independent: bool,
    ordinary_dependency: bool,
    builtin: bool,
    file_admissibility: FileAdmissibility,
    flags: AttributePropertyFlags,
    rule_class_admissibility: RuleClassAdmissibility,
    allowed_values: AllowedAttributeValues,
    allow_empty: bool,
    required_providers: Arc<[Arc<[ProviderIdentity]>]>,
    default: Option<Arc<CoercedAttributeValue>>,
    dependency_configuration: AttributeDependencyConfiguration,
    executable: bool,
}

impl AttributeSchema {
    pub(crate) fn new(
        declaration_name: impl Into<CompactString>,
        kind: AttributeKind,
        mandatory: bool,
        configurable: bool,
        default: Option<CoercedAttributeValue>,
    ) -> Self {
        let declaration_name = declaration_name.into();
        let query_name = declaration_name
            .strip_prefix('_')
            .map(|name| CompactString::from(format!("${name}")))
            .unwrap_or_else(|| declaration_name.clone());
        Self {
            declaration_name,
            query_name,
            kind,
            mandatory,
            configurable,
            label_reachable: kind.reaches_labels(),
            order_independent: false,
            ordinary_dependency: kind.contributes_ordinary_dependencies(),
            builtin: false,
            file_admissibility: FileAdmissibility::default(),
            flags: AttributePropertyFlags::default(),
            rule_class_admissibility: RuleClassAdmissibility::Any,
            allowed_values: AllowedAttributeValues::None,
            allow_empty: true,
            required_providers: Arc::from([]),
            default: default.map(Arc::new),
            dependency_configuration: AttributeDependencyConfiguration::Target,
            executable: false,
        }
    }

    /// Constructs one of Bazel's fixed RuleClass attributes.  User-declared
    /// Starlark attributes retain the ordinary `new` defaults above; built-ins
    /// carry their separately observable ordering and topology policy.
    pub(crate) fn builtin(
        declaration_name: impl Into<CompactString>,
        kind: AttributeKind,
        mandatory: bool,
        configurable: bool,
        default: Option<CoercedAttributeValue>,
        order_independent: bool,
        ordinary_dependency: bool,
    ) -> Self {
        let mut schema = Self::new(declaration_name, kind, mandatory, configurable, default);
        schema.order_independent = order_independent;
        schema.ordinary_dependency = ordinary_dependency;
        schema.builtin = true;
        schema
    }

    pub fn declaration_name(&self) -> &str {
        &self.declaration_name
    }
    pub fn query_name(&self) -> &str {
        &self.query_name
    }
    pub fn kind(&self) -> AttributeKind {
        self.kind
    }
    pub fn mandatory(&self) -> bool {
        self.mandatory
    }
    pub fn configurable(&self) -> bool {
        self.configurable
    }
    pub fn dependency_reachable(&self) -> bool {
        self.label_reachable
    }
    pub fn ordinary_dependency(&self) -> bool {
        self.ordinary_dependency
    }
    /// Whether ordinary rule completion imports this attribute's validations.
    /// Late-bound names have Bazel's `:` classification, unlike literal private
    /// defaults with `$` names. Their retained callable owner supplies this bit.
    /// Executable metadata alone is not a tool edge; the transition or explicit
    /// tool flag supplies that classification.
    pub fn propagates_validations(&self, late_bound: bool) -> bool {
        self.ordinary_dependency
            && (late_bound || !self.query_name.starts_with('$'))
            && !self.flags.contains(AttributePropertyFlag::SkipValidations)
            && !self.flags.contains(AttributePropertyFlag::IsToolDependency)
            && !matches!(
                self.dependency_configuration,
                AttributeDependencyConfiguration::Exec
                    | AttributeDependencyConfiguration::ExecGroup(_)
            )
    }
    pub fn is_builtin(&self) -> bool {
        self.builtin
    }
    pub fn file_admissibility(&self) -> &FileAdmissibility {
        &self.file_admissibility
    }
    pub(crate) fn order_independent(&self) -> bool {
        self.order_independent
    }
    pub fn direct_compile_time_input(&self) -> bool {
        self.flags
            .contains(AttributePropertyFlag::DirectCompileTimeInput)
    }
    pub fn skip_analysis_time_filetype_check(&self) -> bool {
        self.flags
            .contains(AttributePropertyFlag::SkipAnalysisTimeFiletypeCheck)
    }
    pub fn silent_ruleclass_filter(&self) -> bool {
        self.flags
            .contains(AttributePropertyFlag::SilentRuleclassFilter)
    }
    pub fn allowed_rule_classes(&self) -> Option<&Arc<[CompactString]>> {
        self.rule_class_admissibility.classes()
    }
    pub(crate) fn allowed_values(&self) -> &AllowedAttributeValues {
        &self.allowed_values
    }

    pub fn allow_empty(&self) -> bool {
        self.allow_empty
    }
    pub fn required_providers(&self) -> &Arc<[Arc<[ProviderIdentity]>]> {
        &self.required_providers
    }
    pub(crate) fn with_file_admissibility(mut self, file_admissibility: FileAdmissibility) -> Self {
        self.file_admissibility = file_admissibility;
        self
    }
    pub(crate) fn with_flags(mut self, flags: AttributePropertyFlags) -> Self {
        self.mandatory |= flags.contains(AttributePropertyFlag::Mandatory);
        self.executable |= flags.contains(AttributePropertyFlag::Executable);
        self.order_independent |= flags.contains(AttributePropertyFlag::OrderIndependent);
        self.allow_empty &= !flags.contains(AttributePropertyFlag::NonEmpty);
        self.configurable &= !flags.contains(AttributePropertyFlag::Nonconfigurable);
        if flags.contains(AttributePropertyFlag::SingleArtifact) {
            self.file_admissibility = self.file_admissibility.with_single_artifact();
        }
        self.flags = flags;
        self
    }
    pub(crate) fn with_allowed_values(mut self, values: AllowedAttributeValues) -> Self {
        self.allowed_values = values;
        self
    }

    pub(crate) fn with_rule_class_admissibility(
        mut self,
        admissibility: RuleClassAdmissibility,
    ) -> Self {
        self.rule_class_admissibility = admissibility;
        self
    }

    pub(crate) fn with_allow_empty(mut self, allow_empty: bool) -> Self {
        self.allow_empty = allow_empty;
        self
    }
    pub(crate) fn with_required_providers(
        mut self,
        providers: Arc<[Arc<[ProviderIdentity]>]>,
    ) -> Self {
        self.required_providers = providers;
        self
    }
    pub fn default(&self) -> Option<&CoercedAttributeValue> {
        self.default.as_deref()
    }
    pub fn dependency_configuration(&self) -> &AttributeDependencyConfiguration {
        &self.dependency_configuration
    }
    pub fn executable(&self) -> bool {
        self.executable
    }
    pub fn transition(&self) -> Option<&TransitionDefinition> {
        match &self.dependency_configuration {
            AttributeDependencyConfiguration::Starlark(transition) => Some(transition),
            AttributeDependencyConfiguration::Target
            | AttributeDependencyConfiguration::Exec
            | AttributeDependencyConfiguration::ExecGroup(_) => None,
        }
    }
    pub(crate) fn with_dependency_configuration(
        mut self,
        dependency_configuration: AttributeDependencyConfiguration,
        executable: bool,
    ) -> Self {
        self.dependency_configuration = dependency_configuration;
        self.executable = executable;
        self
    }
}

#[derive(Debug, Clone, Allocative)]
pub struct TransitionSetting {
    canonical: CanonicalLabel,
    declared: CompactString,
}

impl TransitionSetting {
    pub(crate) fn new(canonical: CanonicalLabel, declared: impl Into<CompactString>) -> Self {
        Self {
            canonical,
            declared: declared.into(),
        }
    }

    pub fn canonical(&self) -> &CanonicalLabel {
        &self.canonical
    }

    pub fn declared(&self) -> &str {
        &self.declared
    }

    pub fn is_native_option(&self) -> bool {
        self.canonical.package().repo().is_root()
            && self.canonical.package().package().as_str() == "command_line_option"
    }
}

impl PartialEq for TransitionSetting {
    fn eq(&self, other: &Self) -> bool {
        self.canonical == other.canonical && self.declared == other.declared
    }
}

impl Eq for TransitionSetting {}

/// Transition declaration whose executable borrows its loaded package's heaps.
#[derive(Clone, Allocative)]
pub struct TransitionDefinition {
    #[allocative(skip)]
    implementation: FrozenValue,
    inputs: Arc<[TransitionSetting]>,
    outputs: Arc<[TransitionSetting]>,
    definition_source: Arc<BzlModuleIdentity>,
    source_identities_by_filename: crate::source_table::CertifiedSourceTable,
}
impl TransitionDefinition {
    pub fn new(
        implementation: FrozenValue,
        inputs: Arc<[TransitionSetting]>,
        outputs: Arc<[TransitionSetting]>,
        definition_source: Arc<BzlModuleIdentity>,
        source_identities_by_filename: Arc<[(CompactString, BzlModuleSourceProvenance)]>,
    ) -> Result<Self, String> {
        let mut work = crate::bzl_module::semantic_evaluation::budget::Budget::default();
        work.charge(4, std::mem::size_of::<Self>())?;
        let table = crate::source_table::SourceTableCapture::from_raw(
            source_identities_by_filename,
            &mut work,
        );
        let table = table.certified(&mut work)?;
        Ok(Self::with_source_table(
            implementation,
            inputs,
            outputs,
            definition_source,
            table,
        ))
    }
    pub(crate) fn with_source_table(
        implementation: FrozenValue,
        inputs: Arc<[TransitionSetting]>,
        outputs: Arc<[TransitionSetting]>,
        definition_source: Arc<BzlModuleIdentity>,
        source_identities_by_filename: crate::source_table::CertifiedSourceTable,
    ) -> Self {
        Self {
            implementation,
            inputs,
            outputs,
            definition_source,
            source_identities_by_filename,
        }
    }

    pub(crate) fn charge_source_capture(
        &self,
        work: &mut crate::bzl_module::semantic_evaluation::budget::Budget,
    ) -> Result<(), String> {
        self.source_identities_by_filename.charge_capture(work)
    }
    #[cfg(test)]
    pub(crate) fn certified_source_table(&self) -> &crate::source_table::CertifiedSourceTable {
        &self.source_identities_by_filename
    }
    pub fn evaluation_context(
        &self,
    ) -> Result<crate::provider::TransitionEvaluationContext, String> {
        crate::provider::TransitionEvaluationContext::with_table(
            (*self.definition_source).clone(),
            &self.source_identities_by_filename,
        )
    }
    pub fn implementation(&self) -> FrozenValue {
        self.implementation
    }
    pub fn inputs(&self) -> &[TransitionSetting] {
        &self.inputs
    }
    pub fn outputs(&self) -> &[TransitionSetting] {
        &self.outputs
    }
    pub fn definition_source(&self) -> &Arc<BzlModuleIdentity> {
        &self.definition_source
    }
    pub fn source_identities_by_filename(
        &self,
    ) -> &crate::SourceTableRows {
        self.source_identities_by_filename.raw()
    }
}
impl fmt::Debug for TransitionDefinition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransitionDefinition")
            .field("defining_label", &self.definition_source.label)
            .field("inputs", &self.inputs)
            .field("outputs", &self.outputs)
            .field("sources", &self.source_identities_by_filename.raw().len())
            .finish_non_exhaustive()
    }
}

impl PartialEq for TransitionDefinition {
    fn eq(&self, other: &Self) -> bool {
        self.inputs == other.inputs
            && self.outputs == other.outputs
            && self.definition_source == other.definition_source
            && self.source_identities_by_filename == other.source_identities_by_filename
    }
}
impl Eq for TransitionDefinition {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative)]
pub enum AttributeProvenance {
    Explicit,
    Default,
    Implicit,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct AttributeValue {
    pub declaration_name: CompactString,
    pub provenance: AttributeProvenance,
    pub value: Arc<CoercedAttributeValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAttributeOrder {
    Ordered,
    OrderIndependent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeAttributePolicy {
    Callable,
    Implicit,
    Forced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeAttributeSchema {
    query_name: &'static str,
    kind: AttributeKind,
    order: NativeAttributeOrder,
    policy: NativeAttributePolicy,
}

impl NativeAttributeSchema {
    pub const fn query_name(self) -> &'static str {
        self.query_name
    }

    pub const fn kind(self) -> AttributeKind {
        self.kind
    }

    pub const fn order(self) -> NativeAttributeOrder {
        self.order
    }

    pub const fn policy(self) -> NativeAttributePolicy {
        self.policy
    }
}

macro_rules! native_schema {
    ($name:ident = [$($query_name:literal : $kind:ident, $order:ident, $policy:ident;)+]) => {
        static $name: &[NativeAttributeSchema] = &[
            $(NativeAttributeSchema {
                query_name: $query_name,
                kind: AttributeKind::$kind,
                order: NativeAttributeOrder::$order,
                policy: NativeAttributePolicy::$policy,
            },)+
        ];
    };
}

native_schema!(FILEGROUP_SCHEMA = [
    "name": String, Ordered, Callable;
    "visibility": LabelList, OrderIndependent, Callable;
    "transitive_configs": LabelList, OrderIndependent, Callable;
    "deprecation": String, Ordered, Callable;
    "tags": StringList, OrderIndependent, Callable;
    "generator_name": String, Ordered, Callable;
    "generator_function": String, Ordered, Callable;
    "generator_location": String, Ordered, Callable;
    "testonly": Boolean, Ordered, Callable;
    "features": StringList, OrderIndependent, Callable;
    ":action_listener": LabelList, Ordered, Implicit;
    "compatible_with": LabelList, Ordered, Callable;
    "restricted_to": LabelList, Ordered, Callable;
    "$config_dependencies": LabelList, Ordered, Implicit;
    "package_metadata": LabelList, Ordered, Callable;
    "aspect_hints": LabelList, Ordered, Callable;
    "licenses": StringList, Ordered, Callable;
    "distribs": StringList, Ordered, Callable;
    "target_compatible_with": LabelList, Ordered, Callable;
    "srcs": LabelList, Ordered, Callable;
    "output_group": String, Ordered, Callable;
    "data": LabelList, Ordered, Callable;
    "output_licenses": StringList, Ordered, Callable;
]);

native_schema!(ALIAS_SCHEMA = [
    "name": String, Ordered, Callable;
    "visibility": LabelList, OrderIndependent, Callable;
    "transitive_configs": LabelList, OrderIndependent, Callable;
    "deprecation": String, Ordered, Callable;
    "tags": StringList, OrderIndependent, Callable;
    "generator_name": String, Ordered, Callable;
    "generator_function": String, Ordered, Callable;
    "generator_location": String, Ordered, Callable;
    "testonly": Boolean, Ordered, Callable;
    "features": StringList, OrderIndependent, Callable;
    "compatible_with": LabelList, Ordered, Callable;
    "restricted_to": LabelList, Ordered, Callable;
    "$config_dependencies": LabelList, Ordered, Implicit;
    "package_metadata": LabelList, Ordered, Callable;
    "aspect_hints": LabelList, Ordered, Callable;
    "target_compatible_with": LabelList, Ordered, Callable;
    "actual": Label, Ordered, Callable;
]);

// Bazel 9.2 LabelBuildSettings.buildRuleClass and RuleClass.Builder.build:
// inherited NativeBuildRule attributes, then :alias/scope/default/help.
native_schema!(LABEL_FLAG_SCHEMA = [
    "name": String, Ordered, Callable;
    "visibility": LabelList, OrderIndependent, Callable;
    "transitive_configs": LabelList, OrderIndependent, Callable;
    "deprecation": String, Ordered, Callable;
    "tags": StringList, OrderIndependent, Callable;
    "generator_name": String, Ordered, Callable;
    "generator_function": String, Ordered, Callable;
    "generator_location": String, Ordered, Callable;
    "testonly": Boolean, Ordered, Callable;
    "features": StringList, OrderIndependent, Callable;
    "compatible_with": LabelList, Ordered, Callable;
    "restricted_to": LabelList, Ordered, Callable;
    "$config_dependencies": LabelList, Ordered, Implicit;
    "package_metadata": LabelList, Ordered, Callable;
    "aspect_hints": LabelList, Ordered, Callable;
    "target_compatible_with": LabelList, Ordered, Callable;
    ":alias": Label, Ordered, Implicit;
    "scope": String, Ordered, Callable;
    "build_setting_default": Label, Ordered, Callable;
    "help": String, Ordered, Callable;
]);

native_schema!(CONFIG_SETTING_SCHEMA = [
    "name": String, Ordered, Callable;
    "visibility": LabelList, OrderIndependent, Callable;
    "transitive_configs": LabelList, OrderIndependent, Callable;
    "deprecation": String, Ordered, Callable;
    "tags": StringList, OrderIndependent, Callable;
    "generator_name": String, Ordered, Callable;
    "generator_function": String, Ordered, Callable;
    "generator_location": String, Ordered, Callable;
    "testonly": Boolean, Ordered, Callable;
    "features": StringList, OrderIndependent, Callable;
    ":action_listener": LabelList, Ordered, Implicit;
    "$config_dependencies": LabelList, Ordered, Implicit;
    "package_metadata": LabelList, Ordered, Callable;
    "aspect_hints": LabelList, Ordered, Callable;
    "licenses": StringList, Ordered, Forced;
    "distribs": StringList, Ordered, Callable;
    "values": StringDict, Ordered, Callable;
    "define_values": StringDict, Ordered, Callable;
    "flag_values": LabelKeyedStringDict, Ordered, Callable;
    "constraint_values": LabelList, Ordered, Callable;
    ":flag_alias_settings": LabelList, Ordered, Implicit;
]);

native_schema!(TEST_SUITE_SCHEMA = [
    "name": String, Ordered, Callable;
    "visibility": LabelList, OrderIndependent, Callable;
    "transitive_configs": LabelList, OrderIndependent, Callable;
    "deprecation": String, Ordered, Callable;
    "tags": StringList, OrderIndependent, Callable;
    "generator_name": String, Ordered, Callable;
    "generator_function": String, Ordered, Callable;
    "generator_location": String, Ordered, Callable;
    "testonly": Boolean, Ordered, Callable;
    "features": StringList, OrderIndependent, Callable;
    ":action_listener": LabelList, Ordered, Implicit;
    "compatible_with": LabelList, Ordered, Callable;
    "restricted_to": LabelList, Ordered, Callable;
    "$config_dependencies": LabelList, Ordered, Implicit;
    "package_metadata": LabelList, Ordered, Callable;
    "aspect_hints": LabelList, Ordered, Callable;
    "licenses": StringList, Ordered, Callable;
    "distribs": StringList, Ordered, Callable;
    "target_compatible_with": LabelList, Ordered, Callable;
    "tests": LabelList, OrderIndependent, Callable;
    "$implicit_tests": LabelList, OrderIndependent, Implicit;
]);

native_schema!(CONSTRAINT_SETTING_SCHEMA = [
    "name": String, Ordered, Callable;
    "visibility": LabelList, OrderIndependent, Callable;
    "transitive_configs": LabelList, OrderIndependent, Callable;
    "deprecation": String, Ordered, Callable;
    "tags": StringList, OrderIndependent, Callable;
    "generator_name": String, Ordered, Callable;
    "generator_function": String, Ordered, Callable;
    "generator_location": String, Ordered, Callable;
    "testonly": Boolean, Ordered, Callable;
    "features": StringList, OrderIndependent, Callable;
    "$config_dependencies": LabelList, Ordered, Implicit;
    "aspect_hints": LabelList, Ordered, Callable;
    "licenses": StringList, Ordered, Callable;
    "distribs": StringList, Ordered, Callable;
    "default_constraint_value": Label, Ordered, Callable;
    "refines_constraint_value": Label, Ordered, Callable;
]);

native_schema!(CONSTRAINT_VALUE_SCHEMA = [
    "name": String, Ordered, Callable;
    "visibility": LabelList, OrderIndependent, Callable;
    "transitive_configs": LabelList, OrderIndependent, Callable;
    "deprecation": String, Ordered, Callable;
    "tags": StringList, OrderIndependent, Callable;
    "generator_name": String, Ordered, Callable;
    "generator_function": String, Ordered, Callable;
    "generator_location": String, Ordered, Callable;
    "testonly": Boolean, Ordered, Callable;
    "features": StringList, OrderIndependent, Callable;
    "$config_dependencies": LabelList, Ordered, Implicit;
    "aspect_hints": LabelList, Ordered, Callable;
    "licenses": StringList, Ordered, Callable;
    "distribs": StringList, Ordered, Callable;
    "constraint_setting": Label, Ordered, Callable;
]);

native_schema!(PLATFORM_SCHEMA = [
    "name": String, Ordered, Callable;
    "visibility": LabelList, OrderIndependent, Callable;
    "transitive_configs": LabelList, OrderIndependent, Callable;
    "deprecation": String, Ordered, Callable;
    "tags": StringList, OrderIndependent, Callable;
    "generator_name": String, Ordered, Callable;
    "generator_function": String, Ordered, Callable;
    "generator_location": String, Ordered, Callable;
    "testonly": Boolean, Ordered, Callable;
    "features": StringList, OrderIndependent, Callable;
    "$config_dependencies": LabelList, Ordered, Implicit;
    "aspect_hints": LabelList, Ordered, Callable;
    "licenses": StringList, Ordered, Callable;
    "distribs": StringList, Ordered, Callable;
    "constraint_values": LabelList, Ordered, Callable;
    "parents": LabelList, Ordered, Callable;
    "remote_execution_properties": String, Ordered, Callable;
    "exec_properties": StringDict, Ordered, Callable;
    "flags": StringList, Ordered, Callable;
    "missing_toolchain_error": String, Ordered, Callable;
    "required_settings": LabelList, Ordered, Callable;
    "check_toolchain_types": Boolean, Ordered, Callable;
    "allowed_toolchain_types": LabelList, Ordered, Callable;
]);

native_schema!(TOOLCHAIN_TYPE_SCHEMA = [
    "name": String, Ordered, Callable;
    "visibility": LabelList, OrderIndependent, Callable;
    "transitive_configs": LabelList, OrderIndependent, Callable;
    "deprecation": String, Ordered, Callable;
    "tags": StringList, OrderIndependent, Callable;
    "generator_name": String, Ordered, Callable;
    "generator_function": String, Ordered, Callable;
    "generator_location": String, Ordered, Callable;
    "testonly": Boolean, Ordered, Callable;
    "features": StringList, OrderIndependent, Callable;
    "compatible_with": LabelList, Ordered, Callable;
    "restricted_to": LabelList, Ordered, Callable;
    "$config_dependencies": LabelList, Ordered, Implicit;
    "package_metadata": LabelList, Ordered, Callable;
    "aspect_hints": LabelList, Ordered, Callable;
    "target_compatible_with": LabelList, Ordered, Callable;
    "no_match_error": String, Ordered, Callable;
]);

native_schema!(TOOLCHAIN_SCHEMA = [
    "name": String, Ordered, Callable;
    "visibility": LabelList, OrderIndependent, Callable;
    "transitive_configs": LabelList, OrderIndependent, Callable;
    "deprecation": String, Ordered, Callable;
    "tags": StringList, OrderIndependent, Callable;
    "generator_name": String, Ordered, Callable;
    "generator_function": String, Ordered, Callable;
    "generator_location": String, Ordered, Callable;
    "testonly": Boolean, Ordered, Callable;
    "features": StringList, OrderIndependent, Callable;
    "$config_dependencies": LabelList, Ordered, Implicit;
    "package_metadata": LabelList, Ordered, Callable;
    "aspect_hints": LabelList, Ordered, Callable;
    "licenses": StringList, Ordered, Callable;
    "distribs": StringList, Ordered, Callable;
    "target_compatible_with": LabelList, Ordered, Callable;
    "toolchain_type": Label, Ordered, Callable;
    "toolchain": Label, Ordered, Callable;
    "exec_compatible_with": LabelList, Ordered, Callable;
    "use_target_platform_constraints": Boolean, Ordered, Callable;
    "target_settings": LabelList, Ordered, Callable;
]);

// Bazel 9.2 JavaPluginsFlagAliasRule adds one private late-bound label list to
// NativeBuildRule. LabelListLateBoundDefault supplies [] during Loading.
native_schema!(JAVA_PLUGINS_FLAG_ALIAS_SCHEMA = [
    "name": String, Ordered, Callable;
    "visibility": LabelList, OrderIndependent, Callable;
    "transitive_configs": LabelList, OrderIndependent, Callable;
    "deprecation": String, Ordered, Callable;
    "tags": StringList, OrderIndependent, Callable;
    "generator_name": String, Ordered, Callable;
    "generator_function": String, Ordered, Callable;
    "generator_location": String, Ordered, Callable;
    "testonly": Boolean, Ordered, Callable;
    "features": StringList, OrderIndependent, Callable;
    ":action_listener": LabelList, Ordered, Implicit;
    "compatible_with": LabelList, Ordered, Callable;
    "restricted_to": LabelList, Ordered, Callable;
    "$config_dependencies": LabelList, Ordered, Implicit;
    "package_metadata": LabelList, Ordered, Callable;
    "aspect_hints": LabelList, Ordered, Callable;
    "licenses": StringList, Ordered, Callable;
    "distribs": StringList, Ordered, Callable;
    "target_compatible_with": LabelList, Ordered, Callable;
    ":java_plugins": LabelList, Ordered, Implicit;
]);

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative)]
pub enum NativeRuleClass {
    Filegroup,
    Alias,
    LabelFlag,
    ConfigSetting,
    TestSuite,
    ConstraintSetting,
    ConstraintValue,
    Platform,
    ToolchainType,
    Toolchain,
    JavaPluginsFlagAlias,
}

impl NativeRuleClass {
    pub const fn schema(self) -> &'static [NativeAttributeSchema] {
        match self {
            Self::Filegroup => FILEGROUP_SCHEMA,
            Self::Alias => ALIAS_SCHEMA,
            Self::LabelFlag => LABEL_FLAG_SCHEMA,
            Self::ConfigSetting => CONFIG_SETTING_SCHEMA,
            Self::TestSuite => TEST_SUITE_SCHEMA,
            Self::ConstraintSetting => CONSTRAINT_SETTING_SCHEMA,
            Self::ConstraintValue => CONSTRAINT_VALUE_SCHEMA,
            Self::Platform => PLATFORM_SCHEMA,
            Self::ToolchainType => TOOLCHAIN_TYPE_SCHEMA,
            Self::Toolchain => TOOLCHAIN_SCHEMA,
            Self::JavaPluginsFlagAlias => JAVA_PLUGINS_FLAG_ALIAS_SCHEMA,
        }
    }

    pub fn slot(self, name: &str) -> Option<(usize, NativeAttributeSchema)> {
        self.schema()
            .iter()
            .copied()
            .enumerate()
            .find(|(_, schema)| schema.query_name == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct NativeAttributeValue {
    pub provenance: AttributeProvenance,
    pub value: CoercedAttributeValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct NativeRuleAttributes {
    pub class: NativeRuleClass,
    values: Arc<[NativeAttributeValue]>,
}

impl NativeRuleAttributes {
    pub fn new(class: NativeRuleClass, values: Vec<NativeAttributeValue>) -> Self {
        assert_eq!(class.schema().len(), values.len());
        Self {
            class,
            values: values.into(),
        }
    }

    pub fn iter(
        &self,
    ) -> impl ExactSizeIterator<Item = (NativeAttributeSchema, &NativeAttributeValue)> {
        self.class.schema().iter().copied().zip(self.values.iter())
    }

    pub fn get(&self, name: &str) -> Option<(NativeAttributeSchema, &NativeAttributeValue)> {
        self.class
            .slot(name)
            .map(|(slot, schema)| (schema, &self.values[slot]))
    }

    pub(crate) fn values_mut(&mut self) -> &mut [NativeAttributeValue] {
        Arc::make_mut(&mut self.values)
    }
}

/// Immutable attribute data that an unconfigured query may inspect.
///
/// This stays owned by loading: query projections retain the already-coerced
/// value rather than creating a string rendering or a second attribute model.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct AttributeQueryValue {
    pub kind: AttributeKind,
    pub provenance: AttributeProvenance,
    pub value: CoercedAttributeValue,
}

impl AttributeValue {
    /// The labels produced by an explicit output attribute, excluding rule
    /// defaults, ordinary dependency labels and predeclared outputs.
    #[doc(hidden)]
    pub fn explicit_output_labels(
        &self,
        schema: &AttributeSchema,
    ) -> Option<&[CanonicalLabel]> {
        if self.provenance != AttributeProvenance::Explicit
            || self.declaration_name.as_str() != schema.declaration_name()
        {
            return None;
        }
        match (schema.kind(), self.value.as_ref()) {
            (AttributeKind::Output, CoercedAttributeValue::Output(label)) => {
                Some(std::slice::from_ref(label))
            }
            (AttributeKind::OutputList, CoercedAttributeValue::OutputList(labels)) => Some(labels),
            _ => None,
        }
    }

    pub fn query_value(&self, schema: &AttributeSchema) -> AttributeQueryValue {
        debug_assert_eq!(self.declaration_name, schema.declaration_name());
        AttributeQueryValue {
            kind: schema.kind(),
            provenance: self.provenance,
            value: self.value.as_ref().clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub enum CoercedAttributeValue {
    /// Bazel's optional scalar-label default is null; it is not a label.
    None,
    Label(Arc<CanonicalLabel>),
    LabelList(Arc<[Arc<CanonicalLabel>]>),
    String(CompactString),
    StringList(Arc<[CompactString]>),
    StringListDict(Arc<[(CompactString, Arc<[CompactString]>)]>),
    Boolean(bool),
    Integer(i32),
    IntegerList(Arc<[i32]>),
    StringDict(Arc<[(CompactString, CompactString)]>),
    StringKeyedLabelDict(Arc<[(CompactString, CanonicalLabel)]>),
    LabelKeyedStringDict(Arc<[(CanonicalLabel, CompactString)]>),
    LabelListDict(Arc<[(CompactString, Arc<[CanonicalLabel]>)]>),
    Output(CanonicalLabel),
    OutputList(Arc<[CanonicalLabel]>),
    Selector {
        /// Condition labels deliberately remain separate from branch values;
        /// `getReachableLabels(..., false)` excludes these keys.
        branches: Arc<[(CanonicalLabel, Arc<CoercedAttributeValue>)]>,
        default: Option<Arc<CoercedAttributeValue>>,
        /// Custom diagnostic for a selector with no matching branch or default.
        no_match_error: Option<Arc<str>>,
    },
    Concatenation(Arc<CoercedAttributeValue>, Arc<CoercedAttributeValue>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttrCandidateError {
    left: &'static str,
    right: &'static str,
}

impl fmt::Display for AttrCandidateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "cannot concatenate attribute candidate types {} and {}",
            self.left, self.right
        )
    }
}

impl std::error::Error for AttrCandidateError {}

trait LabelVisitor<'a> {
    fn visit(&mut self, label: &'a CanonicalLabel);

    fn visit_shared(&mut self, label: &'a Arc<CanonicalLabel>) {
        self.visit(label);
    }

    fn visit_each(&mut self, labels: impl Iterator<Item = &'a CanonicalLabel>) {
        labels.for_each(|label| self.visit(label));
    }
}

impl<'a, F: FnMut(&'a CanonicalLabel)> LabelVisitor<'a> for F {
    fn visit(&mut self, label: &'a CanonicalLabel) {
        self(label);
    }
}

struct ClonedLabels<'a>(&'a mut Vec<CanonicalLabel>);

impl<'a> LabelVisitor<'a> for ClonedLabels<'_> {
    fn visit(&mut self, label: &'a CanonicalLabel) {
        self.0.push(label.clone());
    }

    fn visit_each(&mut self, labels: impl Iterator<Item = &'a CanonicalLabel>) {
        self.0.extend(labels.cloned());
    }
}

struct LabelOwners<'a, F>(&'a mut F);

impl<'a, F: FnMut(Arc<CanonicalLabel>)> LabelVisitor<'a> for LabelOwners<'_, F> {
    fn visit(&mut self, label: &'a CanonicalLabel) {
        (self.0)(Arc::new(label.clone()));
    }

    fn visit_shared(&mut self, label: &'a Arc<CanonicalLabel>) {
        (self.0)(label.clone());
    }
}

impl CoercedAttributeValue {
    pub fn label(label: CanonicalLabel) -> Self {
        Self::Label(Arc::new(label))
    }

    pub fn label_list(labels: impl IntoIterator<Item = CanonicalLabel>) -> Self {
        Self::LabelList(labels.into_iter().map(Arc::new).collect())
    }

    /// Returns the selector condition labels reachable from this retained
    /// expression, in first-seen order. Selector keys are configuration
    /// dependencies, not ordinary labels from branch values.
    pub fn selector_key_labels(&self) -> Vec<CanonicalLabel> {
        fn collect(value: &CoercedAttributeValue, labels: &mut Vec<CanonicalLabel>) {
            match value {
                CoercedAttributeValue::Selector { branches, default, .. } => {
                    for (condition, branch) in branches.iter() {
                        if !labels.contains(condition) {
                            labels.push(condition.clone());
                        }
                        collect(branch, labels);
                    }
                    if let Some(default) = default {
                        collect(default, labels);
                    }
                }
                CoercedAttributeValue::Concatenation(left, right) => {
                    collect(left, labels);
                    collect(right, labels);
                }
                _ => {}
            }
        }

        let mut labels = Vec::new();
        collect(self, &mut labels);
        labels
    }

    /// Reports emptiness for Bazel collection attribute values. Scalars and
    /// unresolved expressions are not collection values.
    pub fn collection_is_empty(&self) -> Option<bool> {
        Some(match self {
            Self::IntegerList(values) => values.is_empty(),
            Self::StringList(values) => values.is_empty(),
            Self::LabelList(values) => values.is_empty(),
            Self::OutputList(values) => values.is_empty(),
            Self::StringDict(values) => values.is_empty(),
            Self::StringListDict(values) => values.is_empty(),
            Self::StringKeyedLabelDict(values) => values.is_empty(),
            Self::LabelKeyedStringDict(values) => values.is_empty(),
            Self::LabelListDict(values) => values.is_empty(),
            _ => return None,
        })
    }

    /// Concatenates two already-resolved values using the retained attribute
    /// type as the single owner of Bazel's typed `+` behavior.
    pub fn concatenate_resolved(&self, right: &Self) -> Result<Self, AttrCandidateError> {
        fn merged<K: Clone + PartialEq, V: Clone>(
            left: &[(K, V)],
            right: &[(K, V)],
        ) -> Arc<[(K, V)]> {
            let mut result = left.to_vec();
            for (key, value) in right {
                if let Some((_, existing)) = result.iter_mut().find(|(existing, _)| existing == key)
                {
                    *existing = value.clone();
                } else {
                    result.push((key.clone(), value.clone()));
                }
            }
            result.into()
        }

        let shape = |value: &Self| match value {
            Self::String(_) => "string",
            Self::LabelList(_)
            | Self::StringList(_)
            | Self::IntegerList(_)
            | Self::OutputList(_) => "list",
            Self::StringListDict(_)
            | Self::StringDict(_)
            | Self::StringKeyedLabelDict(_)
            | Self::LabelKeyedStringDict(_)
            | Self::LabelListDict(_) => "dictionary",
            Self::None => "None",
            Self::Label(_) | Self::Output(_) => "label",
            Self::Boolean(_) => "boolean",
            Self::Integer(_) => "integer",
            Self::Selector { .. } => "selector",
            Self::Concatenation(_, _) => "concatenation",
        };
        let mismatch = || AttrCandidateError {
            left: shape(self),
            right: shape(right),
        };
        Ok(match (self, right) {
            (Self::String(left), Self::String(right)) => {
                let mut value = left.clone();
                value.push_str(right);
                Self::String(value)
            }
            (Self::LabelList(left), Self::LabelList(right)) => Self::LabelList(
                left.iter()
                    .chain(right.iter())
                    .cloned()
                    .collect::<Vec<_>>()
                    .into(),
            ),
            (Self::StringList(left), Self::StringList(right)) => Self::StringList(
                left.iter()
                    .chain(right.iter())
                    .cloned()
                    .collect::<Vec<_>>()
                    .into(),
            ),
            (Self::IntegerList(left), Self::IntegerList(right)) => Self::IntegerList(
                left.iter()
                    .chain(right.iter())
                    .copied()
                    .collect::<Vec<_>>()
                    .into(),
            ),
            (Self::OutputList(left), Self::OutputList(right)) => Self::OutputList(
                left.iter()
                    .chain(right.iter())
                    .cloned()
                    .collect::<Vec<_>>()
                    .into(),
            ),
            (Self::StringListDict(left), Self::StringListDict(right)) => {
                Self::StringListDict(merged(left, right))
            }
            (Self::StringDict(left), Self::StringDict(right)) => {
                Self::StringDict(merged(left, right))
            }
            (Self::StringKeyedLabelDict(left), Self::StringKeyedLabelDict(right)) => {
                Self::StringKeyedLabelDict(merged(left, right))
            }
            (Self::LabelKeyedStringDict(left), Self::LabelKeyedStringDict(right)) => {
                Self::LabelKeyedStringDict(merged(left, right))
            }
            (Self::LabelListDict(left), Self::LabelListDict(right)) => {
                Self::LabelListDict(merged(left, right))
            }
            _ => return Err(mismatch()),
        })
    }

    /// Rebind labels parsed in a repository package's provisional root context.
    pub fn rebind_provisional_root_labels(
        &self,
        destination: &CanonicalRepoName,
    ) -> Result<Self, String> {
        let label = |value: &CanonicalLabel| {
            if value.package().repo().is_root() {
                value.rebind_provisional_root_repository(destination)
            } else {
                Ok(value.clone())
            }
        };
        let shared_label = |value: &Arc<CanonicalLabel>| {
            if value.package().repo().is_root() {
                value
                    .rebind_provisional_root_repository(destination)
                    .map(Arc::new)
            } else {
                Ok(value.clone())
            }
        };
        Ok(match self {
            Self::None => Self::None,
            Self::Label(value) => Self::Label(shared_label(value)?),
            Self::Output(value) => Self::Output(label(value)?),
            Self::LabelList(values) => Self::LabelList(
                values
                    .iter()
                    .map(shared_label)
                    .collect::<Result<Vec<_>, _>>()?
                    .into(),
            ),
            Self::OutputList(values) => Self::OutputList(
                values
                    .iter()
                    .map(label)
                    .collect::<Result<Vec<_>, _>>()?
                    .into(),
            ),
            Self::StringKeyedLabelDict(values) => Self::StringKeyedLabelDict(
                values
                    .iter()
                    .map(|(key, value)| Ok((key.clone(), label(value)?)))
                    .collect::<Result<Vec<_>, String>>()?
                    .into(),
            ),
            Self::LabelKeyedStringDict(values) => Self::LabelKeyedStringDict(
                values
                    .iter()
                    .map(|(key, value)| Ok((label(key)?, value.clone())))
                    .collect::<Result<Vec<_>, String>>()?
                    .into(),
            ),
            Self::LabelListDict(values) => Self::LabelListDict(
                values
                    .iter()
                    .map(|(key, labels)| {
                        Ok((
                            key.clone(),
                            labels
                                .iter()
                                .map(label)
                                .collect::<Result<Vec<_>, _>>()?
                                .into(),
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?
                    .into(),
            ),
            Self::Selector {
                branches,
                default,
                no_match_error,
            } => Self::Selector {
                branches: branches
                    .iter()
                    .map(|(condition, value)| {
                        Ok((
                            label(condition)?,
                            Arc::new(value.rebind_provisional_root_labels(destination)?),
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?
                    .into(),
                default: default
                    .as_ref()
                    .map(|value| {
                        value
                            .rebind_provisional_root_labels(destination)
                            .map(Arc::new)
                    })
                    .transpose()?,
                no_match_error: no_match_error.clone(),
            },
            Self::Concatenation(left, right) => Self::Concatenation(
                Arc::new(left.rebind_provisional_root_labels(destination)?),
                Arc::new(right.rebind_provisional_root_labels(destination)?),
            ),
            Self::String(value) => Self::String(value.clone()),
            Self::StringList(values) => Self::StringList(values.clone()),
            Self::StringListDict(values) => Self::StringListDict(values.clone()),
            Self::Boolean(value) => Self::Boolean(*value),
            Self::Integer(value) => Self::Integer(*value),
            Self::IntegerList(values) => Self::IntegerList(values.clone()),
            Self::StringDict(values) => Self::StringDict(values.clone()),
        })
    }

    /// Returns every Bazel-visible string candidate for an unconfigured `attr()` query.
    ///
    /// The strings are rendered only for this request. Loading continues to retain the
    /// typed value, including selector structure, rather than a second cached string
    /// representation. `None` is an unset optional scalar and therefore contributes no
    /// candidate.
    pub fn attr_visible_candidates(
        &self,
        render_label: impl Fn(&CanonicalLabel) -> CompactString,
    ) -> Result<Vec<CompactString>, AttrCandidateError> {
        Ok(expand_attr_candidates(self)?
            .into_iter()
            .map(|candidate| candidate.value.render(&render_label))
            .collect())
    }

    pub fn labels(&self, labels: &mut Vec<CanonicalLabel>) {
        self.walk_labels(&mut ClonedLabels(labels));
    }

    /// Visit labels in expression order, borrowing each typed value.
    pub fn visit_labels<'a>(&'a self, visit: &mut impl FnMut(&'a CanonicalLabel)) {
        self.walk_labels(visit);
    }

    /// Visit dependency labels with individual ownership in expression order.
    pub fn visit_label_owners(&self, visit: &mut impl FnMut(Arc<CanonicalLabel>)) {
        self.walk_labels(&mut LabelOwners(visit));
    }

    fn walk_labels<'a>(&'a self, visitor: &mut impl LabelVisitor<'a>) {
        match self {
            Self::Label(label) => visitor.visit_shared(label),
            Self::LabelList(values) => values.iter().for_each(|label| visitor.visit_shared(label)),
            Self::Output(label) => visitor.visit(label),
            Self::OutputList(values) => visitor.visit_each(values.iter()),
            Self::StringKeyedLabelDict(values) => {
                visitor.visit_each(values.iter().map(|(_, value)| value));
            }
            Self::LabelKeyedStringDict(values) => {
                visitor.visit_each(values.iter().map(|(key, _)| key));
            }
            Self::LabelListDict(values) => {
                visitor.visit_each(values.iter().flat_map(|(_, values)| values.iter()));
            }
            Self::Selector {
                branches, default, ..
            } => {
                for (_, value) in branches.iter() {
                    value.walk_labels(visitor);
                }
                if let Some(default) = default {
                    default.walk_labels(visitor);
                }
            }
            Self::Concatenation(left, right) => {
                left.walk_labels(visitor);
                right.walk_labels(visitor);
            }
            Self::String(_)
            | Self::StringList(_)
            | Self::StringListDict(_)
            | Self::Boolean(_)
            | Self::Integer(_)
            | Self::IntegerList(_)
            | Self::StringDict(_)
            | Self::None => {}
        }
    }
}

impl AttributeQueryValue {
    /// Request-time candidates for a later ordinary-query `attr()` matcher.
    pub fn attr_visible_candidates(
        &self,
        render_label: impl Fn(&CanonicalLabel) -> CompactString,
    ) -> Result<Vec<CompactString>, AttrCandidateError> {
        self.value.attr_visible_candidates(render_label)
    }
}

/// A temporary typed value is necessary because configurable list and dictionary
/// concatenations are rendered only after their branches have been combined.
/// It deliberately does not escape `attr_visible_candidates`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AttrCandidateAtom<'a> {
    String(CompactString),
    Label(&'a CanonicalLabel),
}

impl AttrCandidateAtom<'_> {
    fn render(self, render_label: &impl Fn(&CanonicalLabel) -> CompactString) -> CompactString {
        match self {
            Self::String(value) if value.capacity() == value.len() => value,
            // Preserve compact final results when concatenation leaves spare capacity.
            Self::String(value) => value.clone(),
            Self::Label(label) => render_label(label),
        }
    }
}

#[derive(Debug, Clone)]
enum AttrCandidateValue<'a> {
    Scalar(AttrCandidateAtom<'a>),
    List(Vec<AttrCandidateAtom<'a>>),
    Dict(Vec<(AttrCandidateAtom<'a>, AttrCandidateValue<'a>)>),
}

impl AttrCandidateValue<'_> {
    fn render(self, render_label: &impl Fn(&CanonicalLabel) -> CompactString) -> CompactString {
        match self {
            Self::Scalar(value) => value.render(render_label),
            Self::List(values) => CompactString::new(format!(
                "[{}]",
                values
                    .into_iter()
                    .map(|value| value.render(render_label))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            Self::Dict(entries) => CompactString::new(format!(
                "{{{}}}",
                entries
                    .into_iter()
                    .map(|(key, value)| {
                        format!(
                            "{}={}",
                            key.render(render_label),
                            value.render(render_label)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    fn shape(&self) -> &'static str {
        match self {
            Self::Scalar(AttrCandidateAtom::String(_)) => "string",
            Self::Scalar(AttrCandidateAtom::Label(_)) => "label",
            Self::List(_) => "list",
            Self::Dict(_) => "dictionary",
        }
    }

    fn concatenate(self, right: Self) -> Result<Self, AttrCandidateError> {
        let left_shape = self.shape();
        let right_shape = right.shape();
        match (self, right) {
            (Self::Scalar(left), Self::Scalar(right)) => match (left, right) {
                (AttrCandidateAtom::String(mut left), AttrCandidateAtom::String(right)) => {
                    left.push_str(&right);
                    Ok(Self::Scalar(AttrCandidateAtom::String(left)))
                }
                _ => Err(AttrCandidateError {
                    left: left_shape,
                    right: right_shape,
                }),
            },
            (Self::List(mut left), Self::List(right)) => {
                left.extend(right);
                Ok(Self::List(left))
            }
            (Self::Dict(mut left), Self::Dict(right)) => {
                // Bazel's dictionary type keeps the last value for a repeated key.
                // Replacing in place retains the original map's observable key order.
                for (key, value) in right {
                    if let Some((_, existing)) =
                        left.iter_mut().find(|(existing, _)| *existing == key)
                    {
                        *existing = value;
                    } else {
                        left.push((key, value));
                    }
                }
                Ok(Self::Dict(left))
            }
            _ => Err(AttrCandidateError {
                left: left_shape,
                right: right_shape,
            }),
        }
    }
}

#[derive(Clone)]
struct AttrCandidate<'a> {
    value: AttrCandidateValue<'a>,
    /// One entry for each selector key set encountered on the path. This is
    /// request-local bookkeeping: equal key sets must select the same condition,
    /// while distinct key sets form a cross product.
    bindings: Vec<SelectorBinding<'a>>,
}

#[derive(Clone)]
struct SelectorBinding<'a> {
    selector: SelectorKeySet<'a>,
    selected: Option<&'a CanonicalLabel>,
}

#[derive(Clone, Copy)]
struct SelectorKeySet<'a> {
    branches: &'a [(CanonicalLabel, Arc<CoercedAttributeValue>)],
}

impl PartialEq for SelectorKeySet<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.branches.len() == other.branches.len()
            && self
                .branches
                .iter()
                .all(|(left, _)| other.branches.iter().any(|(right, _)| left == right))
    }
}

impl Eq for SelectorKeySet<'_> {}

fn expand_attr_candidates(
    value: &CoercedAttributeValue,
) -> Result<Vec<AttrCandidate<'_>>, AttrCandidateError> {
    Ok(match value {
        CoercedAttributeValue::None => Vec::new(),
        CoercedAttributeValue::Label(label) => scalar_label_candidate(label),
        CoercedAttributeValue::Output(label) => scalar_label_candidate(label),
        CoercedAttributeValue::String(value) => scalar_string_candidate(value.clone()),
        CoercedAttributeValue::Boolean(value) => {
            scalar_string_candidate(CompactString::new(if *value { "1" } else { "0" }))
        }
        CoercedAttributeValue::Integer(value) => {
            scalar_string_candidate(CompactString::new(value.to_string()))
        }
        CoercedAttributeValue::IntegerList(values) => list_candidate(
            values
                .iter()
                .map(|value| AttrCandidateAtom::String(CompactString::new(value.to_string()))),
        ),
        CoercedAttributeValue::LabelList(values) => {
            list_candidate(values.iter().map(Arc::as_ref).map(AttrCandidateAtom::Label))
        }
        CoercedAttributeValue::OutputList(values) => {
            list_candidate(values.iter().map(AttrCandidateAtom::Label))
        }
        CoercedAttributeValue::StringList(values) => {
            list_candidate(values.iter().cloned().map(AttrCandidateAtom::String))
        }
        CoercedAttributeValue::StringListDict(values) => {
            dict_candidate(values.iter().map(|(key, values)| {
                (
                    AttrCandidateAtom::String(key.clone()),
                    AttrCandidateValue::List(
                        values
                            .iter()
                            .cloned()
                            .map(AttrCandidateAtom::String)
                            .collect(),
                    ),
                )
            }))
        }
        CoercedAttributeValue::StringDict(values) => {
            dict_candidate(values.iter().map(|(key, value)| {
                (
                    AttrCandidateAtom::String(key.clone()),
                    AttrCandidateValue::Scalar(AttrCandidateAtom::String(value.clone())),
                )
            }))
        }
        CoercedAttributeValue::StringKeyedLabelDict(values) => {
            dict_candidate(values.iter().map(|(key, value)| {
                (
                    AttrCandidateAtom::String(key.clone()),
                    AttrCandidateValue::Scalar(AttrCandidateAtom::Label(value)),
                )
            }))
        }
        CoercedAttributeValue::LabelKeyedStringDict(values) => {
            dict_candidate(values.iter().map(|(key, value)| {
                (
                    AttrCandidateAtom::Label(key),
                    AttrCandidateValue::Scalar(AttrCandidateAtom::String(value.clone())),
                )
            }))
        }
        CoercedAttributeValue::LabelListDict(values) => {
            dict_candidate(values.iter().map(|(key, values)| {
                (
                    AttrCandidateAtom::String(key.clone()),
                    AttrCandidateValue::List(values.iter().map(AttrCandidateAtom::Label).collect()),
                )
            }))
        }
        CoercedAttributeValue::Selector { branches, default, .. } => {
            let selector = SelectorKeySet { branches };
            let mut candidates = Vec::new();
            for (condition, branch) in branches.iter() {
                candidates.extend(
                    expand_attr_candidates(branch)?
                        .into_iter()
                        .filter_map(|candidate| {
                            bind_selector(candidate, selector, Some(condition))
                        }),
                );
            }
            if let Some(default) = default {
                candidates.extend(
                    expand_attr_candidates(default)?
                        .into_iter()
                        .filter_map(|candidate| bind_selector(candidate, selector, None)),
                );
            }
            candidates
        }
        CoercedAttributeValue::Concatenation(left, right) => combine_attr_candidates(
            expand_attr_candidates(left)?,
            expand_attr_candidates(right)?,
        )?,
    })
}

fn bind_selector<'a>(
    mut candidate: AttrCandidate<'a>,
    selector: SelectorKeySet<'a>,
    selected: Option<&'a CanonicalLabel>,
) -> Option<AttrCandidate<'a>> {
    if let Some(existing) = candidate
        .bindings
        .iter()
        .find(|binding| binding.selector == selector)
    {
        return (existing.selected == selected).then_some(candidate);
    }
    candidate
        .bindings
        .push(SelectorBinding { selector, selected });
    Some(candidate)
}

fn scalar_string_candidate(value: CompactString) -> Vec<AttrCandidate<'static>> {
    vec![AttrCandidate {
        value: AttrCandidateValue::Scalar(AttrCandidateAtom::String(value)),
        bindings: Vec::new(),
    }]
}

fn scalar_label_candidate(label: &CanonicalLabel) -> Vec<AttrCandidate<'_>> {
    vec![AttrCandidate {
        value: AttrCandidateValue::Scalar(AttrCandidateAtom::Label(label)),
        bindings: Vec::new(),
    }]
}

fn list_candidate<'a>(
    values: impl IntoIterator<Item = AttrCandidateAtom<'a>>,
) -> Vec<AttrCandidate<'a>> {
    vec![AttrCandidate {
        value: AttrCandidateValue::List(values.into_iter().collect()),
        bindings: Vec::new(),
    }]
}

fn dict_candidate<'a>(
    entries: impl IntoIterator<Item = (AttrCandidateAtom<'a>, AttrCandidateValue<'a>)>,
) -> Vec<AttrCandidate<'a>> {
    vec![AttrCandidate {
        value: AttrCandidateValue::Dict(entries.into_iter().collect()),
        bindings: Vec::new(),
    }]
}

fn combine_attr_candidates<'a>(
    left: Vec<AttrCandidate<'a>>,
    right: Vec<AttrCandidate<'a>>,
) -> Result<Vec<AttrCandidate<'a>>, AttrCandidateError> {
    let mut combined = Vec::with_capacity(left.len().saturating_mul(right.len()));
    for left_candidate in left {
        for right_candidate in &right {
            let mut bindings = left_candidate.bindings.clone();
            let mut compatible = true;
            for right_binding in &right_candidate.bindings {
                if let Some(left_binding) = bindings
                    .iter()
                    .find(|left_binding| left_binding.selector == right_binding.selector)
                {
                    if left_binding.selected != right_binding.selected {
                        compatible = false;
                        break;
                    }
                } else {
                    bindings.push(right_binding.clone());
                }
            }
            if compatible {
                combined.push(AttrCandidate {
                    value: left_candidate
                        .value
                        .clone()
                        .concatenate(right_candidate.value.clone())?,
                    bindings,
                });
            }
        }
    }
    Ok(combined)
}

#[cfg(test)]
#[path = "attrs/candidate_memory_tests.rs"]
mod candidate_memory_tests;

#[cfg(test)]
mod validation_tests;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use compact_str::CompactString;
    use slug_configuration_v2::HostPathFlavor;
    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::CanonicalRepoName;

    use super::AttributeKind;
    use super::AttributePropertyFlag;
    use super::AttributePropertyFlags;
    use super::AttributeProvenance;
    use super::AttributeQueryValue;
    use super::AttributeSchema;
    use super::AttributeValue;
    use super::CoercedAttributeValue;
    use super::FileAdmissibility;
    use super::NativeAttributePolicy;
    use super::NativeRuleClass;

    #[test]
    fn attribute_property_flags_are_one_word_and_project_through_schema() {
        assert_eq!(std::mem::size_of::<AttributePropertyFlags>(), 4);
        let mut flags = AttributePropertyFlags::default();
        assert!(flags.is_empty());
        flags.insert(AttributePropertyFlag::DirectCompileTimeInput);
        flags.insert(AttributePropertyFlag::DirectCompileTimeInput);
        flags.insert(AttributePropertyFlag::Mandatory);
        flags.insert(AttributePropertyFlag::Executable);
        flags.insert(AttributePropertyFlag::OrderIndependent);
        flags.insert(AttributePropertyFlag::NonEmpty);
        flags.insert(AttributePropertyFlag::SingleArtifact);
        flags.insert(AttributePropertyFlag::Nonconfigurable);
        assert!(flags.contains(AttributePropertyFlag::DirectCompileTimeInput));
        let schema = AttributeSchema::new("deps", AttributeKind::LabelList, false, true, None)
            .with_flags(flags);
        assert!(schema.direct_compile_time_input());
        assert!(schema.mandatory() && schema.executable());
        assert!(!schema.configurable() && !schema.allow_empty());
        assert!(schema.order_independent());
        assert!(schema.file_admissibility().single_artifact());
    }

    #[test]
    fn file_admissibility_is_compact_shared_and_host_explicit() {
        let suffixes: Arc<[CompactString]> = Arc::from([CompactString::new(".rs")]);
        let policy = FileAdmissibility::ordered_suffixes(suffixes);
        let clone = policy.clone();
        assert!(std::mem::size_of::<FileAdmissibility>() <= 32);
        assert_eq!(policy.suffixes(), clone.suffixes());
        assert!(std::ptr::eq(
            policy.suffixes().unwrap().as_ptr(),
            clone.suffixes().unwrap().as_ptr()
        ));
        assert!(policy.admits_direct_file());
        assert!(!policy.is_no_files() && !policy.is_any_file());
        assert!(policy.matches_filename(HostPathFlavor::Unix, "src/lib.rs"));
        assert!(!policy.matches_filename(HostPathFlavor::Unix, "src/lib.RS"));
        assert!(policy.matches_filename(HostPathFlavor::Windows, "src/lib.RS"));
        assert!(!policy.matches_filename(HostPathFlavor::Unix, "README"));
        let ordered = FileAdmissibility::ordered_suffixes(Arc::from([
            CompactString::new(".rs"),
            CompactString::new(".rs"),
            CompactString::new(""),
        ]));
        assert_eq!(
            ordered.suffixes(),
            Some([".rs".into(), ".rs".into(), "".into()].as_slice())
        );
        assert!(ordered.matches_filename(HostPathFlavor::Unix, "README"));
        let no_files = FileAdmissibility::no_files().with_single_artifact();
        assert!(no_files.is_no_files() && no_files.single_artifact());
        assert!(!no_files.matches_filename(HostPathFlavor::Unix, "src/lib.rs"));
    }

    #[test]
    fn native_rule_schemas_have_exact_unique_bazel_slots() {
        let classes = [
            (NativeRuleClass::Filegroup, 23),
            (NativeRuleClass::Alias, 17),
            (NativeRuleClass::LabelFlag, 20),
            (NativeRuleClass::ConfigSetting, 21),
            (NativeRuleClass::TestSuite, 21),
            (NativeRuleClass::ConstraintSetting, 16),
            (NativeRuleClass::ConstraintValue, 15),
            (NativeRuleClass::Platform, 23),
            (NativeRuleClass::ToolchainType, 17),
            (NativeRuleClass::Toolchain, 21),
            (NativeRuleClass::JavaPluginsFlagAlias, 20),
        ];
        for (class, expected) in classes {
            let schema = class.schema();
            assert_eq!(schema.len(), expected, "{class:?}");
            for (index, attribute) in schema.iter().enumerate() {
                assert!(
                    schema[..index]
                        .iter()
                        .all(|prior| prior.query_name() != attribute.query_name()),
                    "duplicate {} in {class:?}",
                    attribute.query_name()
                );
            }
            for generator in ["generator_name", "generator_function", "generator_location"] {
                assert_eq!(
                    class.slot(generator).unwrap().1.policy(),
                    NativeAttributePolicy::Callable,
                    "{class:?}.{generator}"
                );
            }
        }
        assert_eq!(
            NativeRuleClass::ConfigSetting
                .slot("licenses")
                .unwrap()
                .1
                .policy(),
            NativeAttributePolicy::Forced
        );
    }

    #[test]
    fn external_rebinding_reaches_selector_keys_values_and_foreign_labels() {
        let foreign = label("@@bazel_tools//tools:test");
        let value = CoercedAttributeValue::Selector {
            no_match_error: Some("choose a target".into()),
            branches: Arc::from([(
                label("@@//pkg:condition"),
                Arc::new(CoercedAttributeValue::LabelKeyedStringDict(Arc::from([
                    (label("@@//pkg:key"), "local".into()),
                    (foreign.clone(), "foreign".into()),
                ]))),
            )]),
            default: Some(Arc::new(CoercedAttributeValue::LabelListDict(Arc::from([
                (
                    "values".into(),
                    Arc::from([label("@@//pkg:value"), foreign.clone()]),
                ),
            ])))),
        };
        let repo = CanonicalRepoName::new("dep+").unwrap();
        let rebound = value.rebind_provisional_root_labels(&repo).unwrap();
        let CoercedAttributeValue::Selector {
            branches,
            default,
            no_match_error,
        } = rebound
        else {
            panic!("selector shape changed")
        };
        assert_eq!(no_match_error.as_deref(), Some("choose a target"));
        assert_eq!(branches[0].0.to_string(), "@@dep+//pkg:condition");
        let CoercedAttributeValue::LabelKeyedStringDict(entries) = branches[0].1.as_ref() else {
            panic!("branch dictionary shape changed")
        };
        assert_eq!(entries[0].0.to_string(), "@@dep+//pkg:key");
        assert_eq!(entries[1].0, foreign);
        let Some(CoercedAttributeValue::LabelListDict(entries)) = default.as_deref() else {
            panic!("default dictionary shape changed")
        };
        assert_eq!(entries[0].1[0].to_string(), "@@dep+//pkg:value");
        assert_eq!(entries[0].1[1].to_string(), "@@bazel_tools//tools:test");
    }

    fn label(value: &str) -> CanonicalLabel {
        CanonicalLabel::parse(value).unwrap()
    }

    fn render_bazel_label(label: &CanonicalLabel) -> CompactString {
        if label.package().repo().is_root() {
            CompactString::new(format!(
                "//{}:{}",
                label.package().package(),
                label.target()
            ))
        } else {
            CompactString::new(label.to_string())
        }
    }

    fn string_selector(branches: &[(&str, &str)]) -> CoercedAttributeValue {
        CoercedAttributeValue::Selector {
            no_match_error: None,
            branches: branches
                .iter()
                .map(|(condition, value)| {
                    (
                        label(condition),
                        Arc::new(CoercedAttributeValue::String(CompactString::new(value))),
                    )
                })
                .collect::<Vec<_>>()
                .into(),
            default: None,
        }
    }

    fn string_value(value: &str) -> Arc<CoercedAttributeValue> {
        Arc::new(CoercedAttributeValue::String(CompactString::new(value)))
    }

    #[test]
    fn label_list_owners_survive_independently_of_the_loaded_list() {
        let wanted = Arc::new(CanonicalLabel::parse("@@//pkg:wanted").unwrap());
        let sibling = Arc::new(CanonicalLabel::parse("@@//pkg:sibling").unwrap());
        let weak_sibling = Arc::downgrade(&sibling);
        let list = CoercedAttributeValue::LabelList(Arc::from([wanted.clone(), sibling]));
        let mut owners = Vec::new();
        list.visit_label_owners(&mut |owner| owners.push(owner));
        drop(list);
        drop(owners.pop());
        assert!(weak_sibling.upgrade().is_none());
        assert!(Arc::ptr_eq(&owners[0], &wanted));
    }

    #[test]
    fn query_value_keeps_the_loading_value_structure_order_and_provenance() {
        let schema = AttributeSchema::new("chosen", AttributeKind::LabelList, false, true, None);
        let before = CanonicalLabel::parse("@@//pkg:before").unwrap();
        let selected = CanonicalLabel::parse("@@//pkg:selected").unwrap();
        let fallback = CanonicalLabel::parse("@@//pkg:fallback").unwrap();
        let retained = Arc::new(CoercedAttributeValue::Concatenation(
            Arc::new(CoercedAttributeValue::label_list([before.clone()])),
            Arc::new(CoercedAttributeValue::Selector {
                no_match_error: None,
                branches: Arc::from([(
                    CanonicalLabel::parse("@@//conditions:enabled").unwrap(),
                    Arc::new(CoercedAttributeValue::label_list([
                        selected.clone()
                    ])),
                )]),
                default: Some(Arc::new(CoercedAttributeValue::label_list([
                    fallback.clone(),
                ]))),
            }),
        ));
        let value = AttributeValue {
            declaration_name: "chosen".into(),
            provenance: AttributeProvenance::Explicit,
            value: retained.clone(),
        };

        let query_value = value.query_value(&schema);

        assert_eq!(query_value.kind, AttributeKind::LabelList);
        assert_eq!(query_value.provenance, AttributeProvenance::Explicit);
        assert_eq!(&query_value.value, retained.as_ref());
        let mut labels = Vec::new();
        query_value.value.labels(&mut labels);
        assert_eq!(labels, [before, selected, fallback]);

        let mut retained_labels = Vec::new();
        retained.visit_labels(&mut |label| retained_labels.push(label));
        let mut borrowed_labels = Vec::new();
        query_value
            .value
            .visit_labels(&mut |label| borrowed_labels.push(label));
        assert!(borrowed_labels.iter().copied().eq(labels.iter()));
        assert!(
            borrowed_labels
                .into_iter()
                .zip(retained_labels)
                .all(|(borrowed, owner)| std::ptr::eq(borrowed, owner))
        );
    }

    #[test]
    fn attr_candidates_preserve_equal_selector_key_correlation() {
        let left = string_selector(&[
            ("@@//conditions:enabled", "left-enabled"),
            ("@@//conditions:disabled", "left-disabled"),
        ]);
        let right = string_selector(&[
            ("@@//conditions:disabled", "-right-disabled"),
            ("@@//conditions:enabled", "-right-enabled"),
        ]);

        let candidates = CoercedAttributeValue::Concatenation(Arc::new(left), Arc::new(right))
            .attr_visible_candidates(render_bazel_label)
            .unwrap();

        assert_eq!(
            candidates,
            ["left-enabled-right-enabled", "left-disabled-right-disabled"]
        );
    }

    #[test]
    fn attr_candidates_cross_product_distinct_selector_key_sets() {
        let left = string_selector(&[
            ("@@//conditions:enabled", "left-enabled"),
            ("@@//conditions:disabled", "left-disabled"),
        ]);
        let right = string_selector(&[
            ("@@//conditions:linux", "-right-linux"),
            ("@@//conditions:mac", "-right-mac"),
        ]);

        let candidates = CoercedAttributeValue::Concatenation(Arc::new(left), Arc::new(right))
            .attr_visible_candidates(render_bazel_label)
            .unwrap();

        assert_eq!(
            candidates,
            [
                "left-enabled-right-linux",
                "left-enabled-right-mac",
                "left-disabled-right-linux",
                "left-disabled-right-mac",
            ]
        );
    }

    #[test]
    fn attr_candidates_correlate_explicit_keys_even_when_only_one_selector_has_default() {
        let condition = label("@@//conditions:a");
        let left = CoercedAttributeValue::Selector {
            no_match_error: None,
            branches: Arc::from([(condition.clone(), string_value("x"))]),
            default: Some(string_value("y")),
        };
        let right = CoercedAttributeValue::Selector {
            no_match_error: None,
            branches: Arc::from([(condition, string_value("z"))]),
            default: None,
        };

        let candidates = CoercedAttributeValue::Concatenation(Arc::new(left), Arc::new(right))
            .attr_visible_candidates(render_bazel_label)
            .unwrap();

        assert_eq!(candidates, ["xz"]);
    }

    #[test]
    fn nested_selectors_reject_conflicting_equal_key_and_default_bindings() {
        let condition = label("@@//conditions:a");
        let inner_for_explicit = CoercedAttributeValue::Selector {
            no_match_error: None,
            branches: Arc::from([(condition.clone(), string_value("explicit-explicit"))]),
            default: Some(string_value("explicit-default-conflict")),
        };
        let explicit_outer = CoercedAttributeValue::Selector {
            no_match_error: None,
            branches: Arc::from([(condition.clone(), Arc::new(inner_for_explicit))]),
            default: None,
        };

        assert_eq!(
            explicit_outer
                .attr_visible_candidates(render_bazel_label)
                .unwrap(),
            ["explicit-explicit"]
        );

        let inner_for_default = CoercedAttributeValue::Selector {
            no_match_error: None,
            branches: Arc::from([(condition.clone(), string_value("default-explicit-conflict"))]),
            default: Some(string_value("default-default")),
        };
        let default_outer = CoercedAttributeValue::Selector {
            no_match_error: None,
            branches: Arc::from([(condition, Arc::new(CoercedAttributeValue::None))]),
            default: Some(Arc::new(inner_for_default)),
        };

        assert_eq!(
            default_outer
                .attr_visible_candidates(render_bazel_label)
                .unwrap(),
            ["default-default"]
        );
    }

    #[test]
    fn invalid_concatenation_returns_a_typed_error() {
        let invalid = CoercedAttributeValue::Concatenation(
            Arc::new(CoercedAttributeValue::label(label("@@//pkg:left"))),
            Arc::new(CoercedAttributeValue::label(label("@@//pkg:right"))),
        );

        let error = invalid
            .attr_visible_candidates(render_bazel_label)
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            "cannot concatenate attribute candidate types label and label"
        );
    }

    #[test]
    fn collection_emptiness_covers_every_list_and_dictionary_kind() {
        let empty = [
            CoercedAttributeValue::IntegerList(Arc::from([])),
            CoercedAttributeValue::StringList(Arc::from([])),
            CoercedAttributeValue::label_list([]),
            CoercedAttributeValue::OutputList(Arc::from([])),
            CoercedAttributeValue::StringDict(Arc::from([])),
            CoercedAttributeValue::StringListDict(Arc::from([])),
            CoercedAttributeValue::StringKeyedLabelDict(Arc::from([])),
            CoercedAttributeValue::LabelKeyedStringDict(Arc::from([])),
            CoercedAttributeValue::LabelListDict(Arc::from([])),
        ];
        assert!(
            empty
                .iter()
                .all(|value| value.collection_is_empty() == Some(true))
        );
        assert_eq!(
            CoercedAttributeValue::IntegerList(Arc::from([1])).collection_is_empty(),
            Some(false)
        );
        for scalar in [
            CoercedAttributeValue::None,
            CoercedAttributeValue::Boolean(false),
            CoercedAttributeValue::Integer(0),
            CoercedAttributeValue::String(CompactString::new("")),
        ] {
            assert_eq!(scalar.collection_is_empty(), None);
        }
    }

    #[test]
    fn attr_candidates_render_ordered_lists_and_dictionaries_with_canonical_labels() {
        let scalar_label = CoercedAttributeValue::label(label("@@//pkg:scalar"));
        let scalar_string = CoercedAttributeValue::String(CompactString::new("literal"));
        let integers = CoercedAttributeValue::IntegerList(Arc::from([1, -2, 1]));
        let labels = CoercedAttributeValue::label_list([
            label("@@//pkg:first"),
            label("@@//pkg:second"),
            label("@@//pkg:second"),
        ]);
        let keyed_labels = CoercedAttributeValue::StringKeyedLabelDict(Arc::from([
            (CompactString::new("z"), label("@@//pkg:last")),
            (CompactString::new("a"), label("@@//pkg:first")),
        ]));
        let label_keyed = CoercedAttributeValue::LabelKeyedStringDict(Arc::from([
            (label("@@//pkg:z"), CompactString::new("last")),
            (label("@@//pkg:a"), CompactString::new("first")),
        ]));
        let label_lists = CoercedAttributeValue::LabelListDict(Arc::from([(
            CompactString::new("ordered"),
            Arc::from([label("@@//pkg:one"), label("@@//pkg:one")]),
        )]));
        let string_lists = CoercedAttributeValue::StringListDict(Arc::from([(
            CompactString::new("ordered"),
            Arc::from([CompactString::new("one"), CompactString::new("one")]),
        )]));

        assert_eq!(
            scalar_label
                .attr_visible_candidates(render_bazel_label)
                .unwrap(),
            ["//pkg:scalar"]
        );
        assert_eq!(
            scalar_string
                .attr_visible_candidates(render_bazel_label)
                .unwrap(),
            ["literal"]
        );
        assert_eq!(
            labels.attr_visible_candidates(render_bazel_label).unwrap(),
            ["[//pkg:first, //pkg:second, //pkg:second]"]
        );
        assert_eq!(
            integers
                .attr_visible_candidates(render_bazel_label)
                .unwrap(),
            ["[1, -2, 1]"]
        );
        assert_eq!(
            keyed_labels
                .attr_visible_candidates(render_bazel_label)
                .unwrap(),
            ["{z=//pkg:last, a=//pkg:first}"]
        );
        assert_eq!(
            label_keyed
                .attr_visible_candidates(render_bazel_label)
                .unwrap(),
            ["{//pkg:z=last, //pkg:a=first}"]
        );
        assert_eq!(
            label_lists
                .attr_visible_candidates(render_bazel_label)
                .unwrap(),
            ["{ordered=[//pkg:one, //pkg:one]}"]
        );
        assert_eq!(
            string_lists
                .attr_visible_candidates(render_bazel_label)
                .unwrap(),
            ["{ordered=[one, one]}"]
        );
    }

    #[test]
    fn attr_candidates_skip_null_optional_values_and_are_available_from_query_values() {
        let value = AttributeQueryValue {
            kind: AttributeKind::Label,
            provenance: AttributeProvenance::Default,
            value: CoercedAttributeValue::None,
        };

        assert!(
            value
                .attr_visible_candidates(render_bazel_label)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn configured_helpers_collect_nested_keys_and_concatenate_typed_values() {
        let first = label("@@//conditions:first");
        let second = label("@@//conditions:second");
        let expression = CoercedAttributeValue::Concatenation(
            Arc::new(CoercedAttributeValue::Selector {
                no_match_error: None,
                branches: Arc::from([(
                    first.clone(),
                    Arc::new(CoercedAttributeValue::StringList(Arc::from([
                        CompactString::new("left"),
                    ]))),
                )]),
                default: Some(Arc::new(CoercedAttributeValue::Selector {
                    no_match_error: None,
                    branches: Arc::from([(
                        second.clone(),
                        Arc::new(CoercedAttributeValue::StringList(Arc::from([]))),
                    )]),
                    default: None,
                })),
            }),
            Arc::new(CoercedAttributeValue::StringList(Arc::from([
                CompactString::new("right"),
            ]))),
        );
        assert_eq!(expression.selector_key_labels(), [first, second]);
        assert_eq!(
            CoercedAttributeValue::StringList(Arc::from([CompactString::new("left")]))
                .concatenate_resolved(&CoercedAttributeValue::StringList(Arc::from([
                    CompactString::new("right"),
                ])))
                .unwrap(),
            CoercedAttributeValue::StringList(Arc::from([
                CompactString::new("left"),
                CompactString::new("right"),
            ]))
        );

        let merged = CoercedAttributeValue::StringDict(Arc::from([
            (CompactString::new("first"), CompactString::new("old")),
            (CompactString::new("kept"), CompactString::new("value")),
        ]))
        .concatenate_resolved(&CoercedAttributeValue::StringDict(Arc::from([
            (CompactString::new("first"), CompactString::new("new")),
            (CompactString::new("last"), CompactString::new("value")),
        ])))
        .unwrap();
        assert_eq!(
            merged,
            CoercedAttributeValue::StringDict(Arc::from([
                (CompactString::new("first"), CompactString::new("new")),
                (CompactString::new("kept"), CompactString::new("value")),
                (CompactString::new("last"), CompactString::new("value")),
            ]))
        );
    }
}
